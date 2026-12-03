//! 插件出站 HTTP：域名/方法白名单、超时与逐跳重定向复核。
//!
//! 传输层抽象成 [`HttpTransport`]：生产实现走 ureq，测试注入假 HTTP，不触网。
//! 重定向由本模块手动跟随（传输层关闭自动跳转），每一跳都重新校验 host，防止
//! 白名单站点 302 到任意地址。

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use super::manifest::{HttpPermissions, DEFAULT_REQUEST_TIMEOUT_SECS, MAX_REQUEST_TIMEOUT_SECS};
use super::template::{self, Vars};

/// 重定向最多跟随 3 跳（协议 §5.2）。
pub const MAX_REDIRECTS: usize = 3;

/// 宿主执行的单次 HTTP 请求。
#[derive(Debug, Clone, PartialEq)]
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    pub headers: BTreeMap<String, String>,
    pub form: Option<BTreeMap<String, String>>,
    pub json: Option<Value>,
    pub timeout: Duration,
}

impl HttpRequest {
    #[allow(dead_code)] // 测试与后续 QuickJS HTTP 代理复用
    pub fn get(url: impl Into<String>) -> Self {
        Self {
            method: "GET".to_owned(),
            url: url.into(),
            headers: BTreeMap::new(),
            form: None,
            json: None,
            timeout: Duration::from_secs(DEFAULT_REQUEST_TIMEOUT_SECS),
        }
    }
}

/// 单次 HTTP 响应。
#[derive(Debug, Clone, PartialEq)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: String,
}

impl HttpResponse {
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// 大小写不敏感的响应头读取（传输层应已小写化，这里再兜底）。
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(name)
            .or_else(|| self.headers.get(&name.to_ascii_lowercase()))
            .map(String::as_str)
    }

    pub fn json(&self) -> Result<Value, HttpError> {
        serde_json::from_str(&self.body)
            .map_err(|error| HttpError::InvalidResponse(format!("响应不是合法 JSON：{error}")))
    }
}

/// HTTP 层错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpError {
    InvalidUrl(String),
    MethodNotAllowed(String),
    HostNotAllowed(String),
    RedirectLimit,
    Transport(String),
    InvalidResponse(String),
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidUrl(reason) => write!(formatter, "URL 无效：{reason}"),
            Self::MethodNotAllowed(method) => {
                write!(formatter, "HTTP 方法不在权限声明内：{method}")
            }
            Self::HostNotAllowed(host) => write!(formatter, "域名不在权限声明内：{host}"),
            Self::RedirectLimit => write!(formatter, "重定向超过 {MAX_REDIRECTS} 跳"),
            Self::Transport(reason) => write!(formatter, "HTTP 请求失败：{reason}"),
            Self::InvalidResponse(reason) => write!(formatter, "HTTP 响应无效：{reason}"),
        }
    }
}

impl std::error::Error for HttpError {}

/// 传输层：只发一跳，不自动跟随重定向。
pub trait HttpTransport: Send + Sync {
    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, HttpError>;
}

/// 解析后的绝对 URL 关键部分。
#[derive(Debug, Clone, PartialEq, Eq)]
struct UrlParts {
    scheme: String,
    authority: String,
    host: String,
    path: String,
}

fn parse_absolute(url: &str) -> Result<UrlParts, HttpError> {
    let url = url.trim();
    let Some(scheme_end) = url.find("://") else {
        return Err(HttpError::InvalidUrl(format!("缺少协议头：{url}")));
    };
    let scheme = url[..scheme_end].to_ascii_lowercase();
    if !matches!(scheme.as_str(), "http" | "https") {
        return Err(HttpError::InvalidUrl(format!("不支持的协议：{scheme}")));
    }
    let after = &url[scheme_end + 3..];
    let authority_end = after.find(['/', '?', '#']).unwrap_or(after.len());
    let authority = &after[..authority_end];
    if authority.is_empty() {
        return Err(HttpError::InvalidUrl(format!("缺少域名：{url}")));
    }
    // 去掉 userinfo；IPv6 主机保留方括号。
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = if let Some(rest) = host_port.strip_prefix('[') {
        match rest.find(']') {
            Some(close) => &rest[..close],
            None => return Err(HttpError::InvalidUrl(format!("IPv6 地址无效：{url}"))),
        }
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    if host.is_empty() {
        return Err(HttpError::InvalidUrl(format!("缺少域名：{url}")));
    }
    Ok(UrlParts {
        scheme,
        authority: authority.to_owned(),
        host: host.to_ascii_lowercase(),
        path: after[authority_end..].to_owned(),
    })
}

/// 以当前 URL 为基准解析 `Location`。
fn resolve_location(base: &str, location: &str) -> Result<String, HttpError> {
    let location = location.trim();
    if location.is_empty() {
        return Err(HttpError::RedirectLimit);
    }
    if location.contains("://") {
        return Ok(location.to_owned());
    }
    let base = parse_absolute(base)?;
    if let Some(rest) = location.strip_prefix("//") {
        return Ok(format!("{}://{rest}", base.scheme));
    }
    if location.starts_with('/') {
        return Ok(format!("{}://{}{}", base.scheme, base.authority, location));
    }
    let directory = base
        .path
        .rfind('/')
        .map(|index| &base.path[..=index])
        .unwrap_or("/");
    Ok(format!(
        "{}://{}{}{}",
        base.scheme, base.authority, directory, location
    ))
}

/// 解析后的权限：固定域名集合 + 允许的方法。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpPolicy {
    hosts: Vec<String>,
    methods: Vec<String>,
}

impl HttpPolicy {
    /// 从 manifest 权限与已解析配置构造；动态域名取配置值的 host。
    pub fn from_permissions(
        permissions: &HttpPermissions,
        config: &BTreeMap<String, String>,
    ) -> Result<Self, HttpError> {
        let mut hosts = Vec::new();
        for entry in &permissions.hosts {
            let resolved = if entry.contains("{{") {
                let empty = BTreeMap::new();
                template::render(
                    entry,
                    &Vars {
                        config,
                        captures: &empty,
                        extra: &empty,
                        now_unix: None,
                    },
                )
            } else {
                entry.clone()
            };
            let host = host_of_config_value(&resolved)?;
            if !host.is_empty() {
                hosts.push(host);
            }
        }
        hosts.sort();
        hosts.dedup();
        let methods = permissions
            .effective_methods()
            .into_iter()
            .map(|method| method.to_ascii_uppercase())
            .collect();
        Ok(Self { hosts, methods })
    }

    /// 显式构造（测试与 QuickJS 运行时复用）。
    #[allow(dead_code)]
    pub fn new(hosts: Vec<String>, methods: Vec<String>) -> Self {
        Self {
            hosts: hosts
                .into_iter()
                .map(|host| host.trim().trim_end_matches('.').to_ascii_lowercase())
                .filter(|host| !host.is_empty())
                .collect(),
            methods: methods
                .into_iter()
                .map(|method| method.to_ascii_uppercase())
                .collect(),
        }
    }

    pub fn allows_host(&self, host: &str) -> bool {
        let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
        self.hosts.iter().any(|allowed| allowed == &host)
    }

    pub fn allows_method(&self, method: &str) -> bool {
        let method = method.to_ascii_uppercase();
        self.methods.iter().any(|allowed| allowed == &method)
    }

    #[allow(dead_code)]
    pub fn hosts(&self) -> &[String] {
        &self.hosts
    }
}

/// 配置字段值（`format: "url"`）转 host：完整 URL 取 host，裸域名去掉端口/路径。
fn host_of_config_value(value: &str) -> Result<String, HttpError> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(String::new());
    }
    if value.contains("://") {
        return parse_absolute(value).map(|parts| parts.host);
    }
    let without_path = value.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = without_path.rsplit('@').next().unwrap_or(without_path);
    let host = if let Some(rest) = host_port.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    if host.is_empty() {
        return Err(HttpError::InvalidUrl(format!(
            "配置中的服务器地址无效：{value}"
        )));
    }
    Ok(host.to_ascii_lowercase())
}

/// 带权限校验与重定向复核的请求执行器。
pub struct HttpFetcher {
    transport: Arc<dyn HttpTransport>,
    policy: HttpPolicy,
}

impl HttpFetcher {
    pub fn new(transport: Arc<dyn HttpTransport>, policy: HttpPolicy) -> Self {
        Self { transport, policy }
    }

    /// 校验并执行请求，自动跟随 ≤3 跳重定向；每一跳重新校验方法与域名。
    pub fn execute(&self, request: HttpRequest) -> Result<HttpResponse, HttpError> {
        let mut request = HttpRequest {
            method: request.method.trim().to_ascii_uppercase(),
            timeout: request.timeout.clamp(
                Duration::from_secs(1),
                Duration::from_secs(MAX_REQUEST_TIMEOUT_SECS),
            ),
            ..request
        };
        for hop in 0..=MAX_REDIRECTS {
            let parts = parse_absolute(&request.url)?;
            if !self.policy.allows_method(&request.method) {
                return Err(HttpError::MethodNotAllowed(request.method.clone()));
            }
            if !self.policy.allows_host(&parts.host) {
                return Err(HttpError::HostNotAllowed(parts.host.clone()));
            }
            let response = self.transport.send(&request)?;
            if !matches!(response.status, 301 | 302 | 303 | 307 | 308) {
                return Ok(response);
            }
            if hop == MAX_REDIRECTS {
                return Err(HttpError::RedirectLimit);
            }
            let location = response
                .header("location")
                .ok_or_else(|| {
                    HttpError::InvalidResponse(format!(
                        "HTTP {} 重定向缺少 Location",
                        response.status
                    ))
                })?
                .to_owned();
            let next_url = resolve_location(&request.url, &location)?;
            // 301/302/303 把 POST 降级为 GET 并丢弃请求体；307/308 保留方法与请求体。
            let downgrade =
                matches!(response.status, 301..=303) && request.method.eq_ignore_ascii_case("POST");
            request = HttpRequest {
                method: if downgrade {
                    "GET".to_owned()
                } else {
                    request.method.clone()
                },
                url: next_url,
                headers: request.headers.clone(),
                form: if downgrade {
                    None
                } else {
                    request.form.clone()
                },
                json: if downgrade {
                    None
                } else {
                    request.json.clone()
                },
                timeout: request.timeout,
            };
        }
        Err(HttpError::RedirectLimit)
    }
}

/// 生产传输层：ureq，关闭自动重定向，交给 [`HttpFetcher`] 逐跳复核。
pub struct UreqTransport {
    agent: ureq::Agent,
}

impl UreqTransport {
    pub fn new() -> Self {
        let agent = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout_connect(Duration::from_secs(10))
            .timeout(Duration::from_secs(MAX_REQUEST_TIMEOUT_SECS))
            .tls_connector(std::sync::Arc::new(
                ureq::native_tls::TlsConnector::new().expect("初始化 Windows 原生 TLS 失败"),
            ))
            .build();
        Self { agent }
    }
}

impl Default for UreqTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpTransport for UreqTransport {
    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, HttpError> {
        let mut builder = self.agent.request(&request.method, &request.url);
        for (name, value) in &request.headers {
            builder = builder.set(name, value);
        }
        builder = builder.timeout(request.timeout);
        let result = match (&request.form, &request.json) {
            (Some(form), _) => {
                let pairs: Vec<(&str, &str)> = form
                    .iter()
                    .map(|(key, value)| (key.as_str(), value.as_str()))
                    .collect();
                builder.send_form(&pairs)
            }
            (_, Some(json)) => builder.send_json(json.clone()),
            _ => builder.call(),
        };
        let response = match result {
            Ok(response) => response,
            Err(ureq::Error::Status(_, response)) => response,
            Err(error) => return Err(HttpError::Transport(error.to_string())),
        };
        let status = response.status();
        let headers = response
            .headers_names()
            .into_iter()
            .filter_map(|name| {
                response
                    .header(&name)
                    .map(|value| (name.to_ascii_lowercase(), value.to_owned()))
            })
            .collect();
        let body = response
            .into_string()
            .map_err(|error| HttpError::Transport(error.to_string()))?;
        Ok(HttpResponse {
            status,
            headers,
            body,
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    /// 记录请求并按顺序返回预置响应的假 HTTP。
    pub struct FakeTransport {
        requests: Mutex<Vec<HttpRequest>>,
        responses: Mutex<VecDeque<Result<HttpResponse, HttpError>>>,
    }

    impl FakeTransport {
        pub fn new(responses: Vec<Result<HttpResponse, HttpError>>) -> Self {
            Self {
                requests: Mutex::new(Vec::new()),
                responses: Mutex::new(responses.into()),
            }
        }

        pub fn requests(&self) -> Vec<HttpRequest> {
            self.requests.lock().expect("请求记录锁").clone()
        }
    }

    impl HttpTransport for FakeTransport {
        fn send(&self, request: &HttpRequest) -> Result<HttpResponse, HttpError> {
            self.requests
                .lock()
                .expect("请求记录锁")
                .push(request.clone());
            self.responses
                .lock()
                .expect("响应队列锁")
                .pop_front()
                .unwrap_or_else(|| Err(HttpError::Transport("假 HTTP 响应耗尽".to_owned())))
        }
    }

    pub fn response(status: u16, body: &str) -> HttpResponse {
        HttpResponse {
            status,
            headers: BTreeMap::new(),
            body: body.to_owned(),
        }
    }

    pub fn redirect(status: u16, location: &str) -> HttpResponse {
        let mut headers = BTreeMap::new();
        headers.insert("location".to_owned(), location.to_owned());
        HttpResponse {
            status,
            headers,
            body: String::new(),
        }
    }

    fn policy(hosts: &[&str], methods: &[&str]) -> HttpPolicy {
        HttpPolicy::new(
            hosts.iter().map(|host| (*host).to_owned()).collect(),
            methods.iter().map(|method| (*method).to_owned()).collect(),
        )
    }

    #[test]
    fn static_whitelist_blocks_unknown_hosts_and_methods() {
        let transport = Arc::new(FakeTransport::new(vec![Ok(response(200, "ok"))]));
        let fetcher = HttpFetcher::new(transport.clone(), policy(&["api.example.com"], &["GET"]));

        let error = fetcher
            .execute(HttpRequest::get("https://evil.example.com/x"))
            .expect_err("未声明域名应被拦截");
        assert_eq!(error, HttpError::HostNotAllowed("evil.example.com".into()));
        assert!(transport.requests().is_empty(), "被拦截请求不得发出");

        let error = fetcher
            .execute(HttpRequest {
                method: "POST".into(),
                ..HttpRequest::get("https://api.example.com/x")
            })
            .expect_err("未声明方法应被拦截");
        assert_eq!(error, HttpError::MethodNotAllowed("POST".into()));
        assert!(transport.requests().is_empty());

        let response = fetcher
            .execute(HttpRequest::get("https://API.example.com/x"))
            .expect("大小写不敏感");
        assert_eq!(response.status, 200);
    }

    #[test]
    fn declared_put_method_passes_the_host_proxy_whitelist() {
        let transport = Arc::new(FakeTransport::new(vec![Ok(response(200, "ok"))]));
        let fetcher = HttpFetcher::new(
            transport.clone(),
            policy(&["nacos.example.com"], &["GET", "POST", "PUT"]),
        );
        fetcher
            .execute(HttpRequest {
                method: "PUT".into(),
                url: "https://nacos.example.com/v3/console/ns/instance?enabled=false".into(),
                headers: BTreeMap::new(),
                form: None,
                json: None,
                timeout: Duration::from_secs(15),
            })
            .expect("声明的 PUT 应放行");
        assert_eq!(transport.requests()[0].method, "PUT");
    }

    #[test]
    fn dynamic_hosts_come_from_url_config_fields() {
        let permissions = HttpPermissions {
            hosts: vec!["{{config.server}}".into()],
            methods: vec!["GET".into()],
        };
        let mut config = BTreeMap::new();
        config.insert(
            "server".to_owned(),
            "https://nacos.internal:8848/nacos".to_owned(),
        );
        let policy = HttpPolicy::from_permissions(&permissions, &config).expect("动态域名");
        assert_eq!(policy.hosts(), &["nacos.internal".to_owned()]);

        config.insert("server".to_owned(), "plain.example.com:9000".to_owned());
        let policy = HttpPolicy::from_permissions(&permissions, &config).expect("裸域名");
        assert_eq!(policy.hosts(), &["plain.example.com".to_owned()]);
    }

    #[test]
    fn redirects_are_followed_and_revalidated_per_hop() {
        let transport = Arc::new(FakeTransport::new(vec![
            Ok(redirect(302, "/next")),
            Ok(response(200, r#"{"ok":true}"#)),
        ]));
        let fetcher = HttpFetcher::new(transport.clone(), policy(&["api.example.com"], &["GET"]));
        let response = fetcher
            .execute(HttpRequest::get("https://api.example.com/start?x=1"))
            .expect("同域重定向");
        assert_eq!(response.status, 200);
        assert_eq!(transport.requests()[1].url, "https://api.example.com/next");
    }

    #[test]
    fn redirect_to_disallowed_host_is_blocked_before_dispatch() {
        let transport = Arc::new(FakeTransport::new(vec![
            Ok(redirect(301, "https://evil.example.com/steal")),
            Ok(response(200, "should not happen")),
        ]));
        let fetcher = HttpFetcher::new(transport.clone(), policy(&["api.example.com"], &["GET"]));
        let error = fetcher
            .execute(HttpRequest::get("https://api.example.com/start"))
            .expect_err("跨域重定向必须拦截");
        assert_eq!(error, HttpError::HostNotAllowed("evil.example.com".into()));
        assert_eq!(transport.requests().len(), 1, "越界后不得再发请求");
    }

    #[test]
    fn redirect_limit_and_missing_location_are_enforced() {
        let transport = Arc::new(FakeTransport::new(vec![
            Ok(redirect(302, "/1")),
            Ok(redirect(302, "/2")),
            Ok(redirect(302, "/3")),
            Ok(redirect(302, "/4")),
            Ok(response(200, "unreachable")),
        ]));
        let fetcher = HttpFetcher::new(transport, policy(&["api.example.com"], &["GET"]));
        assert_eq!(
            fetcher
                .execute(HttpRequest::get("https://api.example.com/start"))
                .expect_err("超过 3 跳"),
            HttpError::RedirectLimit
        );

        let transport = Arc::new(FakeTransport::new(vec![Ok(response(302, ""))]));
        let fetcher = HttpFetcher::new(transport, policy(&["api.example.com"], &["GET"]));
        assert!(matches!(
            fetcher.execute(HttpRequest::get("https://api.example.com/start")),
            Err(HttpError::InvalidResponse(_))
        ));
    }

    #[test]
    fn post_redirect_downgrades_to_get_and_drops_body() {
        let transport = Arc::new(FakeTransport::new(vec![
            Ok(redirect(303, "/result")),
            Ok(response(200, "ok")),
        ]));
        let fetcher = HttpFetcher::new(
            transport.clone(),
            policy(&["api.example.com"], &["GET", "POST"]),
        );
        let mut form = BTreeMap::new();
        form.insert("a".to_owned(), "b".to_owned());
        fetcher
            .execute(HttpRequest {
                method: "POST".into(),
                url: "https://api.example.com/submit".into(),
                headers: BTreeMap::new(),
                form: Some(form),
                json: None,
                timeout: Duration::from_secs(15),
            })
            .expect("303 重定向");
        let requests = transport.requests();
        assert_eq!(requests[1].method, "GET");
        assert!(requests[1].form.is_none());
    }

    #[test]
    fn non_http_schemes_are_rejected() {
        let transport = Arc::new(FakeTransport::new(vec![]));
        let fetcher = HttpFetcher::new(transport, policy(&["api.example.com"], &["GET"]));
        for url in [
            "file:///C:/secret",
            "ftp://api.example.com/x",
            "api.example.com",
        ] {
            assert!(
                matches!(
                    fetcher.execute(HttpRequest::get(url)),
                    Err(HttpError::InvalidUrl(_))
                ),
                "{url}"
            );
        }
    }

    #[test]
    fn relative_redirect_resolution_handles_dot_paths_and_scheme_relative() {
        assert_eq!(
            resolve_location("https://a.com/x/y", "z").expect("相对"),
            "https://a.com/x/z"
        );
        assert_eq!(
            resolve_location("https://a.com/x/y?q=1", "/root").expect("绝对路径"),
            "https://a.com/root"
        );
        assert_eq!(
            resolve_location("https://a.com/x", "//b.com/y").expect("协议相对"),
            "https://b.com/y"
        );
        assert_eq!(
            resolve_location("https://a.com/x", "http://b.com/y").expect("绝对 URL"),
            "http://b.com/y"
        );
    }
}
