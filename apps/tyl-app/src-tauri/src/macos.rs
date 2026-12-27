mod permission_panel;

use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
use objc2_foundation::NSString;
use serde::Serialize;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::Emitter;

// Passive selections should not show the same warning on every drag.
static PERMISSION_NOTICE: AtomicBool = AtomicBool::new(false);

pub fn needs_permission_notice(denied: bool) -> bool {
    !PERMISSION_NOTICE.swap(denied, Ordering::Relaxed) && denied
}

pub fn copy_translation(text: &str) -> Result<(), String> {
    let pasteboard = NSPasteboard::generalPasteboard();
    pasteboard.clearContents();
    if pasteboard.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString }) {
        Ok(())
    } else {
        Err("复制失败，请重试".into())
    }
}

pub fn compact_menu_bar_item(tray: &tauri::tray::TrayIcon) -> tauri::Result<()> {
    tray.with_inner_tray_icon(|icon| {
        if let Some(item) = icon.ns_status_item() {
            // Match the template image's 18-point width on notched displays.
            item.setLength(18.0);
        }
    })
}

#[derive(Serialize)]
pub struct CaptureStatus {
    registered: Option<bool>,
    accessibility: bool,
}

#[tauri::command]
pub fn mac_capture_status(app: tauri::AppHandle) -> CaptureStatus {
    use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};
    let cfg = crate::settings::current();
    let registered = (cfg.trigger_mode == crate::settings::TriggerMode::Hotkey).then(|| {
        cfg.hotkey
            .parse::<Shortcut>()
            .is_ok_and(|key| app.global_shortcut().is_registered(key))
    });
    CaptureStatus {
        registered,
        accessibility: tyl_platform::backend::accessibility_trusted(),
    }
}

#[tauri::command]
pub fn open_accessibility_settings(
    app: tauri::AppHandle,
    reveal: bool,
    language: String,
) -> Result<(), String> {
    if !reveal {
        tyl_platform::backend::request_accessibility();
    }
    open_system_settings("com.apple.settings.PrivacySecurity.extension?Privacy_Accessibility")?;
    // Use this copy even when multiple builds have the same bundle identifier.
    let exe = std::env::current_exe().map_err(|_| "无法定位当前运行的 TYL")?;
    let item = accessibility_item(&exe);
    if reveal || !item.is_dir() {
        std::process::Command::new("/usr/bin/open")
            .arg("-R")
            .arg(item)
            .status()
            .map_err(|error| error.to_string())?
            .success()
            .then_some(())
            .ok_or("无法在访达中显示 TYL")?;
    } else {
        let bundle = item.to_owned();
        let handle = app.clone();
        app.run_on_main_thread(move || {
            permission_panel::show(&bundle, &language, move || {
                PERMISSION_NOTICE.store(false, Ordering::Relaxed);
                let _ = handle.emit_to("settings", "tyl://accessibility-granted", ());
            })
        })
        .map_err(|error| error.to_string())?;
    }
    PERMISSION_NOTICE.store(true, Ordering::Relaxed);
    Ok(())
}

fn accessibility_item(exe: &Path) -> &Path {
    // A development build can be an unbundled executable.
    exe.ancestors()
        .find(|path| {
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
        })
        .unwrap_or(exe)
}

#[test]
fn automatic_permission_notice_is_shown_once_per_denial() {
    assert!(needs_permission_notice(true));
    assert!(!needs_permission_notice(true));
    assert!(!needs_permission_notice(false));
    assert!(needs_permission_notice(true));
    assert!(!needs_permission_notice(false));
}

#[test]
fn reveals_the_running_bundle_or_unbundled_executable() {
    let app = Path::new("/Users/test/测试 目录/TYL Beta.app");
    assert_eq!(accessibility_item(&app.join("Contents/MacOS/tyl-app")), app);
    let dev = Path::new("/Users/test/target/debug/tyl-app");
    assert_eq!(accessibility_item(dev), dev);
}

#[tauri::command]
pub fn open_menu_bar_settings() -> Result<(), String> {
    open_system_settings("com.apple.ControlCenter-Settings.extension")
}

fn open_system_settings(pane: &str) -> Result<(), String> {
    let status = std::process::Command::new("/usr/bin/open")
        .arg(format!("x-apple.systempreferences:{pane}"))
        .status()
        .map_err(|error| error.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err("Could not open System Settings".into())
    }
}
