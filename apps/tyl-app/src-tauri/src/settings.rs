//! 应用设置：JSON 持久化（exe 同目录 settings.json），热生效。
//! 热键 / LLM / 代理 / 自启 / 外观与结果布局。

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::RwLock;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Serialize, Deserialize, Clone, Copy, Default, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TriggerMode {
    Automatic,
    #[default]
    #[serde(other)]
    Hotkey,
}

#[derive(Serialize, Deserialize, Clone, Copy, Default, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StackedRequest {
    OnDemand,
    #[default]
    #[serde(other)]
    Parallel,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ExcludedApp {
    pub id: String,
    pub name: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Settings {
    /// UI language: "system" | "zh-CN" | "en-US".
    pub language: String,
    /// 全局热键（解析失败回退默认）。
    pub hotkey: String,
    pub trigger_mode: TriggerMode,
    pub excluded_apps: Vec<ExcludedApp>,
    /// 启用的引擎（有序，第一个 = 主引擎/默认展示；弹窗 tab 顺序同此）。
    /// Built-in IDs or stable IDs from `llm_models`.
    pub engines: Vec<String>,
    /// 翻译结果布局："tabs"（横向标签）| "stacked"（纵向列表）。
    pub result_display: String,
    pub remember_last_engine: bool,
    pub stacked_request: StackedRequest,
    /// Source detection and target routing preferences.
    pub language_routing: LanguageRoutingSettings,
    /// "system" | "light" | "dark".
    pub theme: String,
    /// Brand palette: "jade" | "indigo" | "plum".
    pub color_scheme: String,
    /// Whether the popup shows the captured source text.
    pub show_source: bool,
    /// User-configured providers retain the original llm_models field and llm: IDs.
    pub llm_models: Vec<LlmModel>,
    /// 网络代理。
    pub proxy: ProxySettings,
    /// 词典卡片与词典数据源（与文本翻译引擎独立）。
    pub dictionary: DictionarySettings,
    /// WebView2 hardware acceleration. Applied at process startup; restart required.
    pub gpu_acceleration: bool,
    pub log_level: crate::logger::Level,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct LlmSettings {
    #[serde(skip_serializing_if = "Provider::is_openai")]
    pub provider: Provider,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub app_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub region: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub credential_id: String,
    pub base_url: String,
    pub api_key: String,
    pub model: String,
}

#[derive(Serialize, Deserialize, Clone, Copy, Default, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    #[default]
    Openai,
    Deepl,
    Tokenhub,
    Baidu,
    Youdao,
    #[serde(other)]
    Unknown,
}

impl Provider {
    fn is_openai(&self) -> bool {
        *self == Self::Openai
    }

    fn label(self, language: &str) -> &'static str {
        use crate::i18n::text;
        match self {
            Self::Deepl => "DeepL",
            Self::Tokenhub => text(language, "腾讯云翻译", "Tencent Cloud"),
            Self::Baidu => text(language, "百度翻译", "Baidu Translate"),
            Self::Youdao => text(language, "有道智云", "Youdao Cloud"),
            _ => "",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct LlmModel {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(flatten)]
    pub config: LlmSettings,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum AiModelEdit {
    Save { model: LlmModel },
    Remove { id: String },
}

#[derive(Serialize)]
pub struct AiModelUpdate {
    pub models: Vec<LlmModel>,
    pub engines: Vec<String>,
}

impl AiModelEdit {
    pub fn id(&self) -> &str {
        match self {
            Self::Save { model } => &model.id,
            Self::Remove { id } => id,
        }
    }

    fn apply(self, settings: &mut Settings) -> Result<(), String> {
        if !is_ai_id(self.id()) {
            return Err("引擎标识无效".into());
        }
        match self {
            Self::Save { mut model } => {
                model.name = model.name.trim().to_owned();
                model.config.base_url = model.config.base_url.trim().to_owned();
                model.config.api_key = model.config.api_key.trim().to_owned();
                model.config.model = model.config.model.trim().to_owned();
                if model.name.chars().count() > 60 {
                    return Err("显示名称不能超过 60 个字符".into());
                }
                let cfg = &mut model.config;
                cfg.app_id = cfg.app_id.trim().to_owned();
                cfg.region = cfg.region.trim().to_owned();
                // A saved credential can only be reused by its original profile and provider.
                cfg.credential_id.clear();
                if let Some(old) = settings.ai_model(&model.id) {
                    if old.config.provider != cfg.provider {
                        return Err("更换服务商请添加新引擎".into());
                    }
                    cfg.credential_id.clone_from(&old.config.credential_id);
                }
                crate::translate::api::validate(cfg)?;
                if let Some(existing) = settings
                    .llm_models
                    .iter_mut()
                    .find(|item| item.id == model.id)
                {
                    *existing = model;
                } else {
                    settings.engines.push(model.id.clone());
                    settings.llm_models.push(model);
                }
            }
            Self::Remove { id } => {
                if settings.engines.len() == 1 && settings.engines[0] == id {
                    return Err("至少需要保留一个翻译引擎".into());
                }
                settings.llm_models.retain(|model| model.id != id);
                settings.engines.retain(|engine| engine != &id);
            }
        }
        Ok(())
    }
}

impl LlmModel {
    fn label(&self, language: &str) -> &str {
        if !self.name.trim().is_empty() {
            self.name.trim()
        } else if self.config.provider == Provider::Openai {
            self.config.model.trim()
        } else {
            self.config.provider.label(language)
        }
    }
}

impl Settings {
    pub fn excludes_selection(&self, target: Option<&str>) -> bool {
        self.trigger_mode == TriggerMode::Automatic
            && target.is_some_and(|id| {
                self.excluded_apps
                    .iter()
                    .any(|app| app.id.eq_ignore_ascii_case(id))
            })
    }

    pub(crate) fn remembers_engine_tab(&self) -> bool {
        self.result_display == RESULT_DISPLAY_TABS && self.remember_last_engine
    }

    pub(crate) fn requests_all_engines(&self) -> bool {
        self.result_display == RESULT_DISPLAY_STACKED
            && self.stacked_request == StackedRequest::Parallel
    }

    pub fn ai_model(&self, engine: &str) -> Option<&LlmModel> {
        self.llm_models.iter().find(|model| model.id == engine)
    }

    /// Only presentation data crosses into the popup; no Base URLs or keys.
    pub fn engine_names(&self) -> BTreeMap<String, String> {
        self.engines
            .iter()
            .filter_map(|id| self.ai_model(id))
            .filter_map(|model| {
                let label = model.label(&self.language);
                (!label.is_empty()).then(|| (model.id.clone(), label.into()))
            })
            .collect()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct ProxySettings {
    /// "off" | "system" | "manual"
    pub mode: String,
    /// 手动模式：http://host:port 或 https://host:port
    pub url: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct LanguageRoutingSettings {
    /// "smart" | "fixed_target" | "fixed_pair".
    pub mode: String,
    /// Smart mode: text in this language is translated to `secondary`.
    pub primary: String,
    /// Smart mode counterpart; all other languages are translated to `primary`.
    pub secondary: String,
    /// Fixed-pair source language.
    pub source: String,
    /// Fixed-target and fixed-pair target language.
    pub target: String,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct DictionarySettings {
    pub enabled: bool,
    pub provider: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local: Option<crate::translate::local_dictionary::LocalDictionary>,
}

impl Default for DictionarySettings {
    fn default() -> Self {
        Self {
            enabled: true,
            provider: DICTIONARY_AUTO.into(),
            local: None,
        }
    }
}

// v1 stored `dictionary` as a bool. Accept both shapes so upgrades do not
// discard the rest of settings.json merely because this field evolved.
impl<'de> Deserialize<'de> for DictionarySettings {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Compatible {
            Boolean(bool),
            Object {
                #[serde(default = "default_true")]
                enabled: bool,
                #[serde(default = "default_dictionary_provider")]
                provider: String,
                local: Option<crate::translate::local_dictionary::LocalDictionary>,
            },
        }

        Ok(match Compatible::deserialize(deserializer)? {
            Compatible::Boolean(enabled) => Self {
                enabled,
                ..Self::default()
            },
            Compatible::Object {
                enabled,
                provider,
                local,
            } => Self {
                enabled,
                provider,
                local,
            },
        })
    }
}

fn default_true() -> bool {
    true
}

fn default_dictionary_provider() -> String {
    DICTIONARY_AUTO.into()
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: crate::i18n::SYSTEM.into(),
            hotkey: "alt+t".into(),
            trigger_mode: TriggerMode::Hotkey,
            excluded_apps: Vec::new(),
            engines: vec!["bing".into(), "youdao".into()],
            result_display: RESULT_DISPLAY_TABS.into(),
            remember_last_engine: false,
            stacked_request: StackedRequest::Parallel,
            language_routing: LanguageRoutingSettings::default(),
            theme: "system".into(),
            color_scheme: "indigo".into(),
            show_source: false,
            llm_models: Vec::new(),
            proxy: ProxySettings::default(),
            dictionary: DictionarySettings::default(),
            gpu_acceleration: false,
            log_level: crate::logger::Level::Info,
        }
    }
}

impl Default for LlmSettings {
    fn default() -> Self {
        Self {
            provider: Provider::Openai,
            app_id: String::new(),
            region: String::new(),
            credential_id: String::new(),
            base_url: "https://api.openai.com/v1".into(),
            api_key: String::new(),
            model: "gpt-4o-mini".into(),
        }
    }
}

impl Default for ProxySettings {
    fn default() -> Self {
        Self {
            mode: "system".into(),
            url: String::new(),
        }
    }
}

impl Default for LanguageRoutingSettings {
    fn default() -> Self {
        Self {
            mode: LANGUAGE_MODE_SMART.into(),
            primary: "zh-CN".into(),
            secondary: "en".into(),
            source: "en".into(),
            target: "zh-CN".into(),
        }
    }
}

static SETTINGS: RwLock<Option<Settings>> = RwLock::new(None);

/// Windows keeps settings beside the executable. macOS bundles are signed and read-only at runtime.
pub fn settings_path() -> PathBuf {
    #[cfg(target_os = "macos")]
    return std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|home| home.join("Library/Application Support/com.zzyjoy.tyl/settings.json"))
        .unwrap_or_else(|| std::env::temp_dir().join("tyl-settings.json"));

    #[cfg(not(target_os = "macos"))]
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("settings.json")))
        .unwrap_or_else(|| std::env::temp_dir().join("tyl-settings.json"))
}

/// 合法引擎 id。
pub const ENGINE_IDS: [&str; 7] = [
    "bing", "youdao", "yandex", "iciba", "google", "mymemory", "bilibili",
];
const LEGACY_LLM: &str = "llm";
const MIGRATED_LLM: &str = "llm:legacy";

pub fn is_ai_id(id: &str) -> bool {
    id.strip_prefix("llm:").is_some_and(|suffix| {
        !suffix.is_empty()
            && suffix.len() <= 64
            && suffix
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}
pub const RESULT_DISPLAY_TABS: &str = "tabs";
pub const RESULT_DISPLAY_STACKED: &str = "stacked";
pub const LANGUAGE_MODE_SMART: &str = "smart";
pub const LANGUAGE_MODE_FIXED_TARGET: &str = "fixed_target";
pub const LANGUAGE_MODE_FIXED_PAIR: &str = "fixed_pair";
pub const LANGUAGE_CODES: [&str; 10] = [
    "zh-CN", "zh-TW", "en", "ja", "ko", "fr", "de", "es", "ru", "pt",
];
pub const COLOR_SCHEMES: [&str; 3] = ["jade", "indigo", "plum"];
pub const DICTIONARY_AUTO: &str = "auto";
pub const DICTIONARY_LOCAL: &str = "local";
pub const DICTIONARY_PROVIDERS: [&str; 5] =
    [DICTIONARY_AUTO, "youdao", "iciba", "bing", DICTIONARY_LOCAL];
pub const LANGUAGES: [&str; 3] = [crate::i18n::SYSTEM, crate::i18n::ZH_CN, crate::i18n::EN_US];

/// 加载并规范化配置。启动时调用。
pub fn load() -> Settings {
    let s = std::fs::read_to_string(settings_path())
        .ok()
        .map(|json| settings_from_json(&json))
        .unwrap_or_default();
    *SETTINGS.write().unwrap() = Some(s.clone());
    s
}

pub(crate) fn settings_from_json(json: &str) -> Settings {
    let Ok(mut stored) = serde_json::from_str::<Value>(json) else {
        return Settings::default();
    };
    // Migrate the legacy primary engine and toggle map before deserializing Settings.
    if let Some(enabled) = stored
        .get("engines")
        .filter(|engines| engines.is_object() || engines.as_array().is_some_and(Vec::is_empty))
    {
        let primary = stored
            .get("engine")
            .and_then(Value::as_str)
            .filter(|id| ENGINE_IDS.contains(id) || *id == LEGACY_LLM);
        let engines: Vec<_> = primary
            .into_iter()
            .chain(ENGINE_IDS.into_iter().chain([LEGACY_LLM]).filter(|id| {
                Some(*id) != primary && enabled.get(*id).and_then(Value::as_bool) == Some(true)
            }))
            .collect();
        stored["engines"] = serde_json::json!(engines);
    }
    migrate_llm(&mut stored);
    let mut s = serde_json::from_value::<Settings>(stored).unwrap_or_default();
    normalize_engines(&mut s);
    if s.engines.is_empty() {
        s.engines = Settings::default().engines;
    }
    normalize_dictionary(&mut s);
    normalize_language_routing(&mut s);
    if !matches!(
        s.result_display.as_str(),
        RESULT_DISPLAY_TABS | RESULT_DISPLAY_STACKED
    ) {
        s.result_display = RESULT_DISPLAY_TABS.into();
    }
    normalize_appearance(&mut s);
    s
}

/// 当前生效配置（未 load 时给默认）。
pub fn current() -> Settings {
    SETTINGS.read().unwrap().clone().unwrap_or_default()
}

/// 保存并生效（写文件 + 更新内存 + 触发副作用回调）。
pub fn save(mut s: Settings) -> Result<(), String> {
    normalize_appearance(&mut s);
    normalize_dictionary(&mut s);
    normalize_language_routing(&mut s);
    normalize_engines(&mut s);
    if s.engines.is_empty() {
        return Err("至少需要启用一个翻译引擎".into());
    }
    if !matches!(
        s.result_display.as_str(),
        RESULT_DISPLAY_TABS | RESULT_DISPLAY_STACKED
    ) {
        s.result_display = RESULT_DISPLAY_TABS.into();
    }
    let log_level = s.log_level;
    persist(s)?;
    crate::logger::set_level(log_level);
    Ok(())
}

/// Called on the application event loop, like global saves. Read and patch the
/// current settings there so neither operation can overwrite the other's data.
pub fn update_ai_model(edit: AiModelEdit) -> Result<AiModelUpdate, String> {
    let mut settings = current();
    let id = edit.id().to_owned();
    let old = settings
        .ai_model(&id)
        .map(|m| m.config.credential_id.clone())
        .unwrap_or_default();
    edit.apply(&mut settings)?;
    let mut next = String::new();
    if let Some(model) = settings.llm_models.iter_mut().find(|m| m.id == id) {
        let cfg = &mut model.config;
        if cfg.provider != Provider::Openai && !cfg.api_key.is_empty() {
            cfg.credential_id = crate::credentials::store(cfg.provider, &cfg.api_key)?;
            cfg.api_key.clear();
        }
        next.clone_from(&cfg.credential_id);
    }
    let update = AiModelUpdate {
        models: settings.llm_models.clone(),
        engines: settings.engines.clone(),
    };
    // Write the new secret first. Retire the previous one only after settings commit.
    let result = persist(settings);
    if next != old {
        crate::credentials::remove(if result.is_ok() { &old } else { &next });
    }
    result.map(|_| update)
}

fn persist(s: Settings) -> Result<(), String> {
    let path = settings_path();
    let json = serde_json::to_string_pretty(&s).map_err(|error| error.to_string())?;
    #[cfg(target_os = "macos")]
    let written = write_settings_atomically(&path, &json);
    #[cfg(not(target_os = "macos"))]
    let written = std::fs::write(path, json);
    written.map_err(|error| format!("写入失败: {error}"))?;
    *SETTINGS.write().unwrap() = Some(s);
    Ok(())
}

fn migrate_llm(stored: &mut Value) {
    // Never resurrect the old profile once a new-format list has been saved,
    // even if that list is now empty because the user removed the model.
    if stored.get("llm_models").is_some() {
        return;
    }
    let legacy: LlmSettings = stored
        .get("llm")
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or_default();
    let defaults = LlmSettings::default();
    let mut was_enabled = false;
    if let Some(engines) = stored.get_mut("engines").and_then(Value::as_array_mut) {
        for id in engines
            .iter_mut()
            .filter(|id| id.as_str() == Some(LEGACY_LLM))
        {
            *id = Value::from(MIGRATED_LLM);
            was_enabled = true;
        }
    }
    if was_enabled
        || !legacy.api_key.trim().is_empty()
        || legacy.base_url != defaults.base_url
        || legacy.model != defaults.model
    {
        stored["llm_models"] = serde_json::json!([LlmModel {
            id: MIGRATED_LLM.into(),
            name: String::new(),
            config: legacy,
        }]);
    }
}

fn normalize_engines(settings: &mut Settings) {
    let mut profiles = HashSet::new();
    settings
        .llm_models
        .retain(|model| is_ai_id(&model.id) && profiles.insert(model.id.clone()));
    let mut seen = HashSet::new();
    settings.engines.retain(|id| {
        (ENGINE_IDS.contains(&id.as_str()) || profiles.contains(id)) && seen.insert(id.clone())
    });
}

#[cfg(target_os = "macos")]
fn write_settings_atomically(path: &std::path::Path, json: &str) -> std::io::Result<()> {
    use std::io::Write;

    let directory = path.parent().expect("settings path has a parent directory");
    std::fs::create_dir_all(directory)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(json.as_bytes())?;
    file.persist(path)?;
    Ok(())
}

fn normalize_appearance(s: &mut Settings) {
    if !LANGUAGES.contains(&s.language.as_str()) {
        s.language = crate::i18n::SYSTEM.into();
    }
    if !matches!(s.theme.as_str(), "system" | "light" | "dark") {
        s.theme = "system".into();
    }
    if !COLOR_SCHEMES.contains(&s.color_scheme.as_str()) {
        s.color_scheme = "indigo".into();
    }
}

fn normalize_dictionary(s: &mut Settings) {
    if !DICTIONARY_PROVIDERS.contains(&s.dictionary.provider.as_str()) {
        s.dictionary.provider = DICTIONARY_AUTO.into();
    }
}

fn normalize_language_routing(s: &mut Settings) {
    let routing = &mut s.language_routing;
    if !matches!(
        routing.mode.as_str(),
        LANGUAGE_MODE_SMART | LANGUAGE_MODE_FIXED_TARGET | LANGUAGE_MODE_FIXED_PAIR
    ) {
        routing.mode = LANGUAGE_MODE_SMART.into();
    }
    let defaults = LanguageRoutingSettings::default();
    if !LANGUAGE_CODES.contains(&routing.primary.as_str()) {
        routing.primary = defaults.primary;
    }
    if !LANGUAGE_CODES.contains(&routing.secondary.as_str()) {
        routing.secondary = defaults.secondary;
    }
    if !LANGUAGE_CODES.contains(&routing.source.as_str()) {
        routing.source = defaults.source;
    }
    if !LANGUAGE_CODES.contains(&routing.target.as_str()) {
        routing.target = defaults.target;
    }
    if routing.primary == routing.secondary {
        routing.secondary = if routing.primary == "en" {
            "zh-CN"
        } else {
            "en"
        }
        .into();
    }
    if routing.source == routing.target {
        routing.source = if routing.target == "en" {
            "zh-CN"
        } else {
            "en"
        }
        .into();
    }
}

pub const INVALID_PROXY: &str = "手动代理地址无效，请填写完整的 HTTP 或 HTTPS 地址";

impl ProxySettings {
    pub fn manual_proxy(&self) -> Result<reqwest::Proxy, String> {
        let raw = self.url.trim();
        let (scheme, address) = raw.split_once("://").ok_or(INVALID_PROXY)?;
        if !matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https")
            || address.starts_with('/')
            || raw.contains(['\\', '?', '#'])
            || raw.chars().any(char::is_whitespace)
        {
            return Err(INVALID_PROXY.into());
        }
        let url = reqwest::Url::parse(raw).map_err(|_| INVALID_PROXY)?;
        if !url.has_host() || url.port() == Some(0) || url.path() != "/" {
            return Err(INVALID_PROXY.into());
        }
        reqwest::Proxy::all(url).map_err(|_| INVALID_PROXY.into())
    }
}

/// 读取 Windows 手动代理供客户端缓存及路由共用；其他系统返回 None。
pub fn detect_system_proxy() -> Option<String> {
    system_proxy()
}

/// 读 Windows 系统代理（HKCU\...\Internet Settings）。
/// 返回 None = 系统未启用代理 → 直连。
#[cfg(target_os = "windows")]
fn system_proxy() -> Option<String> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::WIN32_ERROR;
    use windows::Win32::System::Registry::{
        RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
    };

    unsafe {
        let subkey: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();

        // 1) ProxyEnable (DWORD)
        let mut enabled: u32 = 0;
        let mut cb = 4u32;
        let enable_key: Vec<u16> = "ProxyEnable"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let ok = RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(enable_key.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut enabled as *mut u32 as *mut core::ffi::c_void),
            Some(&mut cb),
        );
        if ok != WIN32_ERROR(0) || enabled == 0 {
            return None; // 系统代理未开启
        }

        // 2) ProxyServer (SZ)：可能是 "host:port" 或 "http=...;https=..."
        let server_key: Vec<u16> = "ProxyServer"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut buf = [0u16; 512];
        let mut cb = (buf.len() * 2) as u32;
        let ok = RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(server_key.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut core::ffi::c_void),
            Some(&mut cb),
        );
        if ok != WIN32_ERROR(0) || cb == 0 {
            return None;
        }
        let len = (cb as usize / 2).saturating_sub(1); // 去尾部 NUL
        let raw = String::from_utf16_lossy(&buf[..len]);

        // 分协议形式：取 https 优先，否则 http，否则整体
        let picked = if raw.contains('=') {
            raw.split(';')
                .find_map(|p| p.strip_prefix("https="))
                .or_else(|| raw.split(';').find_map(|p| p.strip_prefix("http=")))
                .unwrap_or(&raw)
        } else {
            &raw
        }
        .to_string();

        if picked.is_empty() {
            return None;
        }
        // 无 scheme 前缀默认按 http 处理
        if picked.contains("://") {
            Some(picked)
        } else {
            Some(format!("http://{picked}"))
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn system_proxy() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn settings_can_be_created_and_replaced_without_leaving_temp_files() {
        let directory = tempfile::tempdir().unwrap();
        let support = directory.path().join("Application Support");
        let path = support.join("settings.json");
        write_settings_atomically(&path, r#"{"hotkey":"alt+t"}"#).unwrap();
        write_settings_atomically(&path, r#"{"hotkey":"alt+e"}"#).unwrap();
        assert_eq!(
            std::fs::read_to_string(path).unwrap(),
            r#"{"hotkey":"alt+e"}"#
        );
        assert_eq!(std::fs::read_dir(support).unwrap().count(), 1);
    }

    #[test]
    fn default_hotkey_is_alt_t() {
        assert_eq!(Settings::default().hotkey, "alt+t");
    }

    #[test]
    fn old_settings_default_to_tab_results() {
        let settings: Settings = serde_json::from_str(r#"{"hotkey":"alt+e"}"#).unwrap();
        assert_eq!(settings.result_display, RESULT_DISPLAY_TABS);
        assert!(!settings.remembers_engine_tab());
        assert_eq!(settings.stacked_request, StackedRequest::Parallel);
        assert_eq!(settings.language, crate::i18n::SYSTEM);
        assert_eq!(settings.color_scheme, "indigo");
        assert!(!settings.show_source);
        assert!(!settings.gpu_acceleration);
        assert_eq!(settings.log_level, crate::logger::Level::Info);
    }

    #[test]
    fn result_modes_keep_independent_preferences_and_legacy_parallel_behavior() {
        let legacy: Settings = serde_json::from_str(r#"{"result_display":"stacked"}"#).unwrap();
        assert!(legacy.requests_all_engines());
        let mut settings: Settings = serde_json::from_str(
            r#"{"result_display":"stacked","remember_last_engine":true,"stacked_request":"on_demand"}"#,
        )
        .unwrap();
        assert!(!settings.requests_all_engines());
        assert!(!settings.remembers_engine_tab());
        settings.result_display = RESULT_DISPLAY_TABS.into();
        let value = serde_json::to_value(&settings).unwrap();
        assert_eq!(value["stacked_request"], "on_demand");
        assert!(settings.remembers_engine_tab());
        assert!(!settings.requests_all_engines());
    }

    #[test]
    fn trigger_mode_round_trips_and_older_or_unknown_modes_keep_the_shortcut() {
        for (json, expected) in [
            (r#"{"hotkey":"ctrl+e"}"#, TriggerMode::Hotkey),
            (
                r#"{"hotkey":"ctrl+e","trigger_mode":"future"}"#,
                TriggerMode::Hotkey,
            ),
            (
                r#"{"hotkey":"ctrl+e","trigger_mode":"automatic"}"#,
                TriggerMode::Automatic,
            ),
        ] {
            let loaded = settings_from_json(json);
            let restored = settings_from_json(&serde_json::to_string(&loaded).unwrap());
            assert_eq!(restored.hotkey, "ctrl+e");
            assert_eq!(restored.trigger_mode, expected);
        }
        assert_eq!(Settings::default().trigger_mode, TriggerMode::Hotkey);
    }

    #[test]
    fn retired_transmart_is_removed_from_saved_engine_lists() {
        for (json, expected) in [
            (
                r#"{"engines":["transmart","google","bing"]}"#,
                ["google", "bing"],
            ),
            (r#"{"engines":["transmart"]}"#, ["bing", "youdao"]),
        ] {
            assert_eq!(settings_from_json(json).engines, expected);
        }
    }

    #[test]
    fn exclusions_are_exact_and_only_apply_to_automatic_selection() {
        assert!(settings_from_json("{}").excluded_apps.is_empty());
        let mut cfg = settings_from_json(
            r#"{"trigger_mode":"automatic","excluded_apps":[
            {"name":"Code","id":"code"}, {"name":"Notes","id":"com.apple.Notes"}
        ]}"#,
        );
        assert!(cfg.excludes_selection(Some("Code")));
        assert!(cfg.excludes_selection(Some("com.apple.notes")));
        assert!(!cfg.excludes_selection(Some("Code Helper")));
        assert!(!cfg.excludes_selection(None));
        cfg.trigger_mode = TriggerMode::Hotkey;
        assert!(!cfg.excludes_selection(Some("code")));
    }

    #[test]
    fn migrates_single_ai_profile_with_credentials_and_priority_intact() {
        for engines in [r#"["llm","bing"]"#, r#"{"llm":true,"bing":true}"#] {
            let config = format!(
                r#"{{"engine":"llm","engines":{engines},"llm":{{"base_url":"https://example.invalid/v1","api_key":"fixture","model":"custom-model"}}}}"#
            );
            let old = settings_from_json(&config);
            assert_eq!(old.engines, ["llm:legacy", "bing"]);
            let profile = &old.llm_models[0];
            assert_eq!(profile.config.api_key, "fixture");
            assert_eq!(profile.config.base_url, "https://example.invalid/v1");
            assert_eq!(old.engine_names()["llm:legacy"], "custom-model");
            let persisted = serde_json::to_string(&old).unwrap();
            assert_eq!(settings_from_json(&persisted).llm_models, old.llm_models);
        }
        let disabled = settings_from_json(r#"{"llm":{"api_key":"fixture"}}"#);
        assert_eq!(disabled.llm_models.len(), 1);
        assert_eq!(disabled.engines, ["bing", "youdao"]);
        assert!(settings_from_json(r#"{"llm":{"enabled":false}}"#)
            .llm_models
            .is_empty());
        assert!(
            settings_from_json(r#"{"llm_models":[],"llm":{"api_key":"fixture"}}"#)
                .llm_models
                .is_empty()
        );
    }

    #[test]
    fn profiles_have_distinct_stable_ids_and_only_labels_go_to_the_popup() {
        let settings = settings_from_json(
            r#"{
            "engines":["llm:a","bing","llm:b","llm:a","llm:deleted","llm"],
            "llm_models":[
                {"id":"llm:a","name":"  Model A  ","model":"same","api_key":"secret-a"},
                {"id":"llm:b","name":"Model B","model":"same","api_key":"secret-b"},
                {"id":"llm:a","name":"Duplicate ID"},
                {"id":"bing","name":"Invalid ID"},
                {"id":"llm:disabled","name":"Disabled"}
            ]
        }"#,
        );
        assert_eq!(settings.engines, ["llm:a", "bing", "llm:b"]);
        assert_eq!(settings.llm_models.len(), 3);
        assert_eq!(
            settings.ai_model("llm:b").unwrap().config.api_key,
            "secret-b"
        );
        assert_eq!(
            serde_json::to_string(&settings.engine_names()).unwrap(),
            r#"{"llm:a":"Model A","llm:b":"Model B"}"#
        );
    }

    #[test]
    fn official_engines_share_the_old_profile_list_without_inheriting_credentials() {
        let mut settings = settings_from_json(
            r#"{
            "language":"zh-CN", "engines":["llm:old","llm:baidu","bing"],
            "llm_models":[
                {"id":"llm:old","api_key":"existing","model":"old-model"},
                {"id":"llm:baidu","provider":"baidu","app_id":"example","credential_id":"stored"}
            ]
        }"#,
        );
        let legacy = settings.ai_model("llm:old").unwrap().clone();
        assert_eq!(legacy.config.provider, Provider::Openai);
        assert!(serde_json::to_value(&legacy)
            .unwrap()
            .get("provider")
            .is_none());
        let mut model = settings.ai_model("llm:baidu").unwrap().clone();
        assert_eq!(settings.engine_names()["llm:baidu"], "百度翻译");
        model.name = "Custom".into();
        model.config.credential_id = "foreign".into();
        AiModelEdit::Save {
            model: model.clone(),
        }
        .apply(&mut settings)
        .unwrap();
        assert_eq!(
            settings.ai_model("llm:baidu").unwrap().config.credential_id,
            "stored"
        );
        assert_eq!(settings.engine_names()["llm:baidu"], "Custom");
        assert_eq!(settings.engines, ["llm:old", "llm:baidu", "bing"]);
        model.config.provider = Provider::Youdao;
        assert!(AiModelEdit::Save {
            model: model.clone()
        }
        .apply(&mut settings)
        .is_err());
        model.id = "llm:new".into();
        assert!(AiModelEdit::Save {
            model: model.clone()
        }
        .apply(&mut settings)
        .is_err());
        model.config.api_key = "new-secret".into();
        model.config.app_id.clear();
        assert!(AiModelEdit::Save { model }.apply(&mut settings).is_err());
        let restored = settings_from_json(&serde_json::to_string(&settings).unwrap());
        assert_eq!(restored.ai_model("llm:old"), Some(&legacy));
        assert_eq!(restored.llm_models, settings.llm_models);
    }

    #[test]
    fn new_model_validates_and_appends_without_reordering_enabled_engines() {
        let mut settings = Settings {
            engines: vec!["youdao".into(), "bing".into()],
            result_display: RESULT_DISPLAY_STACKED.into(),
            ..Settings::default()
        };
        let mut model = LlmModel {
            id: "llm:new".into(),
            name: "  My model  ".into(),
            config: LlmSettings {
                model: "   ".into(),
                api_key: " fixture-key ".into(),
                base_url: "https://example.invalid/v1".into(),
                ..Default::default()
            },
        };
        assert!(AiModelEdit::Save {
            model: model.clone()
        }
        .apply(&mut settings)
        .is_err());
        assert!(settings.llm_models.is_empty());
        model.config.model = " fixture-model ".into();
        model.config.base_url = "https://user:password@example.invalid".into();
        assert!(AiModelEdit::Save {
            model: model.clone()
        }
        .apply(&mut settings)
        .is_err());
        model.config.base_url = " https://example.invalid/v1 ".into();
        AiModelEdit::Save { model }.apply(&mut settings).unwrap();
        assert_eq!(settings.engines, ["youdao", "bing", "llm:new"]);
        assert_eq!(settings.result_display, RESULT_DISPLAY_STACKED);
        let saved = settings.ai_model("llm:new").unwrap();
        assert_eq!(saved.label("zh-CN"), "My model");
        assert_eq!(saved.config.model, "fixture-model");
        assert_eq!(saved.config.api_key, "fixture-key");
    }

    #[test]
    fn editing_preserves_enabled_state_and_removal_keeps_an_engine() {
        let mut settings = settings_from_json(
            r#"{
            "engines":["llm:a","bing"],
            "llm_models":[{"id":"llm:a","model":"fixture","api_key":"fixture"}, {"id":"llm:b","api_key":"fixture"}]
        }"#,
        );
        let id = "llm:a".to_owned();
        let mut changed = settings.ai_model(&id).unwrap().clone();
        changed.name = "Renamed".into();
        AiModelEdit::Save { model: changed }
            .apply(&mut settings)
            .unwrap();
        assert_eq!(settings.engines, ["llm:a", "bing"]);
        assert_eq!(settings.engine_names()["llm:a"], "Renamed");
        let mut disabled = settings.ai_model("llm:b").unwrap().clone();
        disabled.name = "Still disabled".into();
        AiModelEdit::Save { model: disabled }
            .apply(&mut settings)
            .unwrap();
        assert_eq!(settings.engines, ["llm:a", "bing"]);
        settings.engines = vec![id.clone()];
        assert!(AiModelEdit::Remove { id: id.clone() }
            .apply(&mut settings)
            .is_err());
        assert!(settings.ai_model(&id).is_some());
        settings.engines.push("bing".into());
        AiModelEdit::Remove { id }.apply(&mut settings).unwrap();
        assert_eq!(settings.engines, ["bing"]);
        assert_eq!(settings.llm_models.len(), 1);
        assert!(settings.ai_model("llm:b").is_some());
    }

    #[test]
    fn legacy_engine_map_preserves_enabled_engines_and_other_settings() {
        let settings = settings_from_json(
            r#"{"hotkey":"alt+e","engine":"transmart","engines":{"transmart":true,"yandex":true}}"#,
        );
        assert_eq!(settings.engines, ["yandex"]);
        assert_eq!(settings.hotkey, "alt+e");
        assert_eq!(settings.trigger_mode, TriggerMode::Hotkey);
        assert_eq!(
            settings_from_json(r#"{"engine":"google","engines":[]}"#).engines,
            ["google"]
        );
    }

    #[test]
    fn unknown_language_is_normalized_to_system() {
        let mut settings = Settings {
            language: "fr-FR".into(),
            ..Settings::default()
        };
        normalize_appearance(&mut settings);
        assert_eq!(settings.language, crate::i18n::SYSTEM);
    }

    #[test]
    fn language_routing_defaults_and_normalizes_invalid_pairs() {
        let old: Settings = serde_json::from_str(r#"{"hotkey":"alt+t"}"#).unwrap();
        assert_eq!(old.language_routing, LanguageRoutingSettings::default());

        let mut settings = Settings::default();
        settings.language_routing.mode = "unknown".into();
        settings.language_routing.primary = "en".into();
        settings.language_routing.secondary = "en".into();
        settings.language_routing.source = "ja".into();
        settings.language_routing.target = "ja".into();
        normalize_language_routing(&mut settings);
        assert_eq!(settings.language_routing.mode, LANGUAGE_MODE_SMART);
        assert_eq!(settings.language_routing.secondary, "zh-CN");
        assert_ne!(
            settings.language_routing.source,
            settings.language_routing.target
        );
    }

    #[test]
    fn gpu_preference_round_trips_both_values() {
        for enabled in [false, true] {
            let settings = Settings {
                gpu_acceleration: enabled,
                ..Settings::default()
            };
            let restored: Settings =
                serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
            assert_eq!(restored.gpu_acceleration, enabled);
        }
    }

    #[test]
    fn retired_settings_motion_does_not_break_old_settings() {
        let settings: Settings =
            serde_json::from_str(r#"{"settings_motion":"off","theme":"dark"}"#).unwrap();
        assert_eq!(settings.theme, "dark");
        assert!(serde_json::to_value(settings)
            .unwrap()
            .get("settings_motion")
            .is_none());
    }

    #[test]
    fn retired_clipboard_policy_does_not_break_old_settings() {
        let settings: Settings = serde_json::from_str(
            r#"{"hotkey":"alt+t","clipboard_policy":"uia_only","dictionary":false}"#,
        )
        .unwrap();
        assert_eq!(settings.hotkey, "alt+t");
        assert!(!settings.dictionary.enabled);
        assert_eq!(settings.dictionary.provider, DICTIONARY_AUTO);
        assert!(serde_json::to_value(settings)
            .unwrap()
            .get("clipboard_policy")
            .is_none());
    }

    #[test]
    fn dictionary_object_round_trips_and_unknown_provider_is_normalized() {
        let settings: Settings =
            serde_json::from_str(r#"{"dictionary":{"enabled":true,"provider":"iciba"}}"#).unwrap();
        assert_eq!(settings.dictionary.provider, "iciba");
        let restored: Settings =
            serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        assert_eq!(restored.dictionary, settings.dictionary);

        let mut invalid = settings;
        invalid.dictionary.provider = "removed-provider".into();
        normalize_dictionary(&mut invalid);
        assert_eq!(invalid.dictionary.provider, DICTIONARY_AUTO);
    }
}
