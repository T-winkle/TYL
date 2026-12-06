//! UIAutomation TextPattern capture — the primary, zero-clipboard channel.
//!
//! Thread model (the part that makes or breaks this channel):
//! - A dedicated, long-lived STA thread owns the `IUIAutomation` instance.
//!   Creating `CUIAutomation` costs 10–50ms, so the instance is created once
//!   and reused for every capture.
//! - COM calls cannot be cancelled. We bound them two ways: the UIA core's
//!   own `ConnectionTimeout`/`TransactionTimeout` (IUIAutomation2, Win8+)
//!   makes providers return `UIA_E_TIMEOUT`, and the caller-side
//!   `recv_timeout` abandons the worker if it still hangs.
//! - A worker stuck past `HARD_HANG_RECOVERY` is considered eaten by a
//!   provider: we spawn a fresh STA thread and let the old one leak (never
//!   terminate a thread holding COM locks).
//! - The STA thread pumps messages between jobs, as in-proc providers may
//!   call back into our apartment.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tyl_core::locator::{Point, Rect};
use tyl_core::{CaptureAnchor, CaptureError, CaptureSource, CapturedText, TextCapture};

use super::uia_selection::{
    focused_control_editable, read_pattern_selection, read_selection, read_selection_from,
    selection_editable, selection_identity, OwnedSafeArray, TextSelection, WPS_PDF_VIEW_CLASS,
};
use windows::core::Interface;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomation2, IUIAutomationElement, IUIAutomationTextRange,
    UIA_CONTROLTYPE_ID,
};

/// Give up on the UIA channel after this long (caller-side deadline).
const UIA_SOFT_DEADLINE: Duration = Duration::from_millis(300);
/// Worker busy longer than this is presumed hung → replace the thread.
const HARD_HANG_RECOVERY: Duration = Duration::from_secs(5);

#[derive(Clone)]
struct MouseQuery {
    gesture: MouseGesture,
    text_target: Arc<AtomicBool>,
}

#[derive(Clone, Copy)]
pub(super) struct MouseGesture {
    pub(super) press: Point,
    pub(super) release: Point,
    pub(super) release_overlay: Option<usize>,
}

struct CaptureJob {
    mouse: Option<MouseQuery>,
    reply: Sender<Result<CapturedText, CaptureError>>,
}

struct EditableProbeJob {
    reply: Sender<Option<bool>>,
}

enum Job {
    Capture(CaptureJob),
    EditableProbe(EditableProbeJob),
}

struct Worker {
    tx: Sender<Job>,
    busy_since: Arc<Mutex<Option<Instant>>>,
    /// Replaced (wedged) workers are never joined — joining a stuck STA
    /// thread would hang us too. Keeping the handle documents the leak.
    _handle: JoinHandle<()>,
}

impl Worker {
    fn spawn() -> Self {
        let (tx, rx) = std::sync::mpsc::channel::<Job>();
        let busy_since = Arc::new(Mutex::new(None));
        let thread_busy = Arc::clone(&busy_since);
        let handle = std::thread::Builder::new()
            .name("tyl-uia-sta".into())
            .spawn(move || sta_thread_main(rx, thread_busy))
            .expect("spawn UIA STA thread");
        Self {
            tx,
            busy_since,
            _handle: handle,
        }
    }

    fn healthy(&self) -> bool {
        match self.busy_since.lock().unwrap().as_ref() {
            None => true,
            Some(since) => since.elapsed() < HARD_HANG_RECOVERY,
        }
    }
}

fn sta_thread_main(rx: Receiver<Job>, busy: Arc<Mutex<Option<Instant>>>) {
    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if hr.is_err() {
            drain_and_fail(&rx, "CoInitializeEx failed on UIA thread");
            return;
        }
    }

    let uia: IUIAutomation = unsafe {
        match CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) {
            Ok(u) => u,
            Err(_) => {
                drain_and_fail(&rx, "CUIAutomation unavailable");
                CoUninitialize();
                return;
            }
        }
    };

    // Let UIA core enforce provider timeouts so a stuck provider returns
    // UIA_E_TIMEOUT instead of blocking us forever (Win8+, harmless no-op
    // cast on older).
    if let Ok(uia2) = uia.cast::<IUIAutomation2>() {
        unsafe {
            let _ = uia2.SetConnectionTimeout(250);
            let _ = uia2.SetTransactionTimeout(2000);
        }
    }

    loop {
        *busy.lock().unwrap() = None; // idle while parked
        let job = match rx.recv() {
            Ok(j) => j,
            Err(_) => break,
        };
        *busy.lock().unwrap() = Some(Instant::now());

        match job {
            Job::Capture(CaptureJob { reply, mouse }) => {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    capture_via_uia(&uia, mouse)
                }))
                .unwrap_or_else(|_| Err(CaptureError::Channel("UIA worker panicked".into())));
                let _ = reply.send(result);
            }
            Job::EditableProbe(EditableProbeJob { reply }) => {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    focused_control_editable(&uia)
                }))
                .unwrap_or(None);
                let _ = reply.send(result);
            }
        }
        pump_messages();
    }

    unsafe { CoUninitialize() };
}

fn drain_and_fail(rx: &Receiver<Job>, msg: &str) {
    while let Ok(job) = rx.recv_timeout(Duration::from_millis(50)) {
        match job {
            Job::Capture(CaptureJob { reply, .. }) => {
                let _ = reply.send(Err(CaptureError::Channel(msg.to_string())));
            }
            Job::EditableProbe(EditableProbeJob { reply }) => {
                let _ = reply.send(None);
            }
        }
    }
}

fn pump_messages() {
    let mut msg = windows::Win32::UI::WindowsAndMessaging::MSG::default();
    unsafe {
        // Dispatch (and remove) pending thread messages; window messages we
        // don't own are left alone.
        loop {
            let removed = windows::Win32::UI::WindowsAndMessaging::PeekMessageW(
                &mut msg,
                None,
                0,
                0,
                windows::Win32::UI::WindowsAndMessaging::PM_REMOVE,
            );
            if !removed.as_bool() {
                break;
            }
            if msg.hwnd.0.is_null() {
                continue;
            }
            windows::Win32::UI::WindowsAndMessaging::DispatchMessageW(&msg);
        }
    }
}

struct MouseTarget {
    hit: IUIAutomationElement,
    focus: IUIAutomationElement,
    pid: i32,
    role: UIA_CONTROLTYPE_ID,
    legacy_text_target: bool,
    wps_view: bool,
}

/// The actual UIA query — STA thread only.
fn inspect_mouse_target(
    uia: &IUIAutomation,
    gesture: MouseGesture,
) -> Result<Option<MouseTarget>, CaptureError> {
    use windows::Win32::{
        Foundation::POINT,
        UI::{Accessibility::*, WindowsAndMessaging::*},
    };
    unsafe {
        let point = POINT {
            x: gesture.release.x,
            y: gesture.release.y,
        };
        let reject = |reason: &str| {
            super::clipboard_fallback::trace_log(&format!("[uia] mouse target rejected: {reason}"));
            Ok(None)
        };
        let Ok(focus) = uia.GetFocusedElement() else {
            return reject("no focused element");
        };
        // A toolbar that appeared over the release point hides the original
        // hit from UIA. Use the focused WPS view in its place only for this
        // observed overlay, after checking ownership and the view bounds.
        let hit = if gesture
            .release_overlay
            .is_some_and(|overlay| owned_wps_view_at(&focus, point, overlay))
        {
            focus.clone()
        } else if let Ok(hit) = uia.ElementFromPoint(point) {
            hit
        } else {
            return reject("no element at release point");
        };
        let Ok(pid) = hit.CurrentProcessId() else {
            return reject("no hit process");
        };
        if Some(pid) != focus.CurrentProcessId().ok() {
            return reject("hit and focus do not share a process");
        }
        for element in [&hit, &focus] {
            match (
                element.CurrentIsEnabled().ok().map(|v| v.as_bool()),
                element.CurrentIsPassword().ok().map(|v| v.as_bool()),
            ) {
                (Some(false), _) | (_, Some(true)) => {
                    return Err(CaptureError::FallbackDisabled(
                        "protected or disabled text target".into(),
                    ))
                }
                (Some(true), Some(false)) => {}
                _ => return reject("could not verify enabled or password properties"),
            }
        }
        let Ok(role) = hit.CurrentControlType() else {
            return reject("no hit control type");
        };
        let direct_text = [
            UIA_TextControlTypeId,
            UIA_EditControlTypeId,
            UIA_DocumentControlTypeId,
            UIA_HyperlinkControlTypeId,
        ]
        .contains(&role);
        // WPS Writer and WPS PDF expose their document views as different
        // Group controls instead of TextPattern providers. Require the mouse
        // hit and keyboard focus to agree so unrelated groups never qualify.
        let wps_view = is_wps_document_view(&hit, role)
            && uia
                .CompareElements(&hit, &focus)
                .is_ok_and(|same| same.as_bool());
        // Opaque PDF/editor surfaces often expose just a pane plus the system text cursor.
        let mut cursor = CURSORINFO {
            cbSize: std::mem::size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        let opaque_text = [
            UIA_CustomControlTypeId,
            UIA_PaneControlTypeId,
            UIA_WindowControlTypeId,
        ]
        .contains(&role)
            && GetCursorInfo(&mut cursor).is_ok()
            && LoadCursorW(None, IDC_IBEAM).ok() == Some(cursor.hCursor);
        Ok(Some(MouseTarget {
            hit,
            focus,
            pid,
            role,
            legacy_text_target: direct_text || wps_view || opaque_text,
            wps_view,
        }))
    }
}

#[derive(Debug, PartialEq, Eq)]
enum ListAncestor {
    TextList,
    Document,
    Container,
    Interactive,
}

fn list_ancestor(role: UIA_CONTROLTYPE_ID, aria: &str) -> ListAncestor {
    use windows::Win32::UI::Accessibility::*;
    if [
        UIA_ButtonControlTypeId,
        UIA_CheckBoxControlTypeId,
        UIA_ComboBoxControlTypeId,
        UIA_MenuControlTypeId,
        UIA_MenuBarControlTypeId,
        UIA_MenuItemControlTypeId,
        UIA_RadioButtonControlTypeId,
        UIA_ScrollBarControlTypeId,
        UIA_SliderControlTypeId,
        UIA_TabControlTypeId,
        UIA_TabItemControlTypeId,
        UIA_ToolBarControlTypeId,
        UIA_TitleBarControlTypeId,
        UIA_TreeControlTypeId,
        UIA_TreeItemControlTypeId,
        UIA_WindowControlTypeId,
    ]
    .contains(&role)
        || matches!(
            aria,
            "navigation"
                | "complementary"
                | "listbox"
                | "tree"
                | "treegrid"
                | "menu"
                | "menubar"
                | "toolbar"
                | "tablist"
        )
    {
        return ListAncestor::Interactive;
    }
    if role == UIA_DocumentControlTypeId || role == UIA_EditControlTypeId {
        ListAncestor::Document
    } else if role == UIA_ListControlTypeId {
        if aria == "list" {
            ListAncestor::TextList
        } else {
            ListAncestor::Interactive
        }
    } else {
        ListAncestor::Container
    }
}

fn text_owner_at_hit(uia: &IUIAutomation, target: &MouseTarget) -> Option<IUIAutomationElement> {
    use windows::Win32::UI::Accessibility::UIA_ListItemControlTypeId;
    // Follow only the hit's parents, never seek selection in siblings or
    // unrelated documents. A native listbox option is not document text.
    unsafe {
        let is_list_item = target.role == UIA_ListItemControlTypeId;
        if is_list_item && target.hit.CurrentAriaRole().ok()? != "listitem" {
            return None;
        }
        let walker = uia.ControlViewWalker().ok()?;
        let mut element = target.hit.clone();
        let mut saw_list = !is_list_item;
        for depth in 0..12 {
            let role = if depth == 0 {
                target.role
            } else {
                element.CurrentControlType().ok()?
            };
            let aria = element.CurrentAriaRole().ok()?.to_string();
            match list_ancestor(role, &aria) {
                ListAncestor::TextList => saw_list = true,
                ListAncestor::Document => {
                    let available = element.CurrentIsEnabled().ok()?.as_bool()
                        && !element.CurrentIsPassword().ok()?.as_bool();
                    return (saw_list && available).then_some(element);
                }
                ListAncestor::Interactive => return None,
                ListAncestor::Container => {}
            }
            element = walker.GetParentElement(&element).ok()?;
            if element.CurrentProcessId().ok()? != target.pid {
                return None;
            }
        }
    }
    None
}

fn read_selection_at_hit(
    owner: IUIAutomationElement,
    target: &MouseTarget,
    mouse: &MouseQuery,
) -> Option<(TextSelection, Rect)> {
    use windows::Win32::UI::Accessibility::*;
    unsafe {
        let pattern = owner
            .GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
            .ok()?;
        let selection = read_pattern_selection(owner, &pattern).ok()??;
        // A real range that we cannot validate must not turn into a Copy
        // request, including when the provider stalls during validation.
        mouse.text_target.store(false, Ordering::Release);
        let bounds = selection_bounds(&selection.range, mouse.gesture)?;
        if target.role != UIA_ListItemControlTypeId && bounds.confirms(false) {
            return Some((selection, bounds.first));
        }
        // A range for the document itself cannot explain a release in blank
        // space. For a child, require it to overlap the selected text.
        if !bounds.confirms(true)
            || target.role == UIA_DocumentControlTypeId
            || target.role == UIA_EditControlTypeId
        {
            return None;
        }
        let hit_range = pattern.RangeFromChild(&target.hit).ok()?;
        let starts_before_hit_end = selection
            .range
            .CompareEndpoints(
                TextPatternRangeEndpoint_Start,
                &hit_range,
                TextPatternRangeEndpoint_End,
            )
            .ok()?;
        let ends_after_hit_start = selection
            .range
            .CompareEndpoints(
                TextPatternRangeEndpoint_End,
                &hit_range,
                TextPatternRangeEndpoint_Start,
            )
            .ok()?;
        // One endpoint can land in trailing whitespace on a selected line.
        // The other must still be near text, with a real overlap at the hit.
        text_ranges_overlap(starts_before_hit_end, ends_after_hit_start)
            .then_some((selection, bounds.first))
    }
}

fn text_ranges_overlap(start_vs_other_end: i32, end_vs_other_start: i32) -> bool {
    start_vs_other_end < 0 && end_vs_other_start > 0
}

fn is_wps_document_view(
    element: &IUIAutomationElement,
    role: windows::Win32::UI::Accessibility::UIA_CONTROLTYPE_ID,
) -> bool {
    use windows::Win32::UI::Accessibility::UIA_GroupControlTypeId;
    role == UIA_GroupControlTypeId
        && unsafe { element.CurrentClassName() }
            .is_ok_and(|class| class == "KxWpsView" || class == WPS_PDF_VIEW_CLASS)
}

fn owned_wps_view_at(
    focus: &IUIAutomationElement,
    point: windows::Win32::Foundation::POINT,
    release_overlay: usize,
) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        let overlay = GetAncestor(WindowFromPoint(point), GA_ROOT);
        if overlay.0 as usize != release_overlay {
            return false;
        }
        let owner = GetAncestor(overlay, GA_ROOTOWNER);
        if owner.is_invalid() || owner == overlay || owner != GetForegroundWindow() {
            return false;
        }
        let mut owner_pid = 0;
        let mut overlay_pid = 0;
        GetWindowThreadProcessId(owner, Some(&mut owner_pid));
        GetWindowThreadProcessId(overlay, Some(&mut overlay_pid));
        // WPS can host both the toolbar and its document provider in a
        // different process from the foreground window that owns the toolbar.
        focus
            .CurrentProcessId()
            .is_ok_and(|pid| pid != 0 && (pid as u32 == owner_pid || pid as u32 == overlay_pid))
            && focus
                .CurrentControlType()
                .is_ok_and(|role| is_wps_document_view(focus, role))
            && focus.CurrentBoundingRectangle().is_ok_and(|rect| {
                point.x >= rect.left
                    && point.x < rect.right
                    && point.y >= rect.top
                    && point.y < rect.bottom
            })
    }
}

fn capture_via_uia(
    uia: &IUIAutomation,
    mouse: Option<MouseQuery>,
) -> Result<CapturedText, CaptureError> {
    let start = Instant::now();
    let (selection, selection_rect) = if let Some(mouse) = &mouse {
        let (selection, rect) = read_mouse_selection(uia, mouse)?;
        (selection, Some(rect))
    } else {
        let selection =
            read_selection(uia)?.ok_or_else(|| CaptureError::NoText("没有选中的文本".into()))?;
        let rect = text_range_first_rect(&selection.range);
        (selection, rect)
    };
    let editable = selection_editable(uia, &selection);
    let selection_id = if editable == Some(true) {
        selection_identity(&selection)
    } else {
        None
    };
    Ok(CapturedText {
        editable,
        selection_id,
        selection_rect,
        text: selection.text,
        source: CaptureSource::Uia,
        elapsed: start.elapsed(),
    })
}

fn read_mouse_selection(
    uia: &IUIAutomation,
    mouse: &MouseQuery,
) -> Result<(TextSelection, Rect), CaptureError> {
    let target = inspect_mouse_target(uia, mouse.gesture)?
        .ok_or_else(|| CaptureError::Channel("mouse text target unavailable".into()))?;

    // Existing permission to use the clipboard is independent of new read-only proof.
    // Preserve it for existing targets (including the independently verified WPS view).
    let focused = if target.legacy_text_target {
        mouse.text_target.store(true, Ordering::Release);
        match read_selection_from(uia, target.focus.clone()) {
            Ok(Some(selection)) => {
                mouse.text_target.store(false, Ordering::Release);
                match selection_bounds(&selection.range, mouse.gesture) {
                    Some(bounds) if bounds.confirms(false) => return Ok((selection, bounds.first)),
                    _ => Err(CaptureError::FallbackDisabled(
                        "focused selection did not match the mouse gesture".into(),
                    )),
                }
            }
            Err(error @ CaptureError::FallbackDisabled(_)) => return Err(error),
            other => other,
        }
    } else {
        Ok(None)
    };
    // Verified WPS view fallback is intentionally unchanged. Other providers can
    // expose the real selection through the hit document, not the focused element.
    if !target.wps_view {
        if let Some(owner) = text_owner_at_hit(uia, &target) {
            if let Some(proven) = read_selection_at_hit(owner, &target, mouse) {
                super::clipboard_fallback::trace_log(&format!(
                    "[uia] verified text selection from hit document: control type {}",
                    target.role.0
                ));
                return Ok(proven);
            }
        }
    }
    if target.legacy_text_target && mouse.text_target.load(Ordering::Acquire) {
        focused?;
        Err(CaptureError::Channel("empty UIA selection".into()))
    } else {
        super::clipboard_fallback::trace_log(&format!(
            "[uia] mouse selection could not be verified: control type {}",
            target.role.0
        ));
        Err(CaptureError::FallbackDisabled(
            "no verified text selection at mouse target".into(),
        ))
    }
}

/// UIA coordinates and the hook use physical screen pixels. Test each line, not
/// the enclosing union: empty space between two wrapped lines is not selected text.
struct SelectionBounds {
    first: Rect,
    press: PointEvidence,
    release: PointEvidence,
}

#[derive(Default, PartialEq, Eq, PartialOrd, Ord)]
enum PointEvidence {
    #[default]
    Outside,
    SameLine,
    NearText,
}

impl SelectionBounds {
    fn confirms(&self, semantic_overlap: bool) -> bool {
        use PointEvidence::*;
        matches!((&self.press, &self.release), (NearText, NearText))
            || (semantic_overlap
                && matches!(
                    (&self.press, &self.release),
                    (NearText, SameLine) | (SameLine, NearText)
                ))
    }
}

fn point_evidence(point: Point, rect: Rect) -> PointEvidence {
    use PointEvidence::*;
    let line = rect.bottom.saturating_sub(rect.top);
    let vertical = (line / 5).clamp(2, 8);
    if point.y < rect.top.saturating_sub(vertical) || point.y > rect.bottom.saturating_add(vertical)
    {
        return Outside;
    }
    // Character rounding, DPI and small trailing whitespace are common at release.
    let horizontal = (line / 2).clamp(4, 20);
    if (rect.left.saturating_sub(horizontal)..=rect.right.saturating_add(horizontal))
        .contains(&point.x)
    {
        NearText
    } else {
        SameLine
    }
}

fn selection_bounds(
    range: &IUIAutomationTextRange,
    gesture: MouseGesture,
) -> Option<SelectionBounds> {
    let array = OwnedSafeArray(unsafe { range.GetBoundingRectangles().ok()? });
    bounds_from_rect_array(&array, gesture)
}

fn bounds_from_rect_array(
    array: &OwnedSafeArray,
    gesture: MouseGesture,
) -> Option<SelectionBounds> {
    if !array.has_type(windows::Win32::System::Variant::VT_R8) {
        return None;
    }
    let (lo, hi) = array.bounds()?;
    let count = ((i64::from(hi) - i64::from(lo) + 1) / 4).max(0);
    // Sample both ends so multi-page selections do not turn into an unbounded
    // copy or scan. Genuine drag endpoints are near the outer lines.
    let mut first = None;
    let mut press = PointEvidence::Outside;
    let mut release = PointEvidence::Outside;
    for n in (0..count.min(16)).chain(count.saturating_sub(16).max(16)..count) {
        let offset = (i64::from(lo) + n * 4) as i32;
        let Some(rect) = rect_values_at(array, offset).and_then(rect_from_values) else {
            continue;
        };
        first.get_or_insert(rect);
        press = press.max(point_evidence(gesture.press, rect));
        release = release.max(point_evidence(gesture.release, rect));
        if press == PointEvidence::NearText && release == PointEvidence::NearText {
            break;
        }
    }
    Some(SelectionBounds {
        first: first?,
        press,
        release,
    })
}

/// First bounding rect of a text range, physical px, y-down.
///
/// GetBoundingRectangles returns a SAFEARRAY of R8 flats: L,T,W,H,L,T,W,H…
fn text_range_first_rect(range: &IUIAutomationTextRange) -> Option<Rect> {
    let array = OwnedSafeArray(unsafe { range.GetBoundingRectangles().ok()? });
    first_rect_values(&array).and_then(rect_from_values)
}

fn rect_from_values([l, t, w, h]: [f64; 4]) -> Option<Rect> {
    if ![l, t, w, h].into_iter().all(f64::is_finite) || w <= 0.0 || h <= 0.0 {
        return None;
    }
    let rect = Rect {
        left: l.round() as i32,
        top: t.round() as i32,
        right: (l + w).round() as i32,
        bottom: (t + h).round() as i32,
    };
    (rect.left < rect.right && rect.top < rect.bottom).then_some(rect)
}

/// Only read the first rectangle: avoid allocating/copying every visual line.
fn first_rect_values(array: &OwnedSafeArray) -> Option<[f64; 4]> {
    if !array.has_type(windows::Win32::System::Variant::VT_R8) {
        return None;
    }
    let (lo, hi) = array.bounds()?;
    if i64::from(hi) - i64::from(lo) + 1 < 4 {
        return None;
    }
    rect_values_at(array, lo)
}

fn rect_values_at(array: &OwnedSafeArray, first: i32) -> Option<[f64; 4]> {
    use windows::Win32::System::Ole::SafeArrayGetElement;
    unsafe {
        let mut out = [0.0; 4];
        for (offset, value) in out.iter_mut().enumerate() {
            let index = first.checked_add(offset as i32)?;
            SafeArrayGetElement(array.0, &index, (value as *mut f64).cast()).ok()?;
        }
        Some(out)
    }
}

/// Public capture handle; clones share one worker, replacing it if wedged.
#[derive(Clone)]
pub struct UiaCapture {
    worker: Arc<Mutex<Worker>>,
}

impl UiaCapture {
    pub fn spawn() -> Self {
        Self {
            worker: Arc::new(Mutex::new(Worker::spawn())),
        }
    }

    pub fn capture(
        &self,
        _anchor: &CaptureAnchor,
        deadline: Duration,
    ) -> Result<CapturedText, CaptureError> {
        self.capture_at(None, deadline)
    }

    pub(super) fn capture_at(
        &self,
        gesture: Option<MouseGesture>,
        deadline: Duration,
    ) -> Result<CapturedText, CaptureError> {
        let mouse = gesture.map(|gesture| MouseQuery {
            gesture,
            text_target: Arc::new(AtomicBool::new(false)),
        });
        let deadline = deadline.min(UIA_SOFT_DEADLINE);
        let (reply_tx, reply_rx) = std::sync::mpsc::channel();

        {
            let mut guard = self.worker.lock().unwrap();
            if !guard.healthy() {
                *guard = Worker::spawn(); // wedged → fresh STA thread
            }
            let job = Job::Capture(CaptureJob {
                mouse: mouse.clone(),
                reply: reply_tx.clone(),
            });
            if guard.tx.send(job).is_err() {
                *guard = Worker::spawn();
                guard
                    .tx
                    .send(Job::Capture(CaptureJob {
                        mouse: mouse.clone(),
                        reply: reply_tx,
                    }))
                    .map_err(|_| CaptureError::Channel("UIA worker unreachable".into()))?;
            }
        }

        match reply_rx.recv_timeout(deadline) {
            Ok(result) => result,
            Err(RecvTimeoutError::Timeout) => {
                // Mark busy so `healthy()` triggers replacement after the
                // hard-hang window; report the soft miss now.
                if let Ok(guard) = self.worker.lock() {
                    let mut busy = guard.busy_since.lock().unwrap();
                    if busy.is_none() {
                        *busy = Some(Instant::now());
                    }
                }
                if mouse
                    .as_ref()
                    .is_none_or(|m| m.text_target.load(Ordering::Acquire))
                {
                    Err(CaptureError::NoText("UIA deadline exceeded".into()))
                } else {
                    Err(CaptureError::Channel(
                        "mouse target could not be verified".into(),
                    ))
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                Err(CaptureError::Channel("UIA worker died".into()))
            }
        }
    }

    /// Short, read-only capability probe used after clipboard capture. It does
    /// not attempt to read text and never turns an unknown state into writable.
    pub fn probe_focused_editable(&self, deadline: Duration) -> Option<bool> {
        let deadline = deadline.min(UIA_SOFT_DEADLINE);
        let (reply_tx, reply_rx) = std::sync::mpsc::channel();
        {
            let mut guard = self.worker.lock().unwrap();
            if !guard.healthy() {
                *guard = Worker::spawn();
            }
            guard
                .tx
                .send(Job::EditableProbe(EditableProbeJob { reply: reply_tx }))
                .ok()?;
        }
        reply_rx.recv_timeout(deadline).ok().flatten()
    }
}

impl TextCapture for UiaCapture {
    fn capture(
        &self,
        anchor: &CaptureAnchor,
        deadline: Duration,
    ) -> Result<CapturedText, CaptureError> {
        self.capture(anchor, deadline)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Ole::{SafeArrayCreateVector, SafeArrayPutElement};
    use windows::Win32::System::Variant::VT_R8;

    #[test]
    fn list_context_accepts_document_lists_but_not_widgets() {
        use windows::Win32::UI::Accessibility::*;
        assert_eq!(
            list_ancestor(UIA_ListControlTypeId, "list"),
            ListAncestor::TextList
        );
        assert_eq!(
            list_ancestor(UIA_DocumentControlTypeId, "document"),
            ListAncestor::Document
        );
        assert_eq!(
            list_ancestor(UIA_GroupControlTypeId, "article"),
            ListAncestor::Container
        );
        assert_eq!(
            list_ancestor(UIA_ListControlTypeId, "listbox"),
            ListAncestor::Interactive
        );
        assert_eq!(
            list_ancestor(UIA_ListControlTypeId, ""),
            ListAncestor::Interactive
        );
        assert_eq!(
            list_ancestor(UIA_MenuControlTypeId, ""),
            ListAncestor::Interactive
        );
        assert_eq!(
            list_ancestor(UIA_GroupControlTypeId, "navigation"),
            ListAncestor::Interactive
        );
    }

    #[test]
    fn list_selection_requires_overlap_with_the_hit_item_not_just_adjacency() {
        assert!(text_ranges_overlap(-1, 1));
        assert!(!text_ranges_overlap(0, 1));
        assert!(!text_ranges_overlap(-1, 0));
        assert!(!text_ranges_overlap(1, 1));
        assert!(!text_ranges_overlap(-1, -1));
    }

    fn fixture_bounds(rects: &[[f64; 4]], press: Point, release: Point) -> Option<SelectionBounds> {
        unsafe {
            let array = OwnedSafeArray(SafeArrayCreateVector(VT_R8, 5, (rects.len() * 4) as u32));
            assert!(!array.0.is_null());
            for (offset, value) in rects.iter().flatten().enumerate() {
                SafeArrayPutElement(array.0, &(5 + offset as i32), (value as *const f64).cast())
                    .unwrap();
            }
            bounds_from_rect_array(
                &array,
                MouseGesture {
                    press,
                    release,
                    release_overlay: None,
                },
            )
        }
    }

    #[test]
    fn geometry_confirms_both_ends_and_does_not_use_a_union() {
        let rects = [[100., 10., 120., 16.], [100., 50., 40., 16.]];
        let p = |x, y| Point { x, y };
        for (press, release) in [(p(100, 18), p(142, 57)), (p(142, 57), p(100, 18))] {
            assert!(fixture_bounds(&rects, press, release)
                .unwrap()
                .confirms(false));
        }
        assert!(!fixture_bounds(&rects, p(100, 18), p(170, 34))
            .unwrap()
            .confirms(true));
        assert!(!fixture_bounds(&rects, p(100, 170), p(140, 57))
            .unwrap()
            .confirms(true));
    }

    #[test]
    fn trailing_whitespace_needs_an_overlapping_child_and_one_real_endpoint() {
        let rects = [[100., 10., 120., 16.]];
        let p = |x| Point { x, y: 18 };
        let bounds = fixture_bounds(&rects, p(100), p(265)).unwrap();
        assert!(!bounds.confirms(false));
        assert!(bounds.confirms(true));
        let both_blank = fixture_bounds(&rects, p(45), p(265)).unwrap();
        assert!(!both_blank.confirms(true));
    }

    #[test]
    fn bounded_scan_still_checks_the_last_rect_of_a_long_selection() {
        let rects = (0..80)
            .map(|i| [10., f64::from(i) * 20., 100., 16.])
            .collect::<Vec<_>>();
        let bounds =
            fixture_bounds(&rects, Point { x: 10, y: 8 }, Point { x: 110, y: 1588 }).unwrap();
        assert!(bounds.confirms(false));
        assert_eq!(
            bounds.first,
            Rect {
                left: 10,
                top: 0,
                right: 110,
                bottom: 16
            }
        );
    }

    #[test]
    fn reads_only_first_rect_and_handles_nonzero_array_bounds() {
        unsafe {
            let array = OwnedSafeArray(SafeArrayCreateVector(VT_R8, 5, 8));
            assert!(!array.0.is_null());
            for (offset, value) in [10.0f64, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0]
                .iter()
                .enumerate()
            {
                SafeArrayPutElement(array.0, &(5 + offset as i32), (value as *const f64).cast())
                    .unwrap();
            }
            assert_eq!(first_rect_values(&array), Some([10.0, 20.0, 30.0, 40.0]));
            // The owning guard releases the provider allocation on every exit path.
        }
    }

    #[test]
    fn rejects_null_and_incomplete_rectangles() {
        assert_eq!(
            first_rect_values(&OwnedSafeArray(std::ptr::null_mut())),
            None
        );
        unsafe {
            let short = OwnedSafeArray(SafeArrayCreateVector(VT_R8, 0, 3));
            assert_eq!(first_rect_values(&short), None);
            let wrong_type = OwnedSafeArray(SafeArrayCreateVector(
                windows::Win32::System::Variant::VT_I4,
                0,
                4,
            ));
            assert_eq!(first_rect_values(&wrong_type), None);
        }
    }
}
