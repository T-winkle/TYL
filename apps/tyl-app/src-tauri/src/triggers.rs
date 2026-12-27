//! Registration and mode changes run on the event loop that owns the native mouse monitor.
use crate::{
    pipeline::Pipeline,
    selection_monitor,
    settings::{self, Settings, TriggerMode},
};
use std::{cell::RefCell, sync::Arc};
use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};

enum Active {
    Hotkey(Shortcut),
    Automatic {
        _monitor: selection_monitor::Monitor,
    },
}
thread_local! {static ACTIVE: RefCell<Option<Active>> = const { RefCell::new(None) };}

pub fn configure(app: &AppHandle, cfg: &Settings) -> Result<(), String> {
    let pipeline = app.state::<Arc<Pipeline>>();
    ACTIVE.with_borrow_mut(|active| {
        let next = match cfg.trigger_mode {
            TriggerMode::Automatic => {
                if matches!(active, Some(Active::Automatic { .. })) {
                    return Ok(());
                }
                Active::Automatic {
                    _monitor: selection_monitor::install(app, Arc::clone(&pipeline))?,
                }
            }
            TriggerMode::Hotkey => {
                let key = cfg.hotkey.parse::<Shortcut>().map_err(|_| {
                    crate::i18n::text(&cfg.language, "快捷键格式无效", "Invalid keyboard shortcut")
                        .to_owned()
                })?;
                if matches!(active, Some(Active::Hotkey(old)) if *old == key) {
                    return Ok(());
                }
                app.global_shortcut()
                    .on_shortcut(key, crate::capture_shortcut_handler(Arc::clone(&pipeline)))
                    .map_err(|e| {
                        format!(
                            "{} ({e})",
                            crate::i18n::text(
                                &cfg.language,
                                "无法注册此快捷键，请换一个组合",
                                "Could not register this shortcut. Try another combination."
                            )
                        )
                    })?;
                Active::Hotkey(key)
            }
        };
        if let Some(Active::Hotkey(old)) = active {
            if let Err(e) = app.global_shortcut().unregister(*old) {
                if let Active::Hotkey(key) = next {
                    let _ = app.global_shortcut().unregister(key);
                }
                return Err(e.to_string());
            }
        }
        pipeline.invalidate();
        *active = Some(next);
        if let Some(w) = app.get_webview_window("popup") {
            if w.is_visible().unwrap_or(false) || crate::window_ctl::passive_visible() {
                crate::window_ctl::hide(&w);
            }
        }
        Ok(())
    })
}

pub fn save(app: &AppHandle, mut cfg: Settings) -> Result<(), String> {
    let old = settings::current();
    let engines_changed = cfg.engines != old.engines;
    let proxy_changed = cfg.proxy != old.proxy;
    let dictionary_changed = cfg.dictionary != old.dictionary;
    let exclusions_changed =
        cfg.trigger_mode == TriggerMode::Automatic && cfg.excluded_apps != old.excluded_apps;
    #[cfg(target_os = "macos")]
    let enabling_automatic =
        cfg.trigger_mode == TriggerMode::Automatic && old.trigger_mode != cfg.trigger_mode;
    // Global drafts do not own model profiles, even if a stale client sent a list.
    cfg.llm_models.clone_from(&old.llm_models);
    configure(app, &cfg)?;
    if let Err(e) = settings::save(cfg) {
        configure(app, &old).map_err(|restore| format!("{e} ({restore})"))?;
        return Err(e);
    }
    if proxy_changed {
        crate::pipeline::reset_cooldowns();
    }
    if dictionary_changed {
        crate::translate::local_dictionary::release_readers();
    }
    if engines_changed || dictionary_changed || exclusions_changed || proxy_changed {
        invalidate_popup_engines(app);
    }
    crate::refresh_tray_i18n(app);
    #[cfg(target_os = "macos")]
    if enabling_automatic && !tyl_platform::backend::accessibility_trusted() {
        if let Err(error) = crate::macos::open_accessibility_settings(
            app.clone(),
            false,
            settings::current().language,
        ) {
            crate::logger::warn(&error);
        }
    }
    Ok(())
}

pub(crate) fn invalidate_popup_engines(app: &AppHandle) {
    // Do not send a previously captured selection using outdated settings.
    let pipeline = app.state::<Arc<Pipeline>>();
    pipeline.invalidate();
    crate::pipeline::clear_cached_results();
    pipeline.clear_capture_settings();
    if let Some(window) = app.get_webview_window("popup") {
        if window.is_visible().unwrap_or(false) || crate::window_ctl::passive_visible() {
            crate::window_ctl::hide(&window);
        }
    }
}
