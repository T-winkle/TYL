//! A native file drag must outlive the translation popup, which hides on blur.
use block2::RcBlock;
use objc2::{
    define_class, msg_send, rc::Retained, runtime::ProtocolObject, AnyThread, DefinedClass,
    MainThreadMarker, MainThreadOnly,
};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSCursor, NSDragOperation, NSDraggingContext, NSDraggingItem,
    NSDraggingSession, NSDraggingSource, NSEvent, NSFloatingWindowLevel, NSFont, NSImageScaling,
    NSImageView, NSPanel, NSScreen, NSTextAlignment, NSTextField, NSWindowCollectionBehavior,
    NSWindowStyleMask, NSWorkspace,
};
use objc2_foundation::{
    NSArray, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, NSTimer, NSURL,
};
use std::{cell::RefCell, path::Path, ptr::NonNull};

use crate::i18n::text;

define_class!(
    #[unsafe(super(NSImageView))]
    #[name = "TYLPermissionIcon"]
    #[ivars = Retained<NSURL>]
    struct PermissionIcon;

    impl PermissionIcon {
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _: Option<&NSEvent>) -> bool { true }

        #[unsafe(method(mouseDownCanMoveWindow))]
        fn mouse_down_can_move_window(&self) -> bool { false }

        #[unsafe(method(resetCursorRects))]
        fn reset_cursor_rects(&self) {
            self.addCursorRect_cursor(self.bounds(), &NSCursor::openHandCursor());
        }

        // Leave tracking to AppKit so a click alone doesn't start a drag.
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _: &NSEvent) {}

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            let Some(icon) = self.image() else { return };
            let item = NSDraggingItem::initWithPasteboardWriter(
                NSDraggingItem::alloc(), ProtocolObject::from_ref(&**self.ivars()),
            );
            // NSImage is a supported dragging frame representation.
            unsafe { item.setDraggingFrame_contents(self.bounds(), Some(&icon)) };
            self.beginDraggingSessionWithItems_event_source(
                &NSArray::from_retained_slice(&[item]), event, ProtocolObject::from_ref(self),
            );
        }
    }

    unsafe impl NSObjectProtocol for PermissionIcon {}
    unsafe impl NSDraggingSource for PermissionIcon {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn operations(&self, _: &NSDraggingSession, _: NSDraggingContext) -> NSDragOperation {
            // Never offer to move or delete the installed application.
            NSDragOperation::Copy | NSDragOperation::Link | NSDragOperation::Generic
        }
    }
);

thread_local! {
    static PANEL: RefCell<Option<Retained<NSPanel>>> = const { RefCell::new(None) };
}

pub(super) fn show(bundle: &Path, language: &str, on_granted: impl Fn() + 'static) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    if tyl_platform::backend::accessibility_trusted() {
        return;
    }
    if let Some(panel) = PANEL.with_borrow(Clone::clone) {
        panel.orderFrontRegardless();
        return;
    }
    let Some(url) = NSURL::from_directory_path(bundle) else {
        return;
    };
    let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(mtm),
        NSRect::new(NSPoint::ZERO, NSSize::new(212.0, 145.0)),
        NSWindowStyleMask::Titled
            | NSWindowStyleMask::Closable
            | NSWindowStyleMask::NonactivatingPanel,
        NSBackingStoreType::Buffered,
        false,
    );
    // The retained reference in PANEL owns the window until dismissal.
    unsafe { panel.setReleasedWhenClosed(false) };
    panel.setTitle(&NSString::from_str(text(
        language,
        "TYL 辅助功能",
        "TYL Accessibility",
    )));
    panel.setHidesOnDeactivate(false);
    panel.setFloatingPanel(true);
    panel.setLevel(NSFloatingWindowLevel);
    panel.setCollectionBehavior(
        NSWindowCollectionBehavior::MoveToActiveSpace
            | NSWindowCollectionBehavior::FullScreenAuxiliary,
    );
    panel.setMovableByWindowBackground(true);
    let Some(content) = panel.contentView() else {
        return;
    };
    let image =
        NSWorkspace::sharedWorkspace().iconForFile(&NSString::from_str(&bundle.to_string_lossy()));
    let frame = NSRect::new(NSPoint::new(68.0, 61.0), NSSize::new(76.0, 76.0));
    let view = PermissionIcon::alloc(mtm).set_ivars(url);
    let view: Retained<PermissionIcon> = unsafe { msg_send![super(view), initWithFrame: frame] };
    view.setImage(Some(&image));
    view.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
    content.addSubview(&view);

    let label = |title: &str, y: f64| {
        let label = NSTextField::labelWithString(&NSString::from_str(title), mtm);
        label.setAlignment(NSTextAlignment::Center);
        label.setFrame(NSRect::new(NSPoint::new(4.0, y), NSSize::new(204.0, 20.0)));
        content.addSubview(&label);
        label
    };
    label(
        text(
            language,
            "将图标拖入「辅助功能」",
            "Drag icon into Accessibility",
        ),
        34.0,
    )
    .setFont(Some(&NSFont::boldSystemFontOfSize(13.0)));
    let hint = label(
        text(
            language,
            "已在列表中？直接开启 TYL",
            "Already listed? Turn on TYL.",
        ),
        12.0,
    );
    hint.setFont(Some(&NSFont::systemFontOfSize(12.0)));
    hint.setTextColor(Some(&NSColor::secondaryLabelColor()));

    if let Some(screen) = NSScreen::mainScreen(mtm) {
        let area = screen.visibleFrame();
        panel.setFrameOrigin(NSPoint::new(
            area.origin.x + 24.0,
            area.origin.y + (area.size.height - panel.frame().size.height) / 2.0,
        ));
    }
    panel.orderFrontRegardless();
    PANEL.set(Some(panel));

    // Poll only while this panel is visible. The timer runs on the main run loop.
    let tick = RcBlock::new(move |timer: NonNull<NSTimer>| {
        let visible =
            PANEL.with_borrow(|slot| slot.as_ref().is_some_and(|panel| panel.isVisible()));
        if tyl_platform::backend::accessibility_trusted() {
            on_granted();
        } else if visible {
            return;
        }
        unsafe { timer.as_ref() }.invalidate();
        if let Some(panel) = PANEL.take() {
            panel.orderOut(None);
        }
    });
    unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(0.8, true, &tick) };
}
