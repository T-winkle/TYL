//! macOS manual proxy settings for TYL's Automatic mode. No PAC execution.

use reqwest::{ClientBuilder, Proxy, Url};
use std::net::Ipv6Addr;

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct ProxyPlan {
    http: Option<String>,
    https: Option<String>,
}

impl ProxyPlan {
    pub(super) fn apply(&self, mut builder: ClientBuilder) -> ClientBuilder {
        if let Some(proxy) = self.http.as_deref().and_then(|url| Proxy::http(url).ok()) {
            builder = builder.proxy(proxy);
        }
        if let Some(proxy) = self.https.as_deref().and_then(|url| Proxy::https(url).ok()) {
            builder = builder.proxy(proxy);
        }
        builder
    }
}

fn resolve(mode: &str, read_native: impl FnOnce() -> ProxyPlan) -> Option<ProxyPlan> {
    if mode != "system" {
        return None;
    }
    let plan = read_native();
    (plan.http.is_some() || plan.https.is_some()).then_some(plan)
}

fn manual_endpoint(enabled: bool, host: &str, port: i64) -> Option<String> {
    let host = host.trim();
    let port = u16::try_from(port).ok()?;
    if !enabled
        || port == 0
        || host.is_empty()
        || host.contains(['/', '\\', '@', '?', '#'])
        || host.chars().any(char::is_whitespace)
    {
        return None;
    }
    let unbracketed = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host);
    let address = if let Ok(ip) = unbracketed.parse::<Ipv6Addr>() {
        format!("http://[{ip}]:{port}")
    } else if host.contains([':', '[', ']']) {
        return None;
    } else {
        format!("http://{host}:{port}")
    };
    // The HTTPS field selects destinations, not TLS to the proxy itself:
    // the normal macOS secure web proxy is an HTTP CONNECT endpoint.
    Url::parse(&address).ok().map(|url| url.to_string())
}

#[cfg(target_os = "macos")]
pub(super) fn current(mode: &str) -> Option<ProxyPlan> {
    resolve(mode, native::cached_manual_proxies)
}

#[cfg(target_os = "macos")]
mod native {
    use super::{manual_endpoint, ProxyPlan};
    use core_foundation::{
        base::{CFType, TCFType},
        dictionary::{CFDictionary, CFDictionaryRef},
        number::CFNumber,
        string::{CFString, CFStringRef},
    };
    use std::{
        ffi::c_void,
        ptr,
        sync::Mutex,
        time::{Duration, Instant},
    };

    #[link(name = "SystemConfiguration", kind = "framework")]
    extern "C" {
        fn SCDynamicStoreCopyProxies(store: *const c_void) -> CFDictionaryRef;
        static kSCPropNetProxiesHTTPEnable: CFStringRef;
        static kSCPropNetProxiesHTTPProxy: CFStringRef;
        static kSCPropNetProxiesHTTPPort: CFStringRef;
        static kSCPropNetProxiesHTTPSEnable: CFStringRef;
        static kSCPropNetProxiesHTTPSProxy: CFStringRef;
        static kSCPropNetProxiesHTTPSPort: CFStringRef;
    }

    // Share one snapshot across concurrent translation engines, but pick
    // up network changes without restarting TYL or spawning a subprocess.
    static SNAPSHOT: Mutex<Option<(Instant, ProxyPlan)>> = Mutex::new(None);
    const MAX_AGE: Duration = Duration::from_secs(1);

    pub(super) fn cached_manual_proxies() -> ProxyPlan {
        let mut snapshot = SNAPSHOT.lock().unwrap();
        if let Some((updated, proxies)) = snapshot.as_ref() {
            if updated.elapsed() < MAX_AGE {
                return proxies.clone();
            }
        }
        let proxies = read_manual_proxies();
        *snapshot = Some((Instant::now(), proxies.clone()));
        proxies
    }

    fn read_manual_proxies() -> ProxyPlan {
        // A null session asks SystemConfiguration to use a temporary session.
        let raw = unsafe { SCDynamicStoreCopyProxies(ptr::null()) };
        if raw.is_null() {
            return ProxyPlan::default();
        }
        // The Copy API transfers ownership; the wrapper releases it on drop.
        let settings = unsafe { CFDictionary::<CFString, CFType>::wrap_under_create_rule(raw) };
        decode(&settings)
    }

    fn decode(settings: &CFDictionary<CFString, CFType>) -> ProxyPlan {
        let proxy = |enabled, host, port| {
            let enabled = settings.find(enabled)?.downcast::<CFNumber>()?.to_i64()?;
            let host = settings.find(host)?.downcast::<CFString>()?.to_string();
            let port = settings.find(port)?.downcast::<CFNumber>()?.to_i64()?;
            manual_endpoint(enabled == 1, &host, port)
        };
        // These constant keys are process-lifetime CFStrings from the framework.
        unsafe {
            ProxyPlan {
                http: proxy(
                    kSCPropNetProxiesHTTPEnable,
                    kSCPropNetProxiesHTTPProxy,
                    kSCPropNetProxiesHTTPPort,
                ),
                https: proxy(
                    kSCPropNetProxiesHTTPSEnable,
                    kSCPropNetProxiesHTTPSProxy,
                    kSCPropNetProxiesHTTPSPort,
                ),
            }
        }
    }

    #[cfg(test)]
    #[test]
    fn reads_only_enabled_manual_entries_from_a_system_dictionary() {
        let entries = [
            (
                CFString::new("HTTPEnable"),
                CFNumber::from(1_i32).as_CFType(),
            ),
            (
                CFString::new("HTTPProxy"),
                CFString::new("proxy.example").as_CFType(),
            ),
            (
                CFString::new("HTTPPort"),
                CFNumber::from(8080_i32).as_CFType(),
            ),
            (
                CFString::new("HTTPSEnable"),
                CFNumber::from(0_i32).as_CFType(),
            ),
            (
                CFString::new("HTTPSProxy"),
                CFString::new("disabled.example").as_CFType(),
            ),
            (
                CFString::new("HTTPSPort"),
                CFNumber::from(9999_i32).as_CFType(),
            ),
            (
                CFString::new("ProxyAutoConfigEnable"),
                CFNumber::from(1_i32).as_CFType(),
            ),
        ];
        let proxies = decode(&CFDictionary::from_CFType_pairs(&entries));
        assert_eq!(proxies.http.as_deref(), Some("http://proxy.example:8080/"));
        assert!(proxies.https.is_none());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_manual_addresses_require_a_valid_host_and_port() {
        assert_eq!(
            manual_endpoint(true, " proxy.example ", 8080).as_deref(),
            Some("http://proxy.example:8080/")
        );
        assert_eq!(
            manual_endpoint(true, "::1", 7890).as_deref(),
            Some("http://[::1]:7890/")
        );
        assert_eq!(
            manual_endpoint(true, "[::1]", 7890).as_deref(),
            Some("http://[::1]:7890/")
        );
        for (enabled, host, port) in [
            (false, "proxy.example", 8080),
            (true, "", 80),
            (true, "proxy.example", 0),
            (true, "proxy.example", 65536),
            (true, "https://example", 8080),
            (true, "proxy.example:80", 8080),
        ] {
            assert!(manual_endpoint(enabled, host, port).is_none());
        }
    }

    #[test]
    fn mac_system_proxy_is_only_used_in_automatic_mode() {
        for mode in ["manual", "off"] {
            assert!(resolve(mode, || panic!("must not read system proxies")).is_none());
        }
        assert!(resolve("system", ProxyPlan::default).is_none());
    }

    #[test]
    fn mac_system_proxy_leaves_unconfigured_protocol_direct() {
        let plan = resolve("system", || ProxyPlan {
            http: Some("http://native.example:8080".into()),
            https: None,
        })
        .unwrap();
        assert_eq!(plan.http.as_deref(), Some("http://native.example:8080"));
        assert!(plan.https.is_none());
    }

    fn request_line_through_proxy(https: bool) -> String {
        use std::{
            io::{BufRead, BufReader, Write},
            net::TcpListener,
            time::Duration,
        };

        super::super::ensure_tls();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let server = std::thread::spawn(move || {
            let start = std::time::Instant::now();
            let (mut socket, _) = loop {
                match listener.accept() {
                    Ok(connection) => break connection,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            && start.elapsed() < Duration::from_secs(3) =>
                    {
                        std::thread::sleep(Duration::from_millis(10))
                    }
                    Err(e) => panic!("proxy did not receive the request: {e}"),
                }
            };
            // A Windows socket accepted from a nonblocking listener can still
            // be nonblocking; the read timeout below needs blocking mode.
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut request_line = String::new();
            let mut reader = BufReader::new(&socket);
            reader.read_line(&mut request_line).unwrap();
            for line in reader.lines() {
                if line.unwrap().is_empty() {
                    break;
                }
            }
            // For HTTPS, observe CONNECT but deliberately don't forward it.
            let response: &[u8] = if https {
                b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            } else {
                b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nOK"
            };
            socket.write_all(response).unwrap();
            request_line
        });
        let plan = ProxyPlan {
            http: (!https).then(|| format!("http://{addr}")),
            https: https.then(|| format!("http://{addr}")),
        };
        let client = plan
            .apply(reqwest::Client::builder().timeout(Duration::from_secs(3)))
            .build()
            .unwrap();
        crate::runtime::handle().block_on(async {
            if https {
                let response = client
                    .get("https://127.0.0.1:1/mac-proxy-test")
                    .send()
                    .await;
                assert!(response.is_err(), "the fixture refuses the CONNECT tunnel");
            } else {
                let response = client
                    .get("http://127.0.0.1:1/mac-proxy-test")
                    .send()
                    .await
                    .unwrap();
                assert_eq!(response.text().await.unwrap(), "OK");
            }
        });
        server.join().unwrap()
    }

    #[test]
    fn mac_proxy_plan_routes_http_and_https_through_the_selected_proxy() {
        assert!(
            request_line_through_proxy(false).starts_with("GET http://127.0.0.1:1/mac-proxy-test ")
        );
        assert!(request_line_through_proxy(true).starts_with("CONNECT 127.0.0.1:1 "));
    }
}
