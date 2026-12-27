//! User-configured engines. Only OpenAI-compatible profiles accept a custom endpoint.
use super::llm::{self, LlmConfig};
use crate::settings::{LlmSettings, Provider};
use reqwest::{Client, RequestBuilder};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn validate(cfg: &LlmSettings) -> Result<(), String> {
    match cfg.provider {
        Provider::Openai => return llm::validate(&LlmConfig::from(cfg)),
        Provider::Unknown => return Err("不支持的翻译服务".into()),
        Provider::Tokenhub => {
            tokenhub_url(&cfg.region)?;
        }
        Provider::Baidu | Provider::Youdao if cfg.app_id.trim().is_empty() => {
            return Err("请输入应用 ID".into());
        }
        Provider::Baidu | Provider::Youdao | Provider::Deepl => {}
    }
    if cfg.api_key.trim().is_empty() && cfg.credential_id.is_empty() {
        return Err("请输入翻译密钥".into());
    }
    Ok(())
}

// API keys are region-specific. Never retry a paid request against another region.
fn tokenhub_url(region: &str) -> Result<&'static str, String> {
    match region {
        "ap-guangzhou" => Ok("https://tokenhub.tencentmaas.com/v1"),
        "ap-singapore" => Ok("https://tokenhub-intl.tencentmaas.com/v1"),
        _ => Err("请选择 TokenHub 服务区域".into()),
    }
}

pub async fn translate(
    cfg: &LlmSettings,
    text: &str,
    source: &str,
    target: &str,
    on_chunk: &mut (dyn FnMut(String) + Send),
) -> Result<String, String> {
    if cfg.provider == Provider::Openai {
        return llm::translate_stream(&LlmConfig::from(cfg), text, source, target, on_chunk).await;
    }
    validate(cfg)?;
    let key = if cfg.api_key.trim().is_empty() {
        crate::credentials::read(cfg.provider, &cfg.credential_id).await?
    } else {
        cfg.api_key.trim().to_owned()
    };
    if cfg.provider == Provider::Tokenhub {
        return llm::translate_stream(
            &LlmConfig {
                base_url: tokenhub_url(&cfg.region)?.into(),
                model: "hy-mt3-lite".into(),
                api_key: key,
            },
            text,
            source,
            target,
            on_chunk,
        )
        .await;
    }
    let request = request(&super::client()?, cfg, &key, text, source, target)?;
    let mut response = request
        .send()
        .await
        .map_err(|_| "API 网络请求失败，请检查网络及代理")?;
    if !response.status().is_success() {
        let status = response.status().as_u16();
        let reason = match status {
            401 | 403 => "请检查密钥或服务权限",
            429 => "请求过于频繁",
            456 => "翻译额度已用完",
            _ => "翻译请求失败",
        };
        return Err(format!("API HTTP {status} · {reason}"));
    }

    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "API 连接中断")? {
        if bytes.len() + chunk.len() > 2 * 1024 * 1024 {
            return Err("API 返回内容过长".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    let data = serde_json::from_slice(&bytes).map_err(|_| "API 返回了无效的 JSON")?;
    parse(cfg.provider, &data)
}

fn request(
    client: &Client,
    cfg: &LlmSettings,
    key: &str,
    text: &str,
    source: &str,
    target: &str,
) -> Result<RequestBuilder, String> {
    let app_id = cfg.app_id.trim();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    match cfg.provider {
        Provider::Deepl => {
            let url = if key.ends_with(":fx") {
                "https://api-free.deepl.com/v2/translate"
            } else {
                "https://api.deepl.com/v2/translate"
            };
            let to = match target {
                "zh-CN" => "ZH-HANS".into(),
                "zh-TW" => "ZH-HANT".into(),
                "en" => "EN-US".into(),
                "pt" => "PT-PT".into(),
                _ => target.to_ascii_uppercase(),
            };
            let mut body = json!({"text":[text], "target_lang":to});
            if source != "auto" {
                body["source_lang"] = json!(match source {
                    "zh-CN" | "zh-TW" => "ZH".into(),
                    _ => source.to_ascii_uppercase(),
                });
            }
            Ok(client
                .post(url)
                .header("Authorization", format!("DeepL-Auth-Key {key}"))
                .json(&body))
        }
        Provider::Baidu => {
            let salt = now.as_nanos().to_string();
            let sign = super::youdao::md5_hex(&format!("{app_id}{text}{salt}{key}"));
            Ok(client
                .post("https://fanyi-api.baidu.com/api/trans/vip/translate")
                .form(&[
                    ("q", text),
                    ("from", baidu_language(source)),
                    ("to", baidu_language(target)),
                    ("appid", app_id),
                    ("salt", &salt),
                    ("sign", &sign),
                ]))
        }
        Provider::Youdao => {
            let salt = uuid::Uuid::new_v4().to_string();
            let timestamp = now.as_secs().to_string();
            let input = youdao_input(text);
            let sign = sha256(&format!("{app_id}{input}{salt}{timestamp}{key}"));
            Ok(client.post("https://openapi.youdao.com/api").form(&[
                ("q", text),
                ("from", &super::youdao::map_target(source)),
                ("to", &super::youdao::map_target(target)),
                ("appKey", app_id),
                ("salt", &salt),
                ("curtime", &timestamp),
                ("signType", "v3"),
                ("sign", &sign),
            ]))
        }
        _ => Err("不支持的翻译服务".into()),
    }
}

fn baidu_language(code: &str) -> &str {
    match code {
        "zh-CN" => "zh",
        "zh-TW" => "cht",
        "ja" => "jp",
        "ko" => "kor",
        "fr" => "fra",
        "es" => "spa",
        _ => code,
    }
}

fn youdao_input(text: &str) -> String {
    let count = text.chars().count();
    if count <= 20 {
        return text.to_owned();
    }
    let first: String = text.chars().take(10).collect();
    let last: String = text.chars().skip(count - 10).collect();
    format!("{first}{count}{last}")
}

fn sha256(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

fn parse(provider: Provider, data: &Value) -> Result<String, String> {
    let invalid = "API 未返回有效译文";
    let text = match provider {
        Provider::Deepl => data["translations"][0]["text"]
            .as_str()
            .ok_or(invalid)?
            .to_owned(),
        Provider::Baidu => {
            if let Some(code) = data.get("error_code") {
                return Err(service_error(code));
            }
            data["trans_result"]
                .as_array()
                .ok_or(invalid)?
                .iter()
                .map(|row| row["dst"].as_str())
                .collect::<Option<Vec<_>>>()
                .ok_or(invalid)?
                .join("\n")
        }
        Provider::Youdao => {
            let code = &data["errorCode"];
            if code != "0" && code != 0 {
                return Err(service_error(code));
            }
            data["translation"]
                .as_array()
                .ok_or(invalid)?
                .iter()
                .map(Value::as_str)
                .collect::<Option<Vec<_>>>()
                .ok_or(invalid)?
                .join("\n")
        }
        _ => return Err(invalid.into()),
    };
    if text.trim().is_empty() {
        return Err(invalid.into());
    }
    Ok(text)
}

// Provider error messages may contain the key or the original text.
fn service_error(code: &Value) -> String {
    let code = code
        .as_str()
        .map(str::to_owned)
        .or_else(|| code.as_u64().map(|v| v.to_string()))
        .unwrap_or_default();
    let reason = match code.as_str() {
        "52003" | "54001" | "90107" | "108" | "110" | "202" => "请检查应用标识、密钥和服务权限",
        "206" => "请检查系统时间",
        "54003" | "54005" | "411" | "412" => "请求过于频繁，请稍后重试",
        "54004" | "401" => "余额或额度不足",
        "58001" | "102" => "不支持此语言方向",
        "103" => "原文过长",
        _ if !code.is_empty() && code.len() <= 8 && code.bytes().all(|b| b.is_ascii_digit()) => {
            "翻译请求失败，请检查配置和额度"
        }
        _ => return "API 翻译请求失败，请检查配置和额度".into(),
    };
    format!("API {code} · {reason}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn build(provider: Provider, key: &str, source: &str, target: &str) -> reqwest::Request {
        super::super::ensure_tls();
        let cfg = LlmSettings {
            provider,
            api_key: key.into(),
            app_id: "fixture-id".into(),
            base_url: "https://example.invalid/do-not-use".into(),
            ..Default::default()
        };
        validate(&cfg).unwrap();
        request(&Client::new(), &cfg, key, "你好 & +", source, target)
            .unwrap()
            .build()
            .unwrap()
    }

    fn body(req: &reqwest::Request) -> &str {
        std::str::from_utf8(req.body().unwrap().as_bytes().unwrap()).unwrap()
    }

    #[test]
    fn tokenhub_only_uses_the_selected_region() {
        assert_eq!(
            tokenhub_url("ap-guangzhou").unwrap(),
            "https://tokenhub.tencentmaas.com/v1"
        );
        assert_eq!(
            tokenhub_url("ap-singapore").unwrap(),
            "https://tokenhub-intl.tencentmaas.com/v1"
        );
        assert!(tokenhub_url("https://example.invalid").is_err());
    }

    #[test]
    fn deepl_selects_plan_and_language_variants() {
        let free = build(Provider::Deepl, "fixture:fx", "auto", "zh-TW");
        assert_eq!(
            free.url().as_str(),
            "https://api-free.deepl.com/v2/translate"
        );
        assert_eq!(free.headers()["authorization"], "DeepL-Auth-Key fixture:fx");
        assert_eq!(
            serde_json::from_str::<Value>(body(&free)).unwrap(),
            json!({"target_lang":"ZH-HANT", "text":["你好 & +"]})
        );
        let pro = build(Provider::Deepl, "fixture", "zh-CN", "en");
        assert_eq!(pro.url().as_str(), "https://api.deepl.com/v2/translate");
        assert_eq!(
            serde_json::from_str::<Value>(body(&pro)).unwrap(),
            json!({"target_lang":"EN-US","source_lang":"ZH","text":["你好 & +"]})
        );
    }

    #[test]
    fn signed_forms_use_unescaped_text_and_unicode_character_boundaries() {
        for (provider, from, to) in [
            (Provider::Baidu, "cht", "jp"),
            (Provider::Youdao, "zh-CHT", "ja"),
        ] {
            let req = build(provider, "fixture-key", "zh-TW", "ja");
            assert!(req.url().query().is_none());
            assert!(!body(&req).contains("fixture-key"));
            let mut url = req.url().clone();
            url.set_query(Some(body(&req)));
            let fields: HashMap<_, _> = url.query_pairs().collect();
            assert_eq!(fields["q"], "你好 & +");
            assert_eq!((fields["from"].as_ref(), fields["to"].as_ref()), (from, to));
            let salt = &fields["salt"];
            if provider == Provider::Baidu {
                assert_eq!(fields["appid"], "fixture-id");
                assert_eq!(
                    fields["sign"],
                    super::super::youdao::md5_hex(&format!("fixture-id你好 & +{salt}fixture-key"))
                );
            } else {
                assert_eq!(fields["appKey"], "fixture-id");
                assert_eq!(fields["signType"], "v3");
                assert_eq!(
                    fields["sign"],
                    sha256(&format!(
                        "fixture-id你好 & +{salt}{}fixture-key",
                        fields["curtime"]
                    ))
                );
            }
        }
        assert_eq!(youdao_input("0123456789abcdefghij"), "0123456789abcdefghij");
        assert_eq!(
            youdao_input("中文12345678省略abcdefghij"),
            "中文1234567822abcdefghij"
        );
    }

    #[test]
    fn translations_preserve_lines_and_do_not_expose_error_payloads() {
        for (provider, success, failure) in [
            (
                Provider::Deepl,
                json!({"translations":[{"text":"a\nb"}]}),
                json!({"message":"fixture-secret"}),
            ),
            (
                Provider::Baidu,
                json!({"trans_result":[{"dst":"a"},{"dst":"b"}]}),
                json!({"error_code":"54001","error_msg":"fixture-secret"}),
            ),
            (
                Provider::Youdao,
                json!({"errorCode":"0","translation":["a","b"]}),
                json!({"errorCode":202,"message":"fixture-secret"}),
            ),
        ] {
            assert_eq!(parse(provider, &success).unwrap(), "a\nb");
            assert!(parse(provider, &Value::Null).is_err());
            let error = parse(provider, &failure).unwrap_err();
            assert!(!error.contains("fixture-secret"));
        }
    }
}
