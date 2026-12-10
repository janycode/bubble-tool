//! 插件配置的连通性验证：独立 ureq 直连探测，按插件 id 分派（ADR-0019）。
//!
//! 与插件运行时出站 HTTP 分开：这里不经白名单代理，直接用既有 `ureq` 传输层
//! 发一次鉴权请求。结果只作告知，失败不影响保存；失败提示只给结构化归类，
//! 不携带响应正文、URL 参数与凭据。

use std::collections::BTreeMap;
use std::sync::mpsc::Sender;
use std::time::Duration;

use base64::Engine;
use tracing::{info, warn};

use super::http::{
    HttpError, HttpRequest, HttpResponse, HttpTransport, UreqTransport, MAX_REDIRECTS,
};
use super::install::plugin_id_of;
use super::manifest::DEFAULT_REQUEST_TIMEOUT_SECS;

/// Nacos 监控插件 id。
const NACOS_ID: &str = "nacos.monitor";
/// Jenkins 构建监控插件 id。
const JENKINS_ID: &str = "jenkins.monitor";

/// 验证结果分类；不携带任何响应内容，避免凭据或内部地址外泄。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProbeOutcome {
    #[default]
    Other,
    Success,
    Unreachable,
    Unauthorized,
    NotFound,
}

impl ProbeOutcome {
    pub fn is_success(self) -> bool {
        matches!(self, Self::Success)
    }

    /// 结果对应的 i18n 词条 key。
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Success => "settings.plugins.probe.success",
            Self::Unreachable => "settings.plugins.probe.unreachable",
            Self::Unauthorized => "settings.plugins.probe.unauthorized",
            Self::NotFound => "settings.plugins.probe.not_found",
            Self::Other => "settings.plugins.probe.other",
        }
    }
}

/// 该插件是否支持「验证连接并保存」。
pub fn supports_probe(plugin_id: &str) -> bool {
    matches!(plugin_id_of(plugin_id), NACOS_ID | JENKINS_ID)
}

/// 异步发起验证：独立线程内直连探测，结果经 channel 回传。
pub fn spawn(
    plugin_id: &str,
    config: BTreeMap<String, String>,
    sender: Sender<(String, ProbeOutcome)>,
) {
    let id = plugin_id.to_owned();
    // 线程闭包需要独立的所有权，启动失败时仍用原 sender 回传结果。
    let outcome_sender = sender.clone();
    let spawned = std::thread::Builder::new()
        .name("plugin-connectivity-probe".to_owned())
        .spawn(move || {
            // TLS 初始化失败等线程内异常也要回传结果，避免按钮永久停在「验证中」。
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let transport = UreqTransport::new();
                probe(&id, &config, &transport)
            }))
            .unwrap_or(ProbeOutcome::Other);
            let _ = outcome_sender.send((id, outcome));
        });
    if let Err(error) = spawned {
        warn!(%error, "启动插件连通性验证线程失败");
        let _ = sender.send((plugin_id.to_owned(), ProbeOutcome::Other));
    }
}

/// 同步探测；测试注入假传输层，生产由 [`spawn`] 调用。
pub fn probe(
    plugin_id: &str,
    config: &BTreeMap<String, String>,
    transport: &dyn HttpTransport,
) -> ProbeOutcome {
    match plugin_id_of(plugin_id) {
        NACOS_ID => probe_nacos(config, transport),
        JENKINS_ID => probe_jenkins(config, transport),
        _ => ProbeOutcome::Other,
    }
}

/// HTTP 状态码归类。
fn classify_status(status: u16) -> ProbeOutcome {
    match status {
        200..=299 => ProbeOutcome::Success,
        401 | 403 => ProbeOutcome::Unauthorized,
        404 => ProbeOutcome::NotFound,
        _ => ProbeOutcome::Other,
    }
}

/// 归一化服务器地址：补协议头、去尾部斜杠。
///
/// `/login` 是用户从浏览器地址栏复制时常见的尾巴，插件轮询前会截断；
/// 探针与之对齐，否则请求 `{地址}/login/api/json` 恒为 404，误报「地址不存在」。
fn normalize_base(server: &str) -> Option<String> {
    let trimmed = server.trim();
    if trimmed.is_empty() {
        return None;
    }
    let with_scheme = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_owned()
    } else {
        format!("http://{trimmed}")
    };
    let before_login = with_scheme
        .find("/login")
        .map(|index| &with_scheme[..index])
        .unwrap_or(&with_scheme);
    Some(before_login.trim_end_matches('/').to_owned())
}

/// Nacos v3 登录地址候选，沿用插件既有规则：
/// 1. 优先 `地址/v3`；
/// 2. 地址无 context path 时补 `地址/nacos/v3`。
fn nacos_candidates(base: &str) -> Vec<String> {
    let mut candidates = vec![format!("{base}/v3")];
    let has_context_path = base
        .split_once("://")
        .map(|(_, rest)| rest.contains('/'))
        .unwrap_or(false);
    if !has_context_path {
        candidates.push(format!("{base}/nacos/v3"));
    }
    candidates
}

/// 响应体是否含非空 accessToken。
fn has_access_token(response: &HttpResponse) -> bool {
    response
        .json()
        .ok()
        .and_then(|value| {
            value
                .get("accessToken")
                .and_then(|token| token.as_str())
                .map(str::to_owned)
        })
        .is_some_and(|token| !token.is_empty())
}

fn probe_nacos(config: &BTreeMap<String, String>, transport: &dyn HttpTransport) -> ProbeOutcome {
    let Some(base) = normalize_base(config.get("server").map(String::as_str).unwrap_or("")) else {
        return ProbeOutcome::Other;
    };
    let username = config.get("username").cloned().unwrap_or_default();
    let password = config.get("password").cloned().unwrap_or_default();
    let mut last = ProbeOutcome::Unreachable;
    for candidate in nacos_candidates(&base) {
        let mut form = BTreeMap::new();
        form.insert("username".to_owned(), username.clone());
        form.insert("password".to_owned(), password.clone());
        let request = HttpRequest {
            method: "POST".to_owned(),
            url: format!("{candidate}/auth/user/login"),
            headers: BTreeMap::new(),
            form: Some(form),
            json: None,
            timeout: Duration::from_secs(DEFAULT_REQUEST_TIMEOUT_SECS),
        };
        match transport.send(&request) {
            Ok(response) => {
                // 1. 2xx 必须有 accessToken 才算登录成功，否则按其他失败归类。
                if response.is_success() {
                    return if has_access_token(&response) {
                        ProbeOutcome::Success
                    } else {
                        ProbeOutcome::Other
                    };
                }
                let outcome = classify_status(response.status);
                // 2. 前缀不对才尝试下一个候选。
                if response.status == 404 {
                    last = outcome;
                    continue;
                }
                return outcome;
            }
            // 与插件登录一致：连不上当前候选就不再试其它前缀，避免地址错误却访问多处。
            Err(HttpError::Transport(_)) => return ProbeOutcome::Unreachable,
            Err(_) => last = ProbeOutcome::Other,
        }
    }
    last
}

/// Jenkins 探针候选地址：
/// 1. 优先 `地址/api/json`；
/// 2. 地址无 context path 时补 `地址/jenkins/api/json`（子路径部署常见前缀）。
fn jenkins_candidates(base: &str) -> Vec<String> {
    let mut candidates = vec![format!("{base}/api/json")];
    let has_context_path = base
        .split_once("://")
        .map(|(_, rest)| rest.contains('/'))
        .unwrap_or(false);
    if !has_context_path {
        candidates.push(format!("{base}/jenkins/api/json"));
    }
    candidates
}

/// 2xx 且响应体是 JSON 才算成功；空响应体视为可达（部分 Jenkins 探针点无内容）。
fn is_json_response(response: &HttpResponse) -> bool {
    if response.body.trim().is_empty() {
        return true;
    }
    response.json().is_ok()
}

/// 跟随重定向发一次探测请求：最多 MAX_REDIRECTS 跳，相对 Location 按源 URL 解析。
fn send_following_redirects(
    transport: &dyn HttpTransport,
    request: &HttpRequest,
) -> Result<HttpResponse, HttpError> {
    let mut current = request.clone();
    for _ in 0..=MAX_REDIRECTS {
        let response = transport.send(&current)?;
        if !matches!(response.status, 301 | 302 | 303 | 307 | 308) {
            return Ok(response);
        }
        let location = response.header("location").ok_or_else(|| {
            HttpError::InvalidResponse(format!("HTTP {} 重定向缺少 Location", response.status))
        })?;
        current.url = resolve_location(&current.url, location)?;
    }
    Err(HttpError::RedirectLimit)
}

/// 解析 Location：绝对地址直接用，相对地址按源 URL 的源站拼接。
fn resolve_location(base: &str, location: &str) -> Result<String, HttpError> {
    let location = location.trim();
    if location.starts_with("http://") || location.starts_with("https://") {
        return Ok(location.to_owned());
    }
    let Some((scheme, rest)) = base.split_once("://") else {
        return Err(HttpError::InvalidUrl(format!("缺少协议头：{base}")));
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    if host.is_empty() {
        return Err(HttpError::InvalidUrl(format!("缺少域名：{base}")));
    }
    Ok(format!(
        "{scheme}://{host}/{}",
        location.trim_start_matches('/')
    ))
}

fn probe_jenkins(config: &BTreeMap<String, String>, transport: &dyn HttpTransport) -> ProbeOutcome {
    let Some(base) = normalize_base(config.get("server").map(String::as_str).unwrap_or("")) else {
        return ProbeOutcome::Other;
    };
    let username = config.get("username").cloned().unwrap_or_default();
    let token = config.get("apiToken").cloned().unwrap_or_default();
    let mut headers = BTreeMap::new();
    if !username.is_empty() || !token.is_empty() {
        let credential = base64::engine::general_purpose::STANDARD
            .encode(format!("{username}:{token}").as_bytes());
        headers.insert("Authorization".to_owned(), format!("Basic {credential}"));
    }
    let mut last = ProbeOutcome::NotFound;
    for candidate in jenkins_candidates(&base) {
        let request = HttpRequest {
            method: "GET".to_owned(),
            url: candidate.clone(),
            headers: headers.clone(),
            form: None,
            json: None,
            timeout: Duration::from_secs(DEFAULT_REQUEST_TIMEOUT_SECS),
        };
        let response = match send_following_redirects(transport, &request) {
            Ok(response) => response,
            // 与 Nacos 一致：连不上当前候选即停止，不再试其它前缀。
            Err(HttpError::Transport(_)) => return ProbeOutcome::Unreachable,
            Err(_) => return ProbeOutcome::Other,
        };
        info!(
            plugin = JENKINS_ID,
            url = %candidate,
            status = response.status,
            "Jenkins 连通性探测响应"
        );
        // 1. 2xx 必须响应体是 JSON，避免重定向到登录页的 200 被当作成功。
        if response.is_success() {
            return if is_json_response(&response) {
                ProbeOutcome::Success
            } else {
                ProbeOutcome::Other
            };
        }
        // 2. 候选前缀不对才继续下一个；其余状态直接归类。
        let outcome = classify_status(response.status);
        if response.status == 404 {
            last = outcome;
            continue;
        }
        return outcome;
    }
    last
}

#[cfg(test)]
mod tests {
    use super::super::http::tests::{redirect, response, FakeTransport};
    use super::*;

    fn config(server: &str) -> BTreeMap<String, String> {
        let mut config = BTreeMap::new();
        config.insert("server".to_owned(), server.to_owned());
        config
    }

    fn nacos_config() -> BTreeMap<String, String> {
        let mut config = config("http://nacos.example.com:8848");
        config.insert("username".to_owned(), "nacos".to_owned());
        config.insert("password".to_owned(), "secret".to_owned());
        config
    }

    #[test]
    fn nacos_login_success_posts_credentials_to_v3_prefix() {
        let transport = FakeTransport::new(vec![Ok(response(
            200,
            r#"{"accessToken":"token-1","tokenTtl":1800}"#,
        ))]);
        assert_eq!(
            probe("nacos.monitor", &nacos_config(), &transport),
            ProbeOutcome::Success
        );
        let requests = transport.requests();
        assert_eq!(requests.len(), 1, "首个候选成功即停止");
        assert_eq!(requests[0].method, "POST");
        assert_eq!(
            requests[0].url,
            "http://nacos.example.com:8848/v3/auth/user/login"
        );
        assert_eq!(
            requests[0]
                .form
                .as_ref()
                .expect("表单")
                .get("username")
                .map(String::as_str),
            Some("nacos")
        );
        assert_eq!(
            requests[0]
                .form
                .as_ref()
                .expect("表单")
                .get("password")
                .map(String::as_str),
            Some("secret")
        );
    }

    #[test]
    fn nacos_wrong_password_is_unauthorized() {
        let transport = FakeTransport::new(vec![Ok(response(403, "denied"))]);
        assert_eq!(
            probe("nacos.monitor", &nacos_config(), &transport),
            ProbeOutcome::Unauthorized
        );
    }

    #[test]
    fn nacos_missing_prefix_falls_back_to_nacos_v3() {
        let transport = FakeTransport::new(vec![
            Ok(response(404, "not found")),
            Ok(response(200, r#"{"accessToken":"token-2"}"#)),
        ]);
        assert_eq!(
            probe("nacos.monitor", &nacos_config(), &transport),
            ProbeOutcome::Success
        );
        let requests = transport.requests();
        assert_eq!(requests.len(), 2, "首个候选 404 后尝试下一个");
        assert!(
            requests[1].url.contains("/nacos/v3/auth/user/login"),
            "第二个候选应带 nacos 前缀：{}",
            requests[1].url
        );
    }

    #[test]
    fn nacos_context_path_does_not_add_nacos_prefix() {
        assert_eq!(
            nacos_candidates("http://host:8848/nacos"),
            vec!["http://host:8848/nacos/v3".to_owned()]
        );
        assert_eq!(
            nacos_candidates("http://host:8848"),
            vec![
                "http://host:8848/v3".to_owned(),
                "http://host:8848/nacos/v3".to_owned()
            ]
        );
    }

    #[test]
    fn nacos_transport_failure_is_unreachable() {
        let transport = FakeTransport::new(vec![Err(HttpError::Transport(
            "connection refused".to_owned(),
        ))]);
        assert_eq!(
            probe("nacos.monitor", &nacos_config(), &transport),
            ProbeOutcome::Unreachable
        );
        assert!(
            transport.requests().len() == 1,
            "连不上首个候选即停止，不再试下一个前缀"
        );
    }

    #[test]
    fn nacos_success_requires_access_token() {
        // 2xx 但无 accessToken 视为失败，避免「请求成功其实没登录」的假阳性。
        let transport = FakeTransport::new(vec![Ok(response(200, r#"{"message":"ok"}"#))]);
        assert_eq!(
            probe("nacos.monitor", &nacos_config(), &transport),
            ProbeOutcome::Other
        );
    }

    #[test]
    fn nacos_blank_server_is_other() {
        let transport = FakeTransport::new(vec![]);
        assert_eq!(
            probe("nacos.monitor", &config("   "), &transport),
            ProbeOutcome::Other
        );
        assert!(transport.requests().is_empty(), "空地址不应发请求");
    }

    #[test]
    fn jenkins_basic_auth_success_hits_api_json() {
        let mut config = config("https://jenkins.example.com");
        config.insert("username".to_owned(), "bob".to_owned());
        config.insert("apiToken".to_owned(), "token".to_owned());
        let transport = FakeTransport::new(vec![Ok(response(200, r#"{"jobs":[]}"#))]);
        assert_eq!(
            probe("jenkins.monitor", &config, &transport),
            ProbeOutcome::Success
        );
        let requests = transport.requests();
        assert_eq!(requests[0].method, "GET");
        assert_eq!(requests[0].url, "https://jenkins.example.com/api/json");
        let auth = requests[0]
            .headers
            .get("Authorization")
            .map(String::as_str)
            .expect("Basic Auth 头");
        assert!(auth.starts_with("Basic "), "{auth}");
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(auth.trim_start_matches("Basic "))
            .expect("Base64");
        assert_eq!(String::from_utf8(decoded).expect("UTF-8"), "bob:token");
    }

    #[test]
    fn jenkins_statuses_are_classified() {
        // 404 会触发候选回退，需要两个 404 才能得到「地址不存在」。
        for (status, expected, responses) in [
            (200, ProbeOutcome::Success, 1),
            (401, ProbeOutcome::Unauthorized, 1),
            (403, ProbeOutcome::Unauthorized, 1),
            (404, ProbeOutcome::NotFound, 2),
            (500, ProbeOutcome::Other, 1),
        ] {
            let mut config = config("https://jenkins.example.com");
            config.insert("username".to_owned(), "bob".to_owned());
            config.insert("apiToken".to_owned(), "token".to_owned());
            let queue: Vec<Result<HttpResponse, HttpError>> =
                (0..responses).map(|_| Ok(response(status, ""))).collect();
            let transport = FakeTransport::new(queue);
            assert_eq!(
                probe("jenkins.monitor", &config, &transport),
                expected,
                "{status}"
            );
        }
    }

    #[test]
    fn jenkins_subpath_prefix_falls_back_after_root_404() {
        let transport = FakeTransport::new(vec![
            Ok(response(404, "not found")),
            Ok(response(200, r#"{"jobs":[]}"#)),
        ]);
        assert_eq!(
            probe(
                "jenkins.monitor",
                &config("https://jenkins.example.com"),
                &transport
            ),
            ProbeOutcome::Success
        );
        let requests = transport.requests();
        assert_eq!(requests.len(), 2, "根路径 404 后应尝试子路径前缀");
        assert_eq!(
            requests[1].url, "https://jenkins.example.com/jenkins/api/json",
            "第二个候选应带 jenkins 前缀"
        );
    }

    #[test]
    fn jenkins_all_candidates_404_is_not_found() {
        let transport = FakeTransport::new(vec![Ok(response(404, "")), Ok(response(404, ""))]);
        assert_eq!(
            probe(
                "jenkins.monitor",
                &config("https://jenkins.example.com"),
                &transport
            ),
            ProbeOutcome::NotFound
        );
        assert_eq!(transport.requests().len(), 2);
    }

    #[test]
    fn normalize_base_strips_login_suffix() {
        // 用户从浏览器复制地址时常带 /login，探针不截断会恒 404 误报地址不存在。
        assert_eq!(
            normalize_base("https://jenkins.example.com/jenkins/login").as_deref(),
            Some("https://jenkins.example.com/jenkins")
        );
        assert_eq!(
            normalize_base("jenkins.example.com/jenkins/login/").as_deref(),
            Some("http://jenkins.example.com/jenkins")
        );
        assert_eq!(
            normalize_base("https://jenkins.example.com").as_deref(),
            Some("https://jenkins.example.com")
        );
        assert_eq!(normalize_base("   "), None);
    }

    #[test]
    fn jenkins_login_suffix_address_is_probed_at_root_api_json() {
        let mut config = config("https://jenkins.example.com/jenkins/login");
        config.insert("username".to_owned(), "bob".to_owned());
        config.insert("apiToken".to_owned(), "token".to_owned());
        let transport = FakeTransport::new(vec![Ok(response(200, r#"{"jobs":[]}"#))]);
        assert_eq!(
            probe("jenkins.monitor", &config, &transport),
            ProbeOutcome::Success
        );
        assert_eq!(
            transport.requests()[0].url,
            "https://jenkins.example.com/jenkins/api/json",
            "不应再请求 /login/api/json"
        );
    }

    #[test]
    fn jenkins_context_path_skips_extra_prefix() {
        assert_eq!(
            jenkins_candidates("https://jenkins.example.com/jenkins"),
            vec!["https://jenkins.example.com/jenkins/api/json".to_owned()]
        );
    }

    #[test]
    fn jenkins_redirect_to_login_page_is_not_success() {
        // 重定向到登录页后返回 200 HTML，不能当作验证成功。
        let transport = FakeTransport::new(vec![Ok(response(
            200,
            r#"<html><body>login</body></html>"#,
        ))]);
        assert_eq!(
            probe(
                "jenkins.monitor",
                &config("https://jenkins.example.com"),
                &transport
            ),
            ProbeOutcome::Other
        );
    }

    #[test]
    fn jenkins_follows_redirect_to_api_json() {
        let transport = FakeTransport::new(vec![
            Ok(redirect(302, "/jenkins/api/json")),
            Ok(response(200, r#"{"jobs":[]}"#)),
        ]);
        assert_eq!(
            probe(
                "jenkins.monitor",
                &config("https://jenkins.example.com"),
                &transport
            ),
            ProbeOutcome::Success
        );
        let requests = transport.requests();
        assert_eq!(
            requests[1].url, "https://jenkins.example.com/jenkins/api/json",
            "相对 Location 应按源站拼接"
        );
    }

    #[test]
    fn jenkins_transport_failure_is_unreachable() {
        let mut config = config("https://jenkins.example.com");
        config.insert("username".to_owned(), "bob".to_owned());
        config.insert("apiToken".to_owned(), "token".to_owned());
        let transport = FakeTransport::new(vec![Err(HttpError::Transport("timeout".to_owned()))]);
        assert_eq!(
            probe("jenkins.monitor", &config, &transport),
            ProbeOutcome::Unreachable
        );
    }

    #[test]
    fn unknown_plugin_and_instance_suffix_fall_back() {
        let transport = FakeTransport::new(vec![]);
        assert_eq!(
            probe(
                "weather.open-meteo",
                &config("https://api.example.com"),
                &transport
            ),
            ProbeOutcome::Other
        );
        // 实例 id 命中基础插件。
        assert!(supports_probe("nacos.monitor#1"));
        assert!(!supports_probe("weather.open-meteo"));
    }

    #[test]
    fn outcome_labels_are_distinct() {
        let keys = [
            ProbeOutcome::Success,
            ProbeOutcome::Unreachable,
            ProbeOutcome::Unauthorized,
            ProbeOutcome::NotFound,
            ProbeOutcome::Other,
        ];
        let mut seen = std::collections::BTreeSet::new();
        for outcome in keys {
            assert!(seen.insert(outcome.label_key()), "结果词条 key 重复");
        }
    }
}
