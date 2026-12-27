//! 热键 → 锚点 → 取词 → 定位 → 弹窗 → 翻译 的编排。
//!
//! 时序关键点：弹窗显示不等翻译（翻译流式补上）；取词在工作线程执行，
//! UI 线程只做窗口操作和事件推送。

mod cache;

pub(crate) use cache::clear as clear_cached_results;
use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tyl_core::capture::CaptureOutcome;
use tyl_core::locator::{place_popup, Point, Rect, Size};

use crate::settings::{Settings, StackedRequest, RESULT_DISPLAY_TABS};
use crate::translate;
use crate::window_ctl;

pub(crate) const TRANSLATE_EVENT: &str = "tyl://translate";

#[derive(Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RequestKind {
    Automatic,
    Manual,
    Retry,
}

#[derive(Default)]
struct EngineRequests {
    request_id: u64,
    translation_revision: u64,
    engines: HashSet<String>,
    failed: HashSet<String>,
    // Only built-in IDs and failure times survive the current selection.
    failures: BTreeMap<String, (u8, Instant)>,
}

const COOLDOWN: Duration = Duration::from_secs(30);
const COOLING_DOWN: &str = "cooldown";
static REQUESTS: std::sync::LazyLock<Mutex<EngineRequests>> =
    std::sync::LazyLock::new(|| Mutex::new(EngineRequests::default()));

impl EngineRequests {
    fn claim(&mut self, request_id: u64, revision: u64, engine: &str, kind: RequestKind) -> bool {
        if kind == RequestKind::Retry {
            return (request_id, revision) == (self.request_id, self.translation_revision)
                && self.failed.remove(engine);
        }
        if (request_id, revision) < (self.request_id, self.translation_revision) {
            return false;
        }
        if (request_id, revision) != (self.request_id, self.translation_revision) {
            self.request_id = request_id;
            self.translation_revision = revision;
            self.engines.clear();
            self.failed.clear();
        }
        self.engines.insert(engine.into())
    }

    fn cooling_down(&self, engine: &str, kind: RequestKind, now: Instant) -> bool {
        kind == RequestKind::Automatic
            && self
                .failures
                .get(engine)
                .is_some_and(|&(count, last)| count >= 2 && now.duration_since(last) < COOLDOWN)
    }

    fn finish(
        &mut self,
        request_id: u64,
        revision: u64,
        engine: &str,
        error: Option<&str>,
        now: Instant,
    ) {
        if (request_id, revision) != (self.request_id, self.translation_revision) {
            return;
        }
        let Some(error) = error else {
            self.failures.remove(engine);
            return;
        };
        self.failed.insert(engine.into());
        if crate::settings::is_ai_id(engine)
            || error == COOLING_DOWN
            || error.starts_with("unsupported language pair")
            || error == crate::settings::INVALID_PROXY
        {
            return;
        }
        let (count, last) = self.failures.entry(engine.into()).or_insert((0, now));
        *count = if now.duration_since(*last) < COOLDOWN {
            count.saturating_add(1)
        } else {
            1
        };
        *last = now;
    }
}

pub(crate) fn reset_cooldowns() {
    REQUESTS.lock().unwrap().failures.clear();
}

/// 推给前端的事件载荷（Popup.tsx 的 CapturedPayload 对应）。
#[derive(Serialize, Clone)]
pub struct CapturedEvent {
    /// 本次划词请求 ID。前端用它隔离并发请求，防止旧译文覆盖新选区。
    pub request_id: u64,
    pub text: String,
    pub source: SourceInfo,
    pub elapsed_ms: u64,
    pub target_exe: Option<String>,
    /// 本次参与翻译的引擎列表（主引擎在前）。
    pub engines: Vec<String>,
    pub engine_names: BTreeMap<String, String>,
    /// Keep the configured ordering independent of the first engine shown.
    pub result_display: String,
    pub initial_engine: Option<String>,
    pub remember_last_engine: bool,
    pub stacked_request: StackedRequest,
    pub source_language: String,
    pub detected_source_language: String,
    pub target_language: String,
    pub translation_revision: u64,
    /// 初始窗口位于选区上方；后续增高时保持底边，避免盖住原文。
    pub grow_upward: bool,
    pub theme: String,
    pub color_scheme: String,
    pub language: String,
    pub show_source: bool,
    pub is_word: bool,
    pub dictionary: bool,
    pub can_replace: bool,
    pub replace_requires_verification: bool,
    #[cfg(feature = "memory-bench")]
    pub benchmark: bool,
}

#[derive(Serialize, Clone)]
pub struct SourceInfo {
    pub kind: &'static str,
    pub restored: Option<bool>,
}

/// 翻译流事件（前端 tyl://translate）。
#[derive(Serialize, Clone)]
pub struct TranslateEvent {
    /// 对应 [`CapturedEvent::request_id`]。
    pub request_id: u64,
    /// "start" | "chunk" | "done" | "error" | "dict"
    pub phase: &'static str,
    pub text: String,
    /// Built-in engine, AI profile ID (`llm:…`), or `dict`.
    pub service: String,
    pub translation_revision: u64,
}

/// 管线状态：持有平台取词器 + 防抖计数。
pub struct Pipeline {
    #[allow(clippy::struct_field_names)]
    capture: crate::platform_capture::CaptureHandle,
    /// 热键连打防抖：递增的代际号，过期的取词/翻译结果直接丢弃。
    generation: Arc<AtomicU64>,
    /// 平台取词单飞锁。翻译请求可以并行，但 UIA/剪贴板取词不能重叠。
    capture_in_flight: AtomicBool,
    capture_lock: Mutex<()>,
    // The captured labels and all eager/lazy requests use the same settings.
    capture_settings: Mutex<Option<(u64, Arc<Settings>)>>,
    // Keep only the last visible text engine for this app session.
    last_engine_tab: Mutex<Option<String>>,
    /// 共享 tokio runtime（翻译请求）。
    rt: tokio::runtime::Handle,
}

impl Pipeline {
    pub fn new() -> Self {
        Self {
            capture: crate::platform_capture::spawn_capture(),
            generation: Arc::new(AtomicU64::new(0)),
            capture_in_flight: AtomicBool::new(false),
            capture_lock: Mutex::new(()),
            capture_settings: Mutex::new(None),
            last_engine_tab: Mutex::new(None),
            rt: crate::runtime::handle(),
        }
    }

    pub fn revision(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    pub fn invalidate(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::AcqRel) + 1
    }

    pub(crate) fn clear_capture_settings(&self) {
        *self.capture_settings.lock().unwrap() = None;
    }

    pub(crate) fn local_dictionary_for(
        &self,
        request_id: u64,
    ) -> Option<translate::local_dictionary::LocalDictionary> {
        let capture = self.capture_settings.lock().unwrap();
        let (id, settings) = capture.as_ref()?;
        if *id != request_id
            || self.revision() != request_id
            || settings.dictionary.provider != crate::settings::DICTIONARY_LOCAL
        {
            return None;
        }
        settings.dictionary.local.clone()
    }

    fn initial_engine(&self, cfg: &Settings) -> Option<String> {
        let remembered = self.last_engine_tab.lock().unwrap();
        pick_initial_engine(cfg, remembered.as_deref()).map(str::to_owned)
    }

    pub(crate) fn remember_engine_tab(&self, request_id: u64, engine: String) {
        let capture = self.capture_settings.lock().unwrap();
        if self.revision() == request_id
            && capture.as_ref().is_some_and(|(id, cfg)| {
                *id == request_id && cfg.remembers_engine_tab() && cfg.engines.contains(&engine)
            })
        {
            *self.last_engine_tab.lock().unwrap() = Some(engine);
        }
    }

    pub(crate) fn engine_request(
        &self,
        request_id: u64,
        translation_revision: u64,
        source_language: String,
        target_language: String,
        engine: &str,
    ) -> Option<(Arc<Settings>, GenerationGuard)> {
        let cfg = {
            let capture = self.capture_settings.lock().unwrap();
            let (id, cfg) = capture.as_ref()?;
            (*id == request_id && cfg.engines.iter().any(|id| id == engine))
                .then(|| Arc::clone(cfg))?
        };
        let guard = GenerationGuard {
            generation: Arc::clone(&self.generation),
            request_id,
            translation_revision,
            source_language,
            target_language,
        };
        (!guard.is_stale()).then_some((cfg, guard))
    }

    pub fn on_selection(
        &self,
        app: &AppHandle,
        gen: u64,
        selection: crate::selection_monitor::Selection,
    ) {
        if let Err(e) = run_capture_and_show(app.clone(), self, gen, Some(selection)) {
            crate::logger::warn(&e);
        }
    }

    /// 热键回调（global-shortcut 线程）——必须立即返回，工作丢给线程。
    pub fn on_hotkey(app: AppHandle, pipeline: Arc<Pipeline>) {
        if pipeline
            .capture_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            crate::logger::trace("取词仍在进行：已忽略重叠请求，避免剪贴板事务冲突");
            return;
        }

        let gen = pipeline.invalidate();
        std::thread::spawn(move || {
            struct CaptureFlightGuard<'a>(&'a AtomicBool);
            impl Drop for CaptureFlightGuard<'_> {
                fn drop(&mut self) {
                    self.0.store(false, Ordering::Release);
                }
            }
            let _flight = CaptureFlightGuard(&pipeline.capture_in_flight);
            #[cfg(target_os = "windows")]
            crate::desktop_actions::invalidate();
            if let Err(e) = run_capture_and_show(app, &pipeline, gen, None) {
                crate::logger::error(&format!("[tyl] pipeline error: {e}"));
            }
        });
    }
}

fn dictionary_query<'a>(text: &'a str, target: &str, cfg: &Settings) -> Option<&'a str> {
    if !cfg.dictionary.enabled || target != "zh-CN" {
        return None;
    }
    if cfg.dictionary.provider == crate::settings::DICTIONARY_LOCAL {
        translate::local_dictionary::selected_word(text)
    } else {
        translate::dictionary::is_single_word(text).then_some(text)
    }
}

/// 取词完成即触发翻译或词典（不等弹窗显示——网络往返与渲染并行）。
/// 整句先请求主引擎，失败时按配置顺序自动降级；其他 tab 仍按需加载。
/// 单词走词典卡片，LLM 保持流式。代际号防抖：旧任务事件被丢弃。
fn spawn_translation(
    app: AppHandle,
    pipeline: &Pipeline,
    gen: u64,
    text: String,
    direction: translate::TranslationDirection,
    cfg: Arc<Settings>,
    initial_engine: Option<String>,
) {
    let guard = GenerationGuard {
        generation: Arc::clone(&pipeline.generation),
        request_id: gen,
        translation_revision: 0,
        source_language: direction.source,
        target_language: direction.target,
    };

    let rt = pipeline.rt.clone();
    std::thread::spawn(move || {
        if guard.is_stale() {
            return;
        }

        if let Some(query) = dictionary_query(&text, &guard.target_language, &cfg) {
            // 单词只请求词典；前端进入引擎视图或词典失败时按需请求译文。
            guard.emit(&app, "start", String::new(), "dict");
            if cfg.dictionary.provider == crate::settings::DICTIONARY_LOCAL {
                let result = cfg
                    .dictionary
                    .local
                    .as_ref()
                    .ok_or(())
                    .and_then(|dictionary| translate::local_dictionary::lookup(query, dictionary));
                let (phase, payload) = match result {
                    Ok(Some(entry)) => (
                        "local_dict",
                        serde_json::to_string(&entry).unwrap_or_default(),
                    ),
                    Ok(None) => ("local_missing", String::new()),
                    Err(()) => ("local_error", String::new()),
                };
                guard.emit(&app, phase, payload, "dict");
                return;
            }
            let provider = &cfg.dictionary.provider;
            let key = cache::key(&guard, &format!("dict:{provider}"), query);
            if let Some(payload) = cache::get(key, RequestKind::Automatic) {
                guard.emit(&app, "dict", payload, "dict");
                return;
            }
            match rt.block_on(translate::dictionary::lookup(query, provider)) {
                Ok(entry) => {
                    let payload = serde_json::to_string(&entry).unwrap_or_default();
                    cache::remember(&guard, key, &payload);
                    guard.emit(&app, "dict", payload, "dict");
                }
                Err(_) => {
                    crate::logger::warn("[dict] 查询失败，转为按需引擎翻译");
                    guard.emit(&app, "error", "词典暂不可用".into(), "dict");
                }
            }
        } else {
            translate_for_mode(&app, &rt, text, cfg, guard, initial_engine.as_deref());
        }
    });
}

/// 把所有翻译事件绑定到一次划词请求；请求过期后后端也停止继续推送。
#[derive(Clone)]
pub(crate) struct GenerationGuard {
    generation: Arc<AtomicU64>,
    request_id: u64,
    translation_revision: u64,
    source_language: String,
    target_language: String,
}

impl GenerationGuard {
    fn is_stale(&self) -> bool {
        self.generation.load(Ordering::SeqCst) != self.request_id
    }

    fn emit(&self, app: &AppHandle, phase: &'static str, text: String, service: &str) -> bool {
        self.emit_named(app, TRANSLATE_EVENT, phase, text, service)
    }

    fn emit_named(
        &self,
        app: &AppHandle,
        event: &str,
        phase: &'static str,
        text: String,
        service: &str,
    ) -> bool {
        if self.is_stale() {
            return false;
        }
        let _ = app.emit(
            event,
            TranslateEvent {
                request_id: self.request_id,
                phase,
                text,
                service: service.into(),
                translation_revision: self.translation_revision,
            },
        );
        true
    }
}

fn pick_initial_engine<'a>(cfg: &'a Settings, remembered: Option<&str>) -> Option<&'a str> {
    remembered
        .filter(|_| cfg.remembers_engine_tab())
        .and_then(|id| cfg.engines.iter().find(|engine| engine.as_str() == id))
        .or_else(|| cfg.engines.first())
        .map(String::as_str)
}

/// Tabs and on-demand stacks start one engine. Only tab mode is allowed to
/// fall back automatically, and fallback skips user-configured AI profiles.
pub(crate) fn translate_for_mode(
    app: &AppHandle,
    rt: &tokio::runtime::Handle,
    text: String,
    cfg: Arc<Settings>,
    guard: GenerationGuard,
    initial_engine: Option<&str>,
) {
    if cfg.requests_all_engines() {
        let text: Arc<str> = text.into();
        for (index, _) in cfg.engines.iter().enumerate() {
            let app = app.clone();
            let cfg = Arc::clone(&cfg);
            let guard = guard.clone();
            let text = Arc::clone(&text);
            let rt = rt.clone();
            std::thread::spawn(move || {
                rt.block_on(translate_engine(
                    &app,
                    &cfg,
                    &guard,
                    &cfg.engines[index],
                    &text,
                    RequestKind::Automatic,
                ));
            });
        }
        return;
    }

    let Some(primary) = initial_engine else {
        return;
    };
    let run = |engine: &str| {
        rt.block_on(translate_engine(
            app,
            &cfg,
            &guard,
            engine,
            &text,
            RequestKind::Automatic,
        ))
    };
    if run(primary) != EngineResult::MayFallback || cfg.result_display != RESULT_DISPLAY_TABS {
        return;
    }
    for engine in fallback_engine_ids(&cfg, primary) {
        if guard.is_stale() || run(engine) == EngineResult::Finished {
            break;
        }
    }
}

fn fallback_engine_ids<'a>(cfg: &'a Settings, skip: &'a str) -> impl Iterator<Item = &'a str> {
    cfg.engines
        .iter()
        .map(String::as_str)
        .filter(move |id| *id != skip && !crate::settings::is_ai_id(id))
}

async fn run_engine(
    engine: &str,
    text: &str,
    source: &str,
    target: &str,
    on_chunk: &mut (dyn FnMut(String) + Send),
) -> Result<String, String> {
    match engine {
        "bing" => translate::bing::translate(text, source, target).await,
        "youdao" => translate::youdao::translate(text, source, target).await,
        "yandex" => translate::yandex::translate(text, source, target).await,
        "iciba" => translate::iciba::translate(text, source, target).await,
        "mymemory" => translate::mymemory::translate(text, source, target).await,
        "google" => translate::google::translate(text, source, target).await,
        "bilibili" => translate::llm::translate_bilibili(text, source, target, on_chunk).await,
        _ => Err("unknown engine".into()),
    }
}

async fn wait_for_builtin(
    task: impl std::future::Future<Output = Result<String, String>>,
    streamed: &AtomicBool,
    limit: Duration,
) -> Result<String, String> {
    let mut task = std::pin::pin!(task);
    match tokio::time::timeout(limit, &mut task).await {
        Ok(result) => result,
        Err(_) if streamed.load(Ordering::Relaxed) => task.await,
        Err(_) => Err("timeout".into()),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum EngineResult {
    Finished,
    MayFallback,
    Skipped,
}

/// Eager, lazy and fallback paths share request ownership and service IDs.
/// In particular, each AI stream emits only to the profile that produced it.
pub(crate) async fn translate_engine(
    app: &AppHandle,
    cfg: &Settings,
    guard: &GenerationGuard,
    engine: &str,
    text: &str,
    kind: RequestKind,
) -> EngineResult {
    if guard.is_stale() {
        return EngineResult::Skipped;
    }
    let cooling = {
        let mut requests = REQUESTS.lock().unwrap();
        if !requests.claim(guard.request_id, guard.translation_revision, engine, kind) {
            return EngineResult::Skipped;
        }
        requests.cooling_down(engine, kind, Instant::now())
    };
    let emit = |phase, text| guard.emit(app, phase, text, engine);
    if !emit("start", String::new()) {
        return EngineResult::Skipped;
    }

    let key = cache::key(guard, engine, text);
    if let Some(text) = cache::get(key, kind) {
        return if emit("done", text) {
            EngineResult::Finished
        } else {
            EngineResult::Skipped
        };
    }
    let streamed = AtomicBool::new(false);
    let mut on_chunk = |chunk| {
        streamed.store(true, Ordering::Relaxed);
        emit("chunk", chunk);
    };
    let source = &guard.source_language;
    let target = &guard.target_language;
    let result = if cooling {
        Err(COOLING_DOWN.into())
    } else if let Some(profile) = cfg.ai_model(engine) {
        translate::api::translate(&profile.config, text, source, target, &mut on_chunk).await
    } else {
        // Bound the wait for a first result. Long selections may need multiple HTTP requests.
        let limit = if text.chars().nth(500).is_some() {
            12
        } else {
            5
        };
        wait_for_builtin(
            run_engine(engine, text, source, target, &mut on_chunk),
            &streamed,
            Duration::from_secs(limit),
        )
        .await
    }
    .and_then(|text| {
        if text.trim().is_empty() {
            Err("empty".into())
        } else {
            Ok(text)
        }
    });

    if guard.is_stale() {
        return EngineResult::Skipped;
    }
    // Publish retry eligibility before the webview receives the error.
    REQUESTS.lock().unwrap().finish(
        guard.request_id,
        guard.translation_revision,
        engine,
        result.as_ref().err().map(String::as_str),
        Instant::now(),
    );
    match result {
        Ok(text) => {
            cache::remember(guard, key, &text);
            emit("done", text);
            EngineResult::Finished
        }
        Err(error) => {
            if crate::settings::is_ai_id(engine) {
                crate::logger::warn(&format!("[translate/ai] {engine} {error}"));
            } else if !cooling {
                crate::logger::warn(&format!("[translate] {engine} 失败（省略服务原始响应）"));
            }
            let stop = streamed.load(Ordering::Relaxed) || error == crate::settings::INVALID_PROXY;
            emit("error", error);
            if stop {
                EngineResult::Finished
            } else {
                EngineResult::MayFallback
            }
        }
    }
}

fn run_capture_and_show(
    app: AppHandle,
    pipeline: &Pipeline,
    gen: u64,
    selection: Option<crate::selection_monitor::Selection>,
) -> Result<(), String> {
    let _capture = pipeline.capture_lock.lock().unwrap();
    let current = || {
        pipeline.revision() == gen
            && selection.is_none_or(|s| crate::selection_monitor::foreground() == s.target)
    };
    if !current() {
        return Ok(());
    }
    let cfg = Arc::new(crate::settings::current());
    if (cfg.trigger_mode == crate::settings::TriggerMode::Automatic) != selection.is_some() {
        return Ok(());
    }
    let present = |window: &tauri::WebviewWindow| {
        let revision = pipeline.generation.clone();
        let popup = window.clone();
        window
            .run_on_main_thread(move || {
                if revision.load(Ordering::Acquire) != gen {
                    return;
                }
                match selection {
                    Some(point) if crate::selection_monitor::foreground() == point.target => {
                        window_ctl::show_passive(&popup)
                    }
                    None => window_ctl::show_focused(&popup),
                    _ => {}
                }
            })
            .map_err(|e| e.to_string())
    };
    // 1. 锚点（在取词前快照；DPI 感知在启动时已声明）
    let mut anchor = crate::platform_capture::capture_anchor();
    if cfg.excludes_selection(anchor.target_exe.as_deref()) {
        return Ok(());
    }
    if let Some(point) = selection {
        anchor.cursor = Some(Point {
            x: point.x,
            y: point.y,
        });
    }
    #[cfg(target_os = "windows")]
    let target_window = crate::desktop_actions::foreground();
    crate::logger::log_str(&format!(
        "[gen {gen}] 锚点: exe={:?} cursor={:?}",
        anchor.target_exe, anchor.cursor
    ));

    // 2. 取词（平台实现；stub 平台返回 Err）
    let started = std::time::Instant::now();
    let timeout = Duration::from_millis(800);
    #[cfg(target_os = "windows")]
    let outcome = if let Some(point) = selection {
        let same_window = || crate::selection_monitor::foreground() == point.target;
        if !same_window() {
            return Ok(());
        }
        pipeline.capture.capture_mouse_selection(
            &anchor,
            timeout,
            point.press.unwrap_or(Point {
                x: point.x,
                y: point.y,
            }),
            point.release_overlay,
            || current() && same_window() && target_window == crate::desktop_actions::foreground(),
        )
    } else {
        pipeline.capture.capture_detailed(&anchor, timeout)
    };
    #[cfg(not(target_os = "windows"))]
    let outcome = pipeline.capture.capture_detailed(&anchor, timeout);
    crate::logger::log_str(&format!(
        "[gen {gen}] 取词完成 {:?}ms: {}",
        started.elapsed().as_millis(),
        match &outcome {
            CaptureOutcome::Primary(_) if cfg!(target_os = "macos") => "primary(ax)".to_string(),
            CaptureOutcome::Primary(_) => "primary(uia)".to_string(),
            CaptureOutcome::Fallback(_) => "fallback(clipboard)".to_string(),
            CaptureOutcome::Failed(e) => format!("failed: {e}"),
        }
    ));

    // 3. 过期检查：用户在取词期间又按了热键 → 这次结果作废
    if !current() {
        crate::logger::log_str(&format!("[gen {gen}] 已过期，丢弃"));
        return Ok(());
    }

    let Some(window) = app.get_webview_window("popup") else {
        return Err("popup window not found".into());
    };

    #[cfg(target_os = "macos")]
    if selection.is_some() {
        let denied = matches!(
            &outcome,
            CaptureOutcome::Failed(tyl_core::capture::CaptureError::PermissionDenied)
        );
        if !crate::macos::needs_permission_notice(denied)
            && matches!(&outcome, CaptureOutcome::Failed(_))
        {
            return Ok(());
        }
    }

    match outcome {
        CaptureOutcome::Primary(t) | CaptureOutcome::Fallback(t) => {
            #[cfg(target_os = "macos")]
            if selection.zip(t.selection_rect).is_some_and(|(end, rect)| {
                // Dragging a title bar can leave the previous AX selection intact.
                end.x < rect.left.saturating_sub(8)
                    || end.x > rect.right.saturating_add(8)
                    || end.y < rect.top.saturating_sub(8)
                    || end.y > rect.bottom.saturating_add(8)
            }) {
                return Ok(());
            }
            let text = tyl_core::text::normalize_selection(&t.text);
            if text.is_empty() {
                return Ok(());
            }
            let direction = translate::resolve_direction(&text, &cfg.language_routing);
            let use_dictionary = dictionary_query(&text, &direction.target, &cfg).is_some();
            #[cfg(target_os = "windows")]
            let can_replace = {
                let allowed = crate::desktop_actions::can_offer_replacement(
                    t.editable,
                    anchor.target_exe.as_deref(),
                );
                crate::logger::log_str(&format!(
                    "[replace] capture editable={:?} allowed={allowed} identity={}",
                    t.editable,
                    t.selection_id.is_some()
                ));
                crate::desktop_actions::remember(
                    gen,
                    target_window,
                    &t.text,
                    allowed,
                    t.selection_id,
                );
                allowed
            };
            #[cfg(not(target_os = "windows"))]
            let can_replace = false;
            crate::logger::log_str(&format!(
                "[gen {gen}] 文本({} 字符)，不记录正文",
                t.text.chars().count()
            ));
            let grow_upward = position_popup(&window, t.selection_rect, anchor.cursor, 260, gen)?;

            // 6. 先推事件再显示窗口：前端渲染新内容（IPC 往返 ~10ms）
            crate::webview_memory::prepare_capture(&window)?;
            // 必须先于窗口可见完成，否则亮窗瞬间 WebView 里还是上一次
            // 的旧 DOM——连续取词时肉眼可见"上次文本残留闪一下"。
            let initial_engine = pipeline.initial_engine(&cfg);
            let event = CapturedEvent {
                request_id: gen,
                text: text.clone(),
                source: match t.source {
                    tyl_core::CaptureSource::Uia => SourceInfo {
                        kind: "uia",
                        restored: None,
                    },
                    tyl_core::CaptureSource::Clipboard { restored } => SourceInfo {
                        kind: "clipboard",
                        restored: Some(restored),
                    },
                    tyl_core::CaptureSource::Manual => SourceInfo {
                        kind: "manual",
                        restored: None,
                    },
                },
                elapsed_ms: t.elapsed.as_millis() as u64,
                target_exe: anchor.target_exe,
                engines: cfg.engines.clone(),
                engine_names: cfg.engine_names(),
                result_display: cfg.result_display.clone(),
                initial_engine: initial_engine.clone(),
                remember_last_engine: cfg.remembers_engine_tab(),
                stacked_request: cfg.stacked_request,
                source_language: direction.source.clone(),
                detected_source_language: direction.detected_source.clone(),
                target_language: direction.target.clone(),
                translation_revision: 0,
                grow_upward,
                theme: cfg.theme.clone(),
                color_scheme: cfg.color_scheme.clone(),
                language: cfg.language.clone(),
                show_source: cfg.show_source,
                is_word: use_dictionary || translate::dictionary::is_single_word(&text),
                dictionary: use_dictionary,
                can_replace,
                replace_requires_verification: can_replace && t.editable.is_none(),
                #[cfg(feature = "memory-bench")]
                benchmark: false,
            };
            if !current() {
                return Ok(());
            }
            *pipeline.capture_settings.lock().unwrap() = Some((gen, Arc::clone(&cfg)));
            let _ = app.emit("tyl://captured", event);

            // 6.5 翻译与窗口显示并行：网络往返（100ms+）不等渲染，
            // 弹窗亮起时译文已在路上（多引擎各自完成即推送）。
            spawn_translation(
                app.clone(),
                pipeline,
                gen,
                text,
                direction,
                cfg,
                initial_engine,
            );

            // 给前端一帧的渲染时间（事件监听 + SolidJS 细粒度更新）。
            std::thread::sleep(Duration::from_millis(30));
            present(&window)?;
            #[cfg(target_os = "macos")]
            crate::logger::info(&format!("[gen {gen}] [macOS] 已取词并打开翻译弹窗"));
            crate::logger::log_str(&format!("[gen {gen}] 事件已推送，窗口已显示"));
            Ok(())
        }
        #[cfg(not(target_os = "macos"))]
        CaptureOutcome::Failed(_) if selection.is_some() => Ok(()),
        CaptureOutcome::Failed(e) => {
            crate::logger::warn(&format!("[gen {gen}] 取词失败: {e}"));
            #[cfg(target_os = "macos")]
            if matches!(e, tyl_core::capture::CaptureError::PermissionDenied) {
                #[derive(Serialize, Clone)]
                struct PermissionNotice<'a> {
                    language: &'a str,
                    theme: &'a str,
                    color_scheme: &'a str,
                }
                position_popup(&window, None, anchor.cursor, 236, gen)?;
                crate::webview_memory::prepare_capture(&window)?;
                window
                    .emit(
                        "tyl://capture-permission-required",
                        PermissionNotice {
                            language: &cfg.language,
                            theme: &cfg.theme,
                            color_scheme: &cfg.color_scheme,
                        },
                    )
                    .map_err(|error| error.to_string())?;
                std::thread::sleep(Duration::from_millis(30));
                present(&window)?;
                crate::logger::info(&format!("[gen {gen}] [macOS] 已显示取词授权提示"));
            }
            Ok(())
        }
    }
}

fn position_popup(
    window: &tauri::WebviewWindow,
    selection: Option<Rect>,
    cursor: Option<Point>,
    height: i32,
    gen: u64,
) -> Result<bool, String> {
    let monitors = crate::platform_capture::monitors(window.app_handle());
    if monitors.is_empty() {
        return Err("no monitors".into());
    }
    let anchor_point = selection
        .map(|rect| Point {
            x: rect.left,
            y: rect.bottom,
        })
        .or(cursor)
        .unwrap_or(Point { x: 200, y: 200 });
    let monitor = tyl_core::locator::pick_monitor(&monitors, anchor_point);
    // Windows converts CSS pixels to physical pixels. macOS keeps screen points.
    let scale = monitor.scale;
    let size = Size::new(
        (560.0 * scale).round() as i32,
        (height as f64 * scale).round() as i32,
    );
    let margin = (8.0 * scale).round() as i32;
    let preferred_y = selection
        .map(|rect| rect.bottom + margin)
        .or_else(|| cursor.map(|point| point.y + 2 * margin))
        .unwrap_or(monitor.work.top + margin);
    let pos = place_popup(selection, cursor, size, monitor, margin);
    let _ = window.set_position(window_ctl::placement_position(pos.x, pos.y));
    let _ = window.set_size(window_ctl::placement_size(
        size.width as u32,
        size.height as u32,
    ));
    crate::logger::log_str(&format!(
        "[gen {gen}] 定位: pos=({},{}) 显示器 scale={}",
        pos.x, pos.y, scale
    ));
    Ok(preferred_y + size.height > monitor.work.bottom - margin)
}

/// Benchmark input bypasses UIA only; real translation and popup rendering remain.
#[cfg(feature = "memory-bench")]
pub(crate) fn benchmark_present(
    app: &AppHandle,
    pipeline: &Pipeline,
    text: &str,
) -> Result<u64, String> {
    let window = app.get_webview_window("popup").ok_or("no popup")?;
    let gen = pipeline.generation.fetch_add(1, Ordering::SeqCst) + 1;
    let cfg = Arc::new(crate::settings::current());
    let direction = translate::resolve_direction(text, &cfg.language_routing);
    let use_dictionary = dictionary_query(text, &direction.target, &cfg).is_some();
    let _ = window.set_size(tauri::LogicalSize::new(560.0, 260.0));
    let _ = window.center();
    crate::logger::log_str(&format!("[memory-bench] present id={gen}"));
    crate::webview_memory::prepare_capture(&window)?;
    let initial_engine = pipeline.initial_engine(&cfg);
    *pipeline.capture_settings.lock().unwrap() = Some((gen, Arc::clone(&cfg)));
    app.emit(
        "tyl://captured",
        CapturedEvent {
            request_id: gen,
            text: text.into(),
            source: SourceInfo {
                kind: "manual",
                restored: None,
            },
            elapsed_ms: 0,
            target_exe: None,
            engines: cfg.engines.clone(),
            engine_names: cfg.engine_names(),
            result_display: cfg.result_display.clone(),
            initial_engine: initial_engine.clone(),
            remember_last_engine: cfg.remembers_engine_tab(),
            stacked_request: cfg.stacked_request,
            source_language: direction.source.clone(),
            detected_source_language: direction.detected_source.clone(),
            target_language: direction.target.clone(),
            translation_revision: 0,
            grow_upward: false,
            theme: cfg.theme.clone(),
            color_scheme: cfg.color_scheme.clone(),
            language: cfg.language.clone(),
            show_source: cfg.show_source,
            is_word: use_dictionary || translate::dictionary::is_single_word(text),
            dictionary: use_dictionary,
            can_replace: false,
            replace_requires_verification: false,
            benchmark: true,
        },
    )
    .map_err(|e| e.to_string())?;
    spawn_translation(
        app.clone(),
        pipeline,
        gen,
        text.into(),
        direction,
        cfg,
        initial_engine,
    );
    std::thread::sleep(Duration::from_millis(30));
    window_ctl::show_focused(&window);
    Ok(gen)
}

#[cfg(test)]
mod tests {
    #[test]
    fn eager_lazy_and_fallback_claim_an_engine_only_once_per_capture() {
        let mut requests = super::EngineRequests::default();
        assert!(requests.claim(10, 0, "bing", RequestKind::Automatic));
        assert!(!requests.claim(10, 0, "bing", RequestKind::Automatic));
        assert!(requests.claim(10, 0, "llm:model-a", RequestKind::Automatic));
        assert!(requests.claim(10, 0, "llm:model-b", RequestKind::Automatic));
        assert!(!requests.claim(10, 0, "llm:model-a", RequestKind::Automatic));
        assert!(requests.claim(10, 1, "bing", RequestKind::Automatic));
        assert!(!requests.claim(10, 0, "youdao", RequestKind::Automatic));
        assert!(requests.claim(11, 0, "llm:model-a", RequestKind::Automatic));
        assert_eq!(requests.engines.len(), 1);
    }
    use super::*;

    #[test]
    fn a_stalled_builtin_times_out_but_an_active_stream_can_finish() {
        crate::runtime::handle().block_on(async {
            let streamed = AtomicBool::new(false);
            let timeout = wait_for_builtin(std::future::pending(), &streamed, Duration::ZERO).await;
            assert_eq!(timeout, Err("timeout".into()));
            let stream = async {
                streamed.store(true, Ordering::Relaxed);
                tokio::time::sleep(Duration::from_millis(10)).await;
                Ok("complete".into())
            };
            assert_eq!(
                wait_for_builtin(stream, &streamed, Duration::ZERO).await,
                Ok("complete".into())
            );
        });
    }

    #[test]
    fn retry_only_reopens_the_failed_engine_in_the_current_revision() {
        use RequestKind::*;
        let mut requests = EngineRequests::default();
        let now = Instant::now();
        assert!(!requests.claim(10, 0, "bing", Retry));
        assert!(requests.claim(10, 0, "bing", Automatic));
        assert!(requests.claim(10, 0, "llm:a", Manual));
        assert!(!requests.claim(10, 0, "llm:a", Retry));
        requests.finish(10, 0, "llm:a", Some("failed"), now);
        assert!(!requests.claim(10, 0, "llm:a", Automatic));
        assert!(!requests.claim(10, 0, "llm:a", Manual));
        assert!(requests.claim(10, 0, "llm:a", Retry));
        assert!(!requests.claim(10, 0, "llm:a", Retry));
        requests.finish(10, 0, "llm:a", Some("failed"), now);
        assert!(!requests.cooling_down("llm:a", Automatic, now));
        assert!(!requests.claim(10, 0, "bing", Retry));
        assert!(requests.claim(10, 1, "llm:a", Automatic));
        requests.finish(10, 0, "llm:a", Some("stale"), now);
        assert!(!requests.claim(10, 1, "llm:a", Retry));
        assert!(!requests.claim(10, 0, "llm:a", Retry));
    }

    #[test]
    fn cooldown_skips_only_automatic_attempts_and_expires_without_being_extended() {
        use RequestKind::*;
        let mut requests = EngineRequests::default();
        let now = Instant::now();
        for id in 1..=2 {
            assert!(requests.claim(id, 0, "bing", Automatic));
            assert!(!requests.cooling_down("bing", Automatic, now));
            requests.finish(id, 0, "bing", Some("timeout"), now);
            requests.finish(
                id,
                0,
                "youdao",
                Some("unsupported language pair: test"),
                now,
            );
        }
        assert!(requests.cooling_down("bing", Automatic, now));
        assert!(!requests.cooling_down("youdao", Automatic, now));
        assert!(!requests.cooling_down("bing", Manual, now));
        assert!(!requests.cooling_down("bing", Retry, now));
        requests.finish(
            2,
            0,
            "bing",
            Some(COOLING_DOWN),
            now + Duration::from_secs(4),
        );
        assert!(!requests.cooling_down("bing", Automatic, now + COOLDOWN));
        requests.finish(2, 0, "bing", None, now);
        assert!(!requests.cooling_down("bing", Automatic, now));
    }

    #[test]
    fn expanded_word_selection_is_only_used_for_local_dictionary_lookup() {
        let mut cfg = Settings::default();
        assert_eq!(dictionary_query("garden", "zh-CN", &cfg), Some("garden"));
        for text in ["I", "don't", "well-known", "(garden.)"] {
            assert_eq!(dictionary_query(text, "zh-CN", &cfg), None, "{text}");
        }

        cfg.dictionary.provider = crate::settings::DICTIONARY_LOCAL.into();
        for (text, word) in [
            ("I", "I"),
            ("don’t", "don’t"),
            ("(garden.)", "garden"),
            ("well-known", "well-known"),
        ] {
            let direction = translate::resolve_direction(text, &cfg.language_routing);
            assert_eq!(dictionary_query(text, &direction.target, &cfg), Some(word));
        }
        for text in ["two words", "word@email.test", "word2", "a--b", "！"] {
            assert_eq!(dictionary_query(text, "zh-CN", &cfg), None, "{text}");
        }
        assert_eq!(dictionary_query("garden", "en", &cfg), None);
        cfg.dictionary.enabled = false;
        assert_eq!(dictionary_query("garden", "zh-CN", &cfg), None);
    }

    #[test]
    fn remembered_tab_only_changes_the_first_request_when_enabled_and_available() {
        let mut cfg = Settings::default();
        assert_eq!(pick_initial_engine(&cfg, Some("youdao")), Some("bing"));
        cfg.remember_last_engine = true;
        assert_eq!(pick_initial_engine(&cfg, Some("youdao")), Some("youdao"));
        assert_eq!(pick_initial_engine(&cfg, Some("missing")), Some("bing"));
        assert_eq!(cfg.engines, ["bing", "youdao"]);
        cfg.result_display = crate::settings::RESULT_DISPLAY_STACKED.into();
        cfg.stacked_request = StackedRequest::OnDemand;
        assert_eq!(pick_initial_engine(&cfg, Some("youdao")), Some("bing"));
    }

    #[test]
    fn fallback_engines_preserve_enabled_order_and_skip_llm() {
        let cfg = crate::settings::Settings {
            engines: ["llm:a", "iciba", "llm:b", "bing", "bilibili", "youdao"]
                .map(String::from)
                .to_vec(),
            ..Default::default()
        };

        assert_eq!(
            fallback_engine_ids(&cfg, "bing").collect::<Vec<_>>(),
            vec!["iciba", "bilibili", "youdao"]
        );
    }

    #[tokio::test]
    #[ignore = "Opt-in: sends fixed public fixtures to Bilibili"]
    async fn live_bilibili_stream() {
        let cfg = crate::settings::settings_from_json(r#"{"engines":["bilibili"]}"#);
        assert_eq!(cfg.engines, ["bilibili"]);
        for (text, source, target) in [
            ("Good morning.", "auto", "zh-CN"),
            ("海边有一座灯塔。", "zh-CN", "en"),
        ] {
            let mut streamed = String::new();
            let result = run_engine(&cfg.engines[0], text, source, target, &mut |chunk| {
                streamed.push_str(&chunk);
            })
            .await
            .unwrap();
            assert!(!result.trim().is_empty());
            assert_eq!(result, streamed);
        }
    }

    #[test]
    fn cached_results_are_isolated_by_input_service_direction_and_settings() {
        let mut guard = GenerationGuard {
            generation: Arc::new(AtomicU64::new(7)),
            request_id: 7,
            translation_revision: 0,
            source_language: "auto".into(),
            target_language: "zh-CN".into(),
        };
        let key = cache::key(&guard, "bing", "Garden");
        cache::remember(&guard, key, "花园");
        assert_eq!(
            cache::get(key, RequestKind::Automatic).as_deref(),
            Some("花园")
        );
        assert_ne!(key, cache::key(&guard, "dict:bing", "Garden"));
        assert_ne!(key, cache::key(&guard, "bing", "garden"));
        assert_ne!(
            cache::key(&guard, "llm:a", "Garden"),
            cache::key(&guard, "llm:b", "Garden")
        );
        guard.source_language = "en".into();
        assert_ne!(key, cache::key(&guard, "bing", "Garden"));
        guard.source_language = "auto".into();
        guard.target_language = "ja".into();
        assert_ne!(key, cache::key(&guard, "bing", "Garden"));
        guard.generation.store(8, Ordering::SeqCst);
        clear_cached_results();
        cache::remember(&guard, key, "stale");
        assert_eq!(cache::get(key, RequestKind::Manual), None);
    }

    #[test]
    fn generation_guard_marks_old_requests_stale() {
        let generation = Arc::new(AtomicU64::new(7));
        let guard = GenerationGuard {
            generation: Arc::clone(&generation),
            request_id: 7,
            translation_revision: 0,
            source_language: "auto".into(),
            target_language: "zh-CN".into(),
        };

        assert!(!guard.is_stale());
        generation.store(8, Ordering::SeqCst);
        assert!(guard.is_stale());
    }
}
