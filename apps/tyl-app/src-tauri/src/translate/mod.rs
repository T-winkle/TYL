//! 翻译服务层：多引擎（Bing 直连默认 / Google 官方 / MyMemory 直连
//! 备胎 / OpenAI 兼容 LLM 流式）。
//!
//! TLS：reqwest 走 rustls-no-provider（aws-lc-sys 交叉编译需 CMake/NASM
//! 太重），在此安装 ring provider + 平台根证书。惰性一次。

pub mod api;
pub mod bing;
pub mod bing_dict;
pub mod dictionary;
pub mod google;
pub mod iciba;
pub mod llm;
pub mod local_dictionary;
#[cfg(any(target_os = "macos", test))]
mod mac_proxy;
pub mod mymemory;
#[cfg(target_os = "windows")]
pub mod tts;
pub mod yandex;
pub mod youdao;

use std::sync::{LazyLock, OnceLock, RwLock};

use serde::Serialize;
use whatlang::{Detector, Lang};

static TLS_READY: OnceLock<()> = OnceLock::new();
static LANGUAGE_DETECTOR: LazyLock<Detector> = LazyLock::new(|| {
    Detector::with_allowlist(vec![
        Lang::Eng,
        Lang::Jpn,
        Lang::Kor,
        Lang::Fra,
        Lang::Deu,
        Lang::Spa,
        Lang::Rus,
        Lang::Por,
        Lang::Cmn,
    ])
});

/// 安装 rustls ring provider（进程一次）。在构造 reqwest Client 前调用。
fn ensure_tls() {
    TLS_READY.get_or_init(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

#[derive(PartialEq, Eq)]
struct ProxyKey {
    config: crate::settings::ProxySettings,
    windows_proxy: Option<String>,
    #[cfg(target_os = "macos")]
    mac_proxy: Option<mac_proxy::ProxyPlan>,
}

/// Keep the settings and client together so concurrent engines cannot reuse a
/// connection pool built for a different proxy configuration.
static CLIENT: RwLock<Option<(ProxyKey, reqwest::Client)>> = RwLock::new(None);

/// 代理设置变化后调用：丢弃旧 client，下次请求用新代理重建。
pub fn reset_client() {
    *CLIENT.write().unwrap() = None;
}

pub fn client() -> Result<reqwest::Client, String> {
    use rustls_platform_verifier::ConfigVerifierExt;
    ensure_tls();

    let config = crate::settings::current().proxy;
    let key = ProxyKey {
        windows_proxy: (config.mode == "system")
            .then(crate::settings::detect_system_proxy)
            .flatten(),
        #[cfg(target_os = "macos")]
        mac_proxy: mac_proxy::current(&config.mode),
        config,
    };
    if let Some((cached_key, client)) = CLIENT.read().unwrap().as_ref() {
        if *cached_key == key {
            return Ok(client.clone());
        }
    }
    let mut cache = CLIENT.write().unwrap();
    if let Some((cached_key, client)) = cache.as_ref() {
        if *cached_key == key {
            return Ok(client.clone());
        }
    }
    let builder = reqwest::Client::builder()
        // Traditional engine total timeout. LLM overrides it per request;
        // reqwest timeout covers the entire body, not only time to first token.
        .timeout(std::time::Duration::from_secs(15))
        .use_preconfigured_tls(
            rustls::ClientConfig::with_platform_verifier().expect("platform verifier"),
        );
    let client = configure_proxy(builder, &key)?
        .build()
        .map_err(|_| "无法初始化网络连接")?;
    *cache = Some((key, client.clone()));
    Ok(client)
}

fn configure_proxy(
    builder: reqwest::ClientBuilder,
    key: &ProxyKey,
) -> Result<reqwest::ClientBuilder, String> {
    // Manual mode must never silently send a selection over a direct connection.
    let builder = builder.no_proxy();
    if key.config.mode == "manual" {
        return Ok(builder.proxy(key.config.manual_proxy()?));
    }
    #[cfg(target_os = "macos")]
    if let Some(plan) = &key.mac_proxy {
        return Ok(plan.apply(builder));
    }
    if key.config.mode == "system" {
        if let Some(url) = &key.windows_proxy {
            if let Ok(proxy) = reqwest::Proxy::all(url) {
                return Ok(builder.proxy(proxy));
            }
            crate::logger::warn("[net] 系统代理配置无效，使用直连");
        }
    }
    Ok(builder)
}

#[cfg(test)]
mod proxy_tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        process::Command,
        time::Duration,
    };

    #[test]
    fn manual_proxy_never_falls_back_to_direct() {
        for url in [
            "",
            "http://[",
            "http:///foo",
            "socks5://localhost:9000",
            "https://a:99999",
            "http://a/path",
            "http://localhost:0",
            "http://localhost:8080",
            "HTTPS://[::1]:3128",
        ] {
            let key = ProxyKey {
                config: crate::settings::ProxySettings {
                    mode: "manual".into(),
                    url: url.into(),
                },
                windows_proxy: None,
                #[cfg(target_os = "macos")]
                mac_proxy: None,
            };
            assert_eq!(
                configure_proxy(reqwest::Client::builder(), &key).is_ok(),
                matches!(url, "http://localhost:8080" | "HTTPS://[::1]:3128"),
                "{url}"
            );
        }
    }

    #[test]
    fn proxy_modes_ignore_environment() {
        const CHILD: &str = "TYL_PROXY_TEST_CHILD";
        if std::env::var_os(CHILD).is_none() {
            // Set variables only in the child, so parallel tests are unaffected.
            let unused_proxy = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", unused_proxy.local_addr().unwrap());
            let output = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "translate::proxy_tests::proxy_modes_ignore_environment",
                ])
                .env(CHILD, "1")
                .env("HTTP_PROXY", &url)
                .env("HTTPS_PROXY", &url)
                .env("ALL_PROXY", &url)
                .env("http_proxy", &url)
                .env("https_proxy", &url)
                .env("all_proxy", &url)
                .env_remove("NO_PROXY")
                .env_remove("no_proxy")
                .env_remove("REQUEST_METHOD")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && stdout.contains("1 passed"),
                "{stdout}\n{}",
                String::from_utf8_lossy(&output.stderr),
            );
            return;
        }

        ensure_tls();
        let origin = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", origin.local_addr().unwrap());
        let url = format!("{endpoint}/test");
        let cases = [
            ("off", "", false),
            ("system", "", false),
            ("manual", endpoint.as_str(), true),
            ("system", "", true),
        ];
        let proxied_request = format!("GET {url} HTTP/1.1");
        let expected_requests = cases.map(|(_, _, use_proxy)| use_proxy);
        let server = std::thread::spawn(move || {
            for use_proxy in expected_requests {
                let (mut socket, _) = origin.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut lines = BufReader::new(&socket).lines();
                let expected = if use_proxy {
                    proxied_request.as_str()
                } else {
                    "GET /test HTTP/1.1"
                };
                assert_eq!(lines.next().unwrap().unwrap(), expected);
                for line in lines {
                    if line.unwrap().is_empty() {
                        break;
                    }
                }
                socket
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nOK",
                    )
                    .unwrap();
            }
        });
        crate::runtime::handle().block_on(async {
            for (mode, proxy_url, use_proxy) in cases {
                let key = ProxyKey {
                    config: crate::settings::ProxySettings {
                        mode: mode.into(),
                        url: proxy_url.into(),
                    },
                    windows_proxy: (mode == "system" && use_proxy).then(|| endpoint.clone()),
                    #[cfg(target_os = "macos")]
                    mac_proxy: None,
                };
                let client = configure_proxy(
                    reqwest::Client::builder().timeout(Duration::from_secs(3)),
                    &key,
                )
                .unwrap()
                .build()
                .unwrap();
                let response = client.get(&url).send().await.unwrap();
                assert_eq!(response.text().await.unwrap(), "OK");
            }
        });
        server.join().unwrap();
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TranslationDirection {
    /// Language sent to engines. `auto` keeps provider-side detection enabled.
    pub source: String,
    /// Best-effort local detection, used for routing and the popup label.
    pub detected_source: String,
    pub target: String,
}

pub fn resolve_direction(
    text: &str,
    routing: &crate::settings::LanguageRoutingSettings,
) -> TranslationDirection {
    let detected = detect_language(text).unwrap_or_else(|| "auto".into());
    match routing.mode.as_str() {
        crate::settings::LANGUAGE_MODE_FIXED_TARGET => TranslationDirection {
            source: "auto".into(),
            detected_source: detected,
            target: routing.target.clone(),
        },
        crate::settings::LANGUAGE_MODE_FIXED_PAIR => TranslationDirection {
            source: routing.source.clone(),
            detected_source: detected,
            target: routing.target.clone(),
        },
        _ => {
            let source_is_primary = same_language_family(&detected, &routing.primary);
            TranslationDirection {
                source: "auto".into(),
                detected_source: detected,
                target: if source_is_primary {
                    routing.secondary.clone()
                } else {
                    routing.primary.clone()
                },
            }
        }
    }
}

pub fn is_supported_language(language: &str) -> bool {
    language == "auto" || crate::settings::LANGUAGE_CODES.contains(&language)
}

fn same_language_family(left: &str, right: &str) -> bool {
    left == right || left.starts_with("zh-") && right.starts_with("zh-")
}

/// Fast local detection avoids a language-detection network round trip.
pub fn detect_language(text: &str) -> Option<String> {
    let mut has_han = false;
    let mut has_kana = false;
    let mut has_hangul = false;
    for ch in text.chars() {
        has_kana |= matches!(ch, '\u{3040}'..='\u{30ff}' | '\u{31f0}'..='\u{31ff}');
        has_hangul |= matches!(ch, '\u{1100}'..='\u{11ff}' | '\u{3130}'..='\u{318f}' | '\u{ac00}'..='\u{d7af}');
        has_han |= matches!(ch, '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}');
    }
    if has_kana {
        return Some("ja".into());
    }
    if has_hangul {
        return Some("ko".into());
    }
    if has_han {
        return Some("zh-CN".into());
    }

    let info = LANGUAGE_DETECTOR.detect(text)?;
    let language = match info.lang() {
        Lang::Eng => "en",
        Lang::Jpn => "ja",
        Lang::Kor => "ko",
        Lang::Fra => "fr",
        Lang::Deu => "de",
        Lang::Spa => "es",
        Lang::Rus => "ru",
        Lang::Por => "pt",
        Lang::Cmn => "zh-CN",
        _ => return None,
    };
    let letters = text.chars().filter(|ch| ch.is_alphabetic()).count();
    (info.is_reliable() || info.confidence() >= 0.55 || letters >= 16).then(|| language.to_string())
}

#[cfg(test)]
mod language_tests {
    use super::*;

    #[test]
    fn default_smart_routing_preserves_the_original_behavior() {
        let routing = crate::settings::LanguageRoutingSettings::default();
        let chinese = resolve_direction("这是中文。", &routing);
        assert_eq!(chinese.detected_source, "zh-CN");
        assert_eq!(chinese.target, "en");

        let english = resolve_direction("This is an English sentence.", &routing);
        assert_eq!(english.detected_source, "en");
        assert_eq!(english.target, "zh-CN");
    }

    #[test]
    fn smart_routing_handles_japanese_as_a_non_chinese_language() {
        let routing = crate::settings::LanguageRoutingSettings::default();
        let direction = resolve_direction("これは日本語です。", &routing);
        assert_eq!(direction.detected_source, "ja");
        assert_eq!(direction.target, "zh-CN");
    }

    #[test]
    fn detects_each_configurable_language_family_locally() {
        for (text, expected) in [
            (
                "This is a sufficiently clear sentence written in English.",
                "en",
            ),
            (
                "Ceci est une phrase suffisamment claire écrite en français.",
                "fr",
            ),
            (
                "Dies ist ein ausreichend klarer deutscher Beispielsatz.",
                "de",
            ),
            (
                "Esta es una frase suficientemente clara escrita en español.",
                "es",
            ),
            (
                "Это достаточно понятное предложение на русском языке.",
                "ru",
            ),
            (
                "Esta é uma frase suficientemente clara escrita em português.",
                "pt",
            ),
            ("한국어로 작성된 충분히 명확한 예문입니다.", "ko"),
        ] {
            assert_eq!(detect_language(text).as_deref(), Some(expected), "{text}");
        }
    }

    #[test]
    fn smart_routing_uses_the_configured_language_pair() {
        let routing = crate::settings::LanguageRoutingSettings {
            primary: "en".into(),
            secondary: "fr".into(),
            ..Default::default()
        };
        assert_eq!(
            resolve_direction("This is clearly an English sentence.", &routing).target,
            "fr"
        );
        assert_eq!(
            resolve_direction("Ceci est clairement une phrase française.", &routing).target,
            "en"
        );
        assert_eq!(
            resolve_direction("هذه جملة عربية واضحة.", &routing).target,
            "en"
        );
    }

    #[test]
    fn fixed_modes_keep_the_requested_direction() {
        let mut routing = crate::settings::LanguageRoutingSettings {
            mode: crate::settings::LANGUAGE_MODE_FIXED_TARGET.into(),
            target: "de".into(),
            ..Default::default()
        };
        let target = resolve_direction("Bonjour tout le monde", &routing);
        assert_eq!(target.source, "auto");
        assert_eq!(target.target, "de");

        routing.mode = crate::settings::LANGUAGE_MODE_FIXED_PAIR.into();
        routing.source = "fr".into();
        routing.target = "en".into();
        let pair = resolve_direction("Bonjour tout le monde", &routing);
        assert_eq!(pair.source, "fr");
        assert_eq!(pair.target, "en");
    }
}
