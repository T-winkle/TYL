//! 前端可调用的 Tauri commands。

use tauri::{AppHandle, Manager};

#[tauri::command]
pub fn hide_popup(app: AppHandle) {
    crate::logger::log_str("前端请求: hide_popup");
    app.state::<std::sync::Arc<crate::pipeline::Pipeline>>()
        .clear_capture_settings();
    if let Some(w) = app.get_webview_window("popup") {
        crate::window_ctl::hide(&w);
    }
}

#[tauri::command(rename_all = "snake_case")]
pub fn remember_engine_tab(window: tauri::WebviewWindow, request_id: u64, engine: String) {
    if window.label() == "popup" {
        window
            .state::<std::sync::Arc<crate::pipeline::Pipeline>>()
            .remember_engine_tab(request_id, engine);
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectPage {
    Repository,
    Releases,
    Deepl,
    Tokenhub,
    Baidu,
    Youdao,
}

/// Open only allowlisted project pages, in the system browser rather than the WebView.
#[tauri::command]
pub fn open_project_page(window: tauri::WebviewWindow, page: ProjectPage) -> Result<(), String> {
    if window.label() != "settings" {
        return Err("Only Settings can open project pages".into());
    }
    let url = match page {
        ProjectPage::Repository => "https://github.com/T-winkle/TYL",
        ProjectPage::Releases => "https://github.com/T-winkle/TYL/releases",
        ProjectPage::Deepl => "https://www.deepl.com/your-account/keys",
        ProjectPage::Tokenhub => "https://console.cloud.tencent.com/tokenhub/apikey",
        ProjectPage::Baidu => "https://api.fanyi.baidu.com/manage/developer",
        ProjectPage::Youdao => "https://ai.youdao.com/console/",
    };
    #[cfg(target_os = "windows")]
    {
        use windows::core::{w, PCWSTR};
        use windows::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};

        let url: Vec<_> = url.encode_utf16().chain(std::iter::once(0)).collect();
        let result = unsafe {
            ShellExecuteW(
                window.hwnd().ok(),
                w!("open"),
                PCWSTR(url.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        if result.0 as isize > 32 {
            Ok(())
        } else {
            Err("Could not open the default browser".into())
        }
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("/usr/bin/open")
            .arg(url)
            .status()
            .map_err(|error| error.to_string())?
            .success()
            .then_some(())
            .ok_or_else(|| "Could not open the default browser".into())
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = url;
        Err("Opening project pages is not supported on this platform".into())
    }
}

/// 懒加载单引擎翻译（弹窗切 tab 时调用）。结果走 tyl://translate 事件
/// 回推（service=engine），前端按 service 归位。
#[tauri::command(rename_all = "snake_case")]
#[allow(clippy::too_many_arguments)]
pub fn translate_one(
    app: AppHandle,
    text: String,
    engine: String,
    request_id: u64,
    translation_revision: u64,
    source_language: String,
    target_language: String,
    kind: crate::pipeline::RequestKind,
) {
    if !crate::translate::is_supported_language(&source_language)
        || target_language == "auto"
        || !crate::translate::is_supported_language(&target_language)
        || source_language == target_language
    {
        return;
    }
    let pipeline = app.state::<std::sync::Arc<crate::pipeline::Pipeline>>();
    let Some((cfg, guard)) = pipeline.engine_request(
        request_id,
        translation_revision,
        source_language,
        target_language,
        &engine,
    ) else {
        return;
    };
    let rt = crate::runtime::handle().clone();
    std::thread::spawn(move || {
        // An unavailable online dictionary starts the usual tab fallback chain.
        if kind == crate::pipeline::RequestKind::Automatic
            && cfg.result_display == crate::settings::RESULT_DISPLAY_TABS
        {
            crate::pipeline::translate_for_mode(&app, &rt, text, cfg, guard, Some(&engine));
            return;
        }
        rt.block_on(crate::pipeline::translate_engine(
            &app, &cfg, &guard, &engine, &text, kind,
        ));
    });
}

/// 弹窗高度自适应（前端量完整卡片自然高度后调用）。
/// height 是逻辑像素。窗口最多占工作区 86%（且不超过 940px），超出后内容区滚动；
/// 初始位于选区上方时保持底边，否则保持顶边，并始终夹在工作区内。
#[tauri::command(rename_all = "snake_case")]
pub fn fit_popup_height(app: AppHandle, height: f64, viewport_width: f64, grow_upward: bool) {
    let Some(w) = app.get_webview_window("popup") else {
        return;
    };
    if !height.is_finite() || height <= 0.0 {
        return;
    }
    let (Ok(position), Ok(size)) = (w.outer_position(), w.outer_size()) else {
        return;
    };
    #[cfg(target_os = "macos")]
    let placement_scale = w.scale_factor().unwrap_or(1.0);
    #[cfg(target_os = "macos")]
    let (position, size) = (
        position.to_logical::<i32>(placement_scale),
        size.to_logical::<u32>(placement_scale),
    );

    let monitors = crate::platform_capture::monitors(&app);
    if monitors.is_empty() {
        return;
    }
    let center = tyl_core::locator::Point {
        x: position.x + i32::try_from(size.width / 2).unwrap_or(i32::MAX),
        y: position.y + i32::try_from(size.height / 2).unwrap_or(i32::MAX),
    };
    let monitor = *tyl_core::locator::pick_monitor(&monitors, center);
    let scale = monitor.scale.max(0.1);
    // CSS pixels can differ from native logical pixels (WebView zoom / mixed DPI).
    // Map the measured DOM height using the actual physical-to-CSS viewport ratio.
    #[cfg(not(target_os = "macos"))]
    let content_width = w.inner_size().map(|s| s.width).unwrap_or(size.width);
    #[cfg(target_os = "macos")]
    let content_width = w
        .inner_size()
        .map(|s| s.to_logical::<u32>(placement_scale).width)
        .unwrap_or(size.width);
    let natural_height = css_to_logical_height(height, viewport_width, content_width, scale);
    let work_height = f64::from(monitor.work.bottom - monitor.work.top) / scale;
    let max_height = (work_height * 0.86).clamp(1.0, 940.0);
    let min_height = 180.0_f64.min(max_height);
    let fitted_height = natural_height.clamp(min_height, max_height);
    let physical_height = tyl_core::locator::to_physical(fitted_height, scale).max(1);
    let current_height = i32::try_from(size.height).unwrap_or(i32::MAX);
    let current_width = i32::try_from(size.width).unwrap_or(i32::MAX);
    let margin = tyl_core::locator::to_physical(8.0, scale).max(1);

    let min_x = monitor.work.left + margin;
    let max_x = (monitor.work.right - current_width - margin).max(min_x);
    let min_y = monitor.work.top + margin;
    let max_y = (monitor.work.bottom - physical_height - margin).max(min_y);
    let preferred_y = if grow_upward {
        position.y + current_height - physical_height
    } else {
        position.y
    };
    let next_position = crate::window_ctl::placement_position(
        position.x.clamp(min_x, max_x),
        preferred_y.clamp(min_y, max_y),
    );

    let _ = w.set_size(crate::window_ctl::placement_size(
        size.width,
        physical_height as u32,
    ));
    let _ = w.set_position(next_position);
    crate::logger::log_str(&format!(
        "[popup] 高度适配: css={height:.0} viewport={viewport_width:.0} physical_width={content_width} scale={scale} requested={natural_height:.0} applied={fitted_height:.0} grow_upward={grow_upward}"
    ));
}

fn css_to_logical_height(height: f64, viewport_width: f64, physical_width: u32, scale: f64) -> f64 {
    if viewport_width.is_finite() && viewport_width > 0.0 && physical_width > 0 {
        height * f64::from(physical_width) / viewport_width / scale
    } else {
        height
    }
}

#[cfg(test)]
mod layout_tests {
    use super::css_to_logical_height;

    #[test]
    fn accounts_for_webview_zoom_and_mixed_dpi() {
        assert_eq!(css_to_logical_height(400.0, 560.0, 840, 1.5), 400.0);
        assert_eq!(css_to_logical_height(400.0, 448.0, 840, 1.5), 500.0);
        assert_eq!(css_to_logical_height(400.0, 560.0, 1120, 2.0), 400.0);
        assert_eq!(css_to_logical_height(400.0, 0.0, 840, 1.5), 400.0);
    }
}

/// TTS 朗读（词典卡片喇叭按钮 / 译文朗读）。
#[tauri::command]
pub fn speak(text: String) {
    #[cfg(target_os = "windows")]
    crate::translate::tts::speak(&text);
    #[cfg(target_os = "macos")]
    tauri::async_runtime::spawn_blocking(move || {
        use std::io::Write;
        use std::process::{Command, Stdio};

        if let Ok(mut child) = Command::new("/usr/bin/say")
            .args(["-f", "-"])
            .stdin(Stdio::piped())
            .spawn()
        {
            if let Some(mut input) = child.stdin.take() {
                let _ = input.write_all(text.as_bytes());
            }
            let _ = child.wait();
        }
    });
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let _ = text;
}

/// Fetch the requested dialect through the configured HTTP client; the WebView plays it.
#[tauri::command]
pub async fn pronunciation_audio(word: String, accent: String) -> Result<Vec<u8>, String> {
    if !crate::translate::dictionary::is_single_word(&word) {
        return Err("请选择一个英文单词".into());
    }
    let voice_type = match accent.as_str() {
        "uk" => "1",
        "us" => "2",
        _ => return Err("未知发音类型".into()),
    };
    let response = crate::translate::client()?
        .get("https://dict.youdao.com/dictvoice")
        .query(&[("audio", word.as_str()), ("type", voice_type)])
        .timeout(std::time::Duration::from_secs(8))
        .send()
        .await
        .map_err(|_| "发音加载失败，请检查网络")?
        .error_for_status()
        .map_err(|_| "发音服务暂不可用")?;
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    if !content_type.starts_with("audio/") && !content_type.contains("octet-stream") {
        return Err("暂无此单词的发音".into());
    }
    let bytes = response.bytes().await.map_err(|_| "发音下载失败")?;
    if bytes.len() < 100 || bytes.len() > 2_000_000 {
        return Err("暂无此单词的发音".into());
    }
    Ok(bytes.to_vec())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn local_pronunciation_audio(
    app: AppHandle,
    request_id: u64,
    key: String,
) -> Result<crate::translate::local_dictionary::LocalAudio, String> {
    let dictionary = app
        .state::<std::sync::Arc<crate::pipeline::Pipeline>>()
        .local_dictionary_for(request_id)
        .ok_or("本次查词已结束，请重新选词")?;
    tauri::async_runtime::spawn_blocking(move || {
        crate::translate::local_dictionary::audio(&dictionary, &key)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
#[tauri::command]
pub async fn choose_excluded_app(
    window: tauri::WebviewWindow,
) -> Result<Option<crate::settings::ExcludedApp>, String> {
    if window.label() != "settings" {
        return Err("Only Settings can select applications".into());
    }
    let dialog = rfd::AsyncFileDialog::new().set_parent(&window);
    #[cfg(target_os = "macos")]
    let dialog = dialog
        .set_directory("/Applications")
        .add_filter("Applications", &["app"]);
    #[cfg(target_os = "windows")]
    let dialog = dialog.add_filter("Applications", &["exe"]);
    let Some(file) = dialog.pick_file().await else {
        return Ok(None);
    };
    let path = file.path();
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or("无法读取应用名称")?
        .to_owned();
    #[cfg(target_os = "macos")]
    let id = {
        use objc2_foundation::{NSBundle, NSString};
        NSBundle::bundleWithPath(&NSString::from_str(&path.to_string_lossy()))
            .and_then(|bundle| bundle.bundleIdentifier())
            .ok_or("无法读取应用的 Bundle ID")?
            .to_string()
    };
    #[cfg(target_os = "windows")]
    let id = {
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        {
            return Err("请选择应用的 .exe 文件".into());
        }
        name.clone()
    };
    Ok(Some(crate::settings::ExcludedApp {
        id: id.to_ascii_lowercase(),
        name,
    }))
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
#[tauri::command]
pub async fn choose_local_dictionary(
    window: tauri::WebviewWindow,
) -> Result<Option<crate::translate::local_dictionary::LocalDictionary>, String> {
    let Some(file) = rfd::AsyncFileDialog::new()
        .set_parent(&window)
        .add_filter("MDX", &["mdx"])
        .pick_file()
        .await
    else {
        return Ok(None);
    };
    let path = file.path().to_owned();
    tauri::async_runtime::spawn_blocking(move || {
        crate::translate::local_dictionary::inspect(path).map(Some)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
#[tauri::command]
pub async fn choose_dictionary_audio(
    window: tauri::WebviewWindow,
) -> Result<Option<Vec<std::path::PathBuf>>, String> {
    let Some(files) = rfd::AsyncFileDialog::new()
        .set_parent(&window)
        .add_filter("MDD", &["mdd"])
        .pick_files()
        .await
    else {
        return Ok(None);
    };
    let paths = files
        .into_iter()
        .map(|file| file.path().to_owned())
        .collect();
    tauri::async_runtime::spawn_blocking(move || {
        crate::translate::local_dictionary::inspect_audio_files(paths).map(Some)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(target_os = "windows")]
fn popup_owner(app: &AppHandle) -> usize {
    if let Some(window) = app.get_webview_window("popup") {
        return window.hwnd().map(|h| h.0 as usize).unwrap_or_default();
    }
    0
}

#[tauri::command]
pub async fn copy_translation(app: AppHandle, text: String) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let (tx, rx) = tokio::sync::oneshot::channel();
        app.run_on_main_thread(move || {
            let _ = tx.send(crate::macos::copy_translation(&text));
        })
        .map_err(|e| e.to_string())?;
        rx.await.map_err(|e| e.to_string())?
    }
    #[cfg(target_os = "windows")]
    {
        let owner = popup_owner(&app);
        tauri::async_runtime::spawn_blocking(move || crate::desktop_actions::copy(owner, &text))
            .await
            .map_err(|e| e.to_string())?
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (app, text);
        Err("当前平台暂不支持复制".into())
    }
}

#[cfg(target_os = "windows")]
#[tauri::command(rename_all = "snake_case")]
pub async fn replace_selection(
    app: AppHandle,
    text: String,
    request_id: u64,
) -> Result<(), String> {
    let owner = popup_owner(&app);
    let result = tauri::async_runtime::spawn_blocking(move || {
        crate::desktop_actions::replace(owner, request_id, &text)
    })
    .await
    .map_err(|e| e.to_string())?;
    if let Err(error) = &result {
        crate::logger::warn(&format!("[replace] request={request_id} {error}"));
        if crate::desktop_actions::is_current(request_id) {
            if let Some(window) = app.get_webview_window("popup") {
                crate::window_ctl::show_focused(&window);
            }
        }
    }
    result
}

// ── 设置 ─────────────────────────────────────────────────

/// Tests the entered engine settings without saving them or sending selected text.
#[tauri::command]
pub async fn test_llm(
    window: tauri::WebviewWindow,
    config: crate::settings::LlmSettings,
) -> Result<u64, String> {
    if window.label() != "settings" {
        return Err("Only Settings can test providers".into());
    }
    let started = std::time::Instant::now();
    let result =
        crate::translate::api::translate(&config, "Good morning.", "en", "zh-CN", &mut |_| {})
            .await;
    match result {
        Ok(_) => Ok(started.elapsed().as_millis() as u64),
        Err(error) => {
            crate::logger::warn(&format!("[translate/test] {error}"));
            Err(error)
        }
    }
}

#[tauri::command]
pub fn get_settings(window: tauri::WebviewWindow) -> Result<crate::settings::Settings, String> {
    if window.label() != "settings" {
        return Err("Only Settings can read provider settings".into());
    }
    Ok(crate::settings::current())
}

#[tauri::command]
pub async fn update_ai_model(
    app: AppHandle,
    window: tauri::WebviewWindow,
    edit: crate::settings::AiModelEdit,
) -> Result<crate::settings::AiModelUpdate, String> {
    if window.label() != "settings" {
        return Err("Provider settings are only available in the settings window".into());
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let id = edit.id().to_owned();
        let was_active = crate::settings::current()
            .engines
            .iter()
            .any(|engine| engine == &id);
        let result = crate::settings::update_ai_model(edit);
        if result
            .as_ref()
            .is_ok_and(|update| was_active || update.engines.contains(&id))
        {
            crate::triggers::invalidate_popup_engines(&handle);
        }
        let _ = tx.send(result);
    })
    .map_err(|e| e.to_string())?;
    rx.await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn save_settings(
    app: AppHandle,
    settings: crate::settings::Settings,
) -> Result<(), String> {
    if settings.dictionary.enabled
        && settings.dictionary.provider == crate::settings::DICTIONARY_LOCAL
        && settings.dictionary.local.is_none()
    {
        return Err("请先选择 MDX 词库".into());
    }
    if settings.proxy.mode == "manual" {
        settings.proxy.manual_proxy()?;
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let _ = tx.send(crate::triggers::save(&handle, settings));
    })
    .map_err(|e| e.to_string())?;
    rx.await.map_err(|e| e.to_string())??;
    // 代理变更 → 重建 HTTP client（下次请求生效新代理）
    crate::translate::reset_client();
    Ok(())
}

/// 开机自启状态。
#[tauri::command]
pub fn get_autostart(app: AppHandle) -> bool {
    use tauri_plugin_autostart::ManagerExt;
    app.autolaunch().is_enabled().unwrap_or(false)
}

/// 设置开机自启。
#[tauri::command]
pub fn set_autostart(app: AppHandle, enabled: bool) -> Result<(), String> {
    use tauri_plugin_autostart::ManagerExt;
    if enabled {
        app.autolaunch().enable().map_err(|e| e.to_string())?;
    } else {
        app.autolaunch().disable().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// 前端加载完成的通知。
#[tauri::command]
pub fn frontend_ready(app: AppHandle, state: tauri::State<'_, crate::ReadyFlag>) {
    state.0.store(true, std::sync::atomic::Ordering::SeqCst);
    #[cfg(target_os = "macos")]
    crate::logger::info("[macOS] 翻译弹窗已就绪");
    #[cfg(not(target_os = "macos"))]
    crate::logger::log_str("前端就绪 (frontend_ready)");
    if let Some(window) = app.get_webview_window("popup") {
        crate::webview_memory::hidden(&window);
    }
}

/// 前端 console 桥：webview 里的日志落到后端日志文件（生产无 devtools 时的眼睛）。
#[tauri::command]
pub fn frontend_log(message: String) {
    crate::logger::log_str(&format!("[前端] {message}"));
}
