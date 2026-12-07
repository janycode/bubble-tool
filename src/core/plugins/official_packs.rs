//! 官方 AI 余额/额度包夹具测试（#19）。
//!
//! 直接读取仓库内 `plugins/official/` 的真实 manifest，用 [`FakeTransport`] 注入
//! 提供方响应，覆盖包结构、正常解析、阈值触发、401 失败与恢复。测试不触网。
//!
//! 六个包的结构并不完全一致（GET/POST、Bearer/裸 Key/Cookie、余额/已用率/剩余容量），
//! 因此夹具用一张表描述差异，测试逻辑保持统一。

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{json, Value};

use super::engine::{PluginEngine, PluginState, PollStatus};
use super::http::tests::{response, FakeTransport};
use super::http::{HttpError, HttpResponse};
use super::install::PluginStore;
use super::manifest::{
    CompareOp, ConfigFieldType, Manifest, PluginCategory, PluginKind, SeverityName, TriggerType,
};
use crate::core::notify::Severity;
use crate::test_support::TempDir;

/// 一个官方 AI 包的夹具：真实 manifest + 最小响应样本。
struct Pack {
    id: &'static str,
    host: &'static str,
    /// 请求 URL 中必须出现的路径（不含查询串）。
    path: &'static str,
    method: &'static str,
    threshold: i64,
    /// 除 `threshold` 外的必填配置（key, 值）。
    config: &'static [(&'static str, &'static str)],
    /// 期望出现的请求头（header, 渲染后的值）。
    auth: (&'static str, &'static str),
    /// manifest 中该请求头的模板原文。
    auth_template: &'static str,
    low_body: &'static str,
    healthy_body: &'static str,
    card_title: &'static str,
    warn_title: &'static str,
    /// 阈值通知正文中应出现的取值（与卡片格式的差异在此吸收）。
    warn_value: &'static str,
    dedup_key: &'static str,
    low_card: &'static str,
    healthy_card: &'static str,
    threshold_card: &'static str,
}

const PACKS: [Pack; 6] = [
    Pack {
        id: "ai.deepseek-balance",
        host: "api.deepseek.com",
        path: "/user/balance",
        method: "GET",
        threshold: 10,
        config: &[("apiKey", "sk-test")],
        auth: ("Authorization", "Bearer sk-test"),
        auth_template: "Bearer {{config.apiKey}}",
        low_body: r#"{"is_available":true,"balance_infos":[{"currency":"CNY","total_balance":"8.20","granted_balance":"0.00","topped_up_balance":"8.20"}]}"#,
        healthy_body: r#"{"is_available":true,"balance_infos":[{"currency":"CNY","total_balance":"20.00","granted_balance":"0.00","topped_up_balance":"20.00"}]}"#,
        card_title: "DeepSeek 余额",
        warn_title: "DeepSeek 余额不足",
        warn_value: "8.20 CNY",
        dedup_key: "deepseek-balance-low",
        low_card: "8.20 CNY",
        healthy_card: "20.00 CNY",
        threshold_card: "10 CNY",
    },
    Pack {
        id: "ai.openrouter-usage",
        host: "openrouter.ai",
        path: "/api/v1/key",
        method: "GET",
        threshold: 5,
        config: &[("apiKey", "sk-test")],
        auth: ("Authorization", "Bearer sk-test"),
        auth_template: "Bearer {{config.apiKey}}",
        low_body: r#"{"data":{"label":"sk-or-...","limit":50,"limit_remaining":42.5,"usage":7.5,"usage_daily":0.4,"usage_weekly":2.1,"usage_monthly":7.5}}"#,
        healthy_body: r#"{"data":{"label":"sk-or-...","limit":50,"limit_remaining":47.5,"usage":2.5,"usage_daily":0.1,"usage_weekly":1.1,"usage_monthly":2.5}}"#,
        card_title: "OpenRouter 用量",
        warn_title: "OpenRouter 本月花费超阈值",
        warn_value: "$7.5",
        dedup_key: "openrouter-monthly-spend",
        low_card: "$7.5",
        healthy_card: "$2.5",
        threshold_card: "$5",
    },
    Pack {
        id: "ai.glm-quota",
        host: "open.bigmodel.cn",
        path: "/api/monitor/usage/quota/limit",
        method: "GET",
        threshold: 80,
        config: &[("apiKey", "sk-test")],
        // 智谱该接口使用裸 Key，不带 Bearer 前缀。
        auth: ("Authorization", "sk-test"),
        auth_template: "{{config.apiKey}}",
        low_body: r#"{"data":{"limits":[{"percentage":92}]}}"#,
        healthy_body: r#"{"data":{"limits":[{"percentage":45}]}}"#,
        card_title: "GLM 额度",
        warn_title: "GLM 额度不足",
        warn_value: "92%",
        dedup_key: "glm-quota-high",
        low_card: "92 %",
        healthy_card: "45 %",
        threshold_card: "80 %",
    },
    Pack {
        id: "ai.codex-usage",
        host: "chatgpt.com",
        path: "/backend-api/wham/usage",
        method: "GET",
        threshold: 80,
        config: &[("accessToken", "tok-test"), ("accountId", "acct-test")],
        auth: ("Authorization", "Bearer tok-test"),
        auth_template: "Bearer {{config.accessToken}}",
        low_body: r#"{"rate_limit":{"primary_window":{"used_percent":92}}}"#,
        healthy_body: r#"{"rate_limit":{"primary_window":{"used_percent":45}}}"#,
        card_title: "Codex 用量",
        warn_title: "Codex 额度不足",
        warn_value: "92%",
        dedup_key: "codex-quota-high",
        low_card: "92 %",
        healthy_card: "45 %",
        threshold_card: "80 %",
    },
    Pack {
        id: "ai.doubao-quota",
        host: "www.doubao.com",
        path: "/alice/commerce/sale/subscription/quota/summary/",
        method: "POST",
        threshold: 80,
        config: &[("cookie", "sessionid=test")],
        auth: ("Cookie", "sessionid=test"),
        auth_template: "{{config.cookie}}",
        low_body: r#"{"data":{"window_limit_section":{"window_limit_groups":[{"window_limits":[{"used_percent":92}]}]}}}"#,
        healthy_body: r#"{"data":{"window_limit_section":{"window_limit_groups":[{"window_limits":[{"used_percent":45}]}]}}}"#,
        card_title: "豆包额度",
        warn_title: "豆包额度不足",
        warn_value: "92%",
        dedup_key: "doubao-quota-high",
        low_card: "92 %",
        healthy_card: "45 %",
        threshold_card: "80 %",
    },
    Pack {
        id: "ai.workbuddy-quota",
        host: "www.codebuddy.cn",
        path: "/billing/meter/get-user-resource-summary",
        method: "POST",
        threshold: 100,
        config: &[("accessToken", "tok-test"), ("uid", "user-1")],
        auth: ("Authorization", "Bearer tok-test"),
        auth_template: "Bearer {{config.accessToken}}",
        low_body: r#"{"data":{"Packages":[{"PackageCode":"CodingPlan","CycleRemainCapacity":42}]}}"#,
        healthy_body: r#"{"data":{"Packages":[{"PackageCode":"CodingPlan","CycleRemainCapacity":500}]}}"#,
        card_title: "WorkBuddy 额度",
        warn_title: "WorkBuddy 额度不足",
        warn_value: "42",
        dedup_key: "workbuddy-quota-low",
        low_card: "42",
        healthy_card: "500",
        threshold_card: "100",
    },
];

fn official_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("plugins")
        .join("official")
}

fn manifest_for(pack: &Pack) -> Manifest {
    Manifest::from_package_dir(&official_root().join(pack.id))
        .unwrap_or_else(|error| panic!("{} 的 manifest 应可加载：{error}", pack.id))
}

fn config_for(pack: &Pack) -> BTreeMap<String, Value> {
    let mut config = BTreeMap::new();
    for (key, value) in pack.config {
        config.insert((*key).to_owned(), json!(*value));
    }
    config.insert("threshold".to_owned(), json!(pack.threshold));
    config
}

fn engine_for(
    pack: &Pack,
    responses: Vec<Result<HttpResponse, HttpError>>,
) -> (PluginEngine, Arc<FakeTransport>) {
    let transport = Arc::new(FakeTransport::new(responses));
    let engine = PluginEngine::new(
        manifest_for(pack),
        &config_for(pack),
        PluginState::default(),
        transport.clone(),
    )
    .unwrap_or_else(|error| panic!("{} 引擎应可创建：{error}", pack.id));
    (engine, transport)
}

fn ok(body: &str) -> Result<HttpResponse, HttpError> {
    Ok(response(200, body))
}

fn request_url(pack: &Pack) -> String {
    format!("https://{}{}", pack.host, pack.path)
}

/// 卡片取值集合，避免不同包的卡片项顺序/数量差异打断通用断言。
fn card_values(card: &super::card::StatusCard) -> Vec<&str> {
    card.items.iter().map(|item| item.value.as_str()).collect()
}

#[test]
fn official_packs_are_loadable_and_structurally_valid() {
    let root = official_root();
    let mut directories: Vec<String> = std::fs::read_dir(&root)
        .expect("读取 plugins/official")
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("ai."))
        .collect();
    directories.sort();
    let mut ids: Vec<&str> = PACKS.iter().map(|pack| pack.id).collect();
    ids.sort_unstable();
    assert_eq!(
        directories, ids,
        "plugins/official 下应恰好包含六个 AI 余额/额度包"
    );

    for pack in &PACKS {
        let dir = root.join(pack.id);
        assert!(dir.join("manifest.json").is_file(), "{}", pack.id);
        assert!(dir.join("README.md").is_file(), "{} 缺少 README", pack.id);
        assert!(!dir.join("main.js").exists(), "声明式包不应带代码");

        let manifest = manifest_for(pack);
        assert_eq!(manifest.id, pack.id);
        assert_eq!(manifest.kind, PluginKind::Declarative);
        assert_eq!(manifest.api_version, 1);
        assert_eq!(manifest.category, PluginCategory::AiBalance, "{}", pack.id);
        assert_eq!(manifest.icon.as_deref(), Some("icon.png"), "{}", pack.id);
        assert_eq!(manifest.interval, 60, "{} 默认每分钟轮询", pack.id);
        assert_eq!(manifest.effective_interval(), 60);
        assert!(!manifest.name.trim().is_empty());
        assert!(!manifest.description.trim().is_empty());

        assert_eq!(
            manifest.permissions.http.hosts,
            vec![pack.host.to_owned()],
            "{} 只应声明各自 API 主机",
            pack.id
        );
        assert_eq!(
            manifest.permissions.http.effective_methods(),
            vec![pack.method.to_owned()],
            "{} 只读",
            pack.id
        );

        let mut expected_keys: Vec<&str> = pack.config.iter().map(|(key, _)| *key).collect();
        expected_keys.push("threshold");
        let keys: Vec<&str> = manifest
            .config
            .fields
            .iter()
            .map(|field| field.key.as_str())
            .collect();
        assert_eq!(keys, expected_keys, "{} 表单字段", pack.id);
        for (key, _) in pack.config {
            let field = manifest.config.field(key).expect(key);
            assert!(field.required, "{}.{} 必填", pack.id, key);
            assert!(
                matches!(
                    field.field_type,
                    ConfigFieldType::Password | ConfigFieldType::Text
                ),
                "{}.{} 应为凭据/文本字段",
                pack.id,
                key
            );
        }
        let threshold = manifest.config.field("threshold").expect("threshold");
        assert_eq!(threshold.field_type, ConfigFieldType::Number);
        assert!(threshold.required);
        assert_eq!(threshold.default, Some(json!(pack.threshold)));

        assert_eq!(manifest.pipeline.steps.len(), 1, "{}", pack.id);
        let step = &manifest.pipeline.steps[0];
        assert_eq!(step.request.method.to_ascii_uppercase(), pack.method);
        assert!(
            step.request.url.starts_with(&request_url(pack)),
            "{}: {}",
            pack.id,
            step.request.url
        );
        assert_eq!(
            step.request.headers[pack.auth.0], pack.auth_template,
            "{} 的请求头模板",
            pack.id
        );
        assert!(!step.capture.is_empty(), "{} 应捕获指标", pack.id);

        let card = manifest.card.as_ref().expect("卡片");
        assert!(!card.items.is_empty(), "{}", pack.id);
        assert!(card.items.iter().all(|item| !item.value.trim().is_empty()));

        let types: Vec<TriggerType> = manifest
            .pipeline
            .triggers
            .iter()
            .map(|trigger| trigger.trigger_type)
            .collect();
        assert!(types.contains(&TriggerType::Threshold), "{}", pack.id);
        assert!(types.contains(&TriggerType::Failure), "{}", pack.id);
        assert!(types.contains(&TriggerType::Recovered), "{}", pack.id);
        let threshold_trigger = manifest
            .pipeline
            .triggers
            .iter()
            .find(|trigger| trigger.trigger_type == TriggerType::Threshold)
            .expect("阈值触发器");
        assert_eq!(threshold_trigger.dedup_key.as_deref(), Some(pack.dedup_key));
        assert_eq!(
            threshold_trigger.severity,
            SeverityName::Critical,
            "{}",
            pack.id
        );
        assert_eq!(threshold_trigger.actions.len(), 1);
        assert!(threshold_trigger.actions[0]
            .open_url
            .as_deref()
            .is_some_and(|url| url.starts_with("https://")));
        let failure = manifest
            .pipeline
            .triggers
            .iter()
            .find(|trigger| trigger.trigger_type == TriggerType::Failure)
            .expect("失败触发器");
        assert_eq!(failure.severity, SeverityName::Warn, "{}", pack.id);
        let recovered = manifest
            .pipeline
            .triggers
            .iter()
            .find(|trigger| trigger.trigger_type == TriggerType::Recovered)
            .expect("恢复触发器");
        assert_eq!(recovered.severity, SeverityName::Info, "{}", pack.id);

        // 目录本身就是可安装的插件包，README 随包复制。
        let temp = TempDir::new("official-pack-install");
        let store = PluginStore::new(temp.path().join("plugins"));
        let installed = store
            .install_from_dir(&dir)
            .unwrap_or_else(|error| panic!("{} 应可安装：{error}", pack.id));
        assert_eq!(installed.id, pack.id);
        assert_eq!(installed.version, manifest.version);
        assert!(installed.enabled);
        assert!(store.package_dir(pack.id).join("README.md").is_file());
    }
}

#[test]
fn first_low_poll_is_silent_then_threshold_warns_once() {
    for pack in &PACKS {
        let (mut engine, transport) = engine_for(
            pack,
            vec![ok(pack.low_body), ok(pack.low_body), ok(pack.low_body)],
        );

        let report = engine.poll(1_700_000_000);
        assert_eq!(
            report.status,
            PollStatus::Success { baseline: true },
            "{} 首轮成功建立基线",
            pack.id
        );
        assert!(report.notifications.is_empty(), "{} 首轮静默", pack.id);
        let card = report.card.expect("基线轮也更新卡片");
        assert_eq!(card.title, pack.card_title, "{}", pack.id);
        assert!(!card.items[0].label.trim().is_empty());
        let values = card_values(&card);
        assert!(values.contains(&pack.low_card), "{}: {values:?}", pack.id);
        assert!(
            values.contains(&pack.threshold_card),
            "{}: {values:?}",
            pack.id
        );

        let request = &transport.requests()[0];
        assert_eq!(request.method, pack.method);
        assert!(
            request.url.starts_with(&request_url(pack)),
            "{}: {}",
            pack.id,
            request.url
        );
        assert_eq!(request.headers[pack.auth.0], pack.auth.1);
        assert_eq!(request.timeout.as_secs(), 15);

        let report = engine.poll(1_700_003_600);
        assert_eq!(report.notifications.len(), 1, "{} 阈值提醒一次", pack.id);
        let notification = &report.notifications[0];
        assert_eq!(notification.source, pack.id);
        assert_eq!(notification.severity, Severity::Urgent, "{}", pack.id);
        assert_eq!(notification.title, pack.warn_title);
        assert_eq!(notification.dedup_key.as_deref(), Some(pack.dedup_key));
        assert!(
            notification.body.contains(pack.warn_value),
            "{}: {}",
            pack.id,
            notification.body
        );
        assert_eq!(notification.actions.len(), 1, "{}", pack.id);
        assert!(notification.actions[0].url.starts_with("https://"));

        let report = engine.poll(1_700_007_200);
        assert!(
            report.notifications.is_empty(),
            "{} 条件持续期间不重复提醒",
            pack.id
        );
    }
}

#[test]
fn unauthorized_round_fails_once_and_recovers_once() {
    for pack in &PACKS {
        let unauthorized = Ok(response(401, r#"{"error":{"message":"invalid api key"}}"#));
        let (mut engine, _) = engine_for(
            pack,
            vec![
                unauthorized.clone(),
                unauthorized,
                ok(pack.healthy_body),
                ok(pack.healthy_body),
            ],
        );

        let report = engine.poll(0);
        assert!(report.is_failure(), "{} 401 应失败", pack.id);
        assert_eq!(report.notifications.len(), 1, "{} 失败提醒一次", pack.id);
        let notification = &report.notifications[0];
        assert_eq!(notification.severity, Severity::Warning);
        assert!(
            notification.title.contains("查询失败"),
            "{}: {}",
            pack.id,
            notification.title
        );
        assert!(
            notification.body.contains("HTTP 401"),
            "{}: {}",
            pack.id,
            notification.body
        );
        assert!(report.card.is_none(), "失败轮不更新卡片");

        let report = engine.poll(60);
        assert!(
            report.notifications.is_empty(),
            "{} 同一失败状态只提醒一次",
            pack.id
        );

        let report = engine.poll(120);
        assert_eq!(
            report.status,
            PollStatus::Success { baseline: true },
            "{} 恢复后重新建立基线",
            pack.id
        );
        assert_eq!(report.notifications.len(), 1, "{} 恢复提醒一次", pack.id);
        assert_eq!(report.notifications[0].severity, Severity::Reminder);
        assert!(report.notifications[0].title.contains("恢复"));
        let card = report.card.expect("恢复轮更新卡片");
        assert_eq!(card.title, pack.card_title, "{}", pack.id);
        let values = card_values(&card);
        assert!(
            values.contains(&pack.healthy_card),
            "{}: {values:?}",
            pack.id
        );

        let report = engine.poll(180);
        assert!(
            report.notifications.is_empty(),
            "{} 恢复只提醒一次",
            pack.id
        );
    }
}

#[test]
fn healthy_responses_render_cards_without_alerts() {
    for pack in &PACKS {
        let (mut engine, _) = engine_for(pack, vec![ok(pack.healthy_body), ok(pack.healthy_body)]);
        let report = engine.poll(0);
        assert!(report.notifications.is_empty(), "{}", pack.id);
        let card = report.card.expect("卡片");
        assert_eq!(card.title, pack.card_title, "{}", pack.id);
        let values = card_values(&card);
        assert!(
            values.contains(&pack.healthy_card),
            "{}: {values:?}",
            pack.id
        );
        assert!(
            values.contains(&pack.threshold_card),
            "{}: {values:?}",
            pack.id
        );
        let report = engine.poll(60);
        assert!(
            report.notifications.is_empty(),
            "{} 正常值不应提醒",
            pack.id
        );
    }
}

#[test]
fn threshold_rearms_with_a_stable_dedup_key() {
    // 条件解除后重新武装；提醒键保持不变，宿主 30 分钟冷却才能跨轮抑制。
    for pack in &PACKS {
        let (mut engine, _) = engine_for(
            pack,
            vec![
                ok(pack.low_body),
                ok(pack.low_body),
                ok(pack.healthy_body),
                ok(pack.low_body),
                ok(pack.low_body),
            ],
        );
        assert!(engine.poll(0).notifications.is_empty(), "基线");
        let first = engine.poll(60).notifications;
        assert_eq!(first.len(), 1, "{}", pack.id);
        assert!(engine.poll(120).notifications.is_empty(), "条件解除");
        let second = engine.poll(180).notifications;
        assert_eq!(second.len(), 1, "{} 重新武装", pack.id);
        assert_eq!(second[0].dedup_key, first[0].dedup_key);
        assert!(engine.poll(240).notifications.is_empty(), "再次抑制");
    }
}

#[test]
fn network_failure_is_reported_with_reason() {
    let pack = &PACKS[0];
    let (mut engine, _) = engine_for(
        pack,
        vec![
            Err(HttpError::Transport("connection refused".to_owned())),
            ok(pack.healthy_body),
        ],
    );
    let report = engine.poll(0);
    assert!(report.is_failure());
    assert_eq!(report.notifications.len(), 1);
    assert!(report.notifications[0].body.contains("HTTP 请求失败"));
    let report = engine.poll(60);
    assert_eq!(report.notifications.len(), 1);
    assert!(report.notifications[0].title.contains("恢复"));
    let card = report.card.expect("卡片");
    let values = card_values(&card);
    assert!(values.contains(&pack.healthy_card), "{values:?}");
}

#[test]
fn captured_values_are_json_paths_for_threshold_parsing() {
    // 防止 manifest 误把数值字段写成非 JSONPath，导致阈值被静默跳过。
    for pack in &PACKS {
        let manifest = manifest_for(pack);
        for path in manifest.pipeline.steps[0].capture.values() {
            assert!(path.starts_with('$'), "{}: {path}", pack.id);
        }
        let trigger = manifest
            .pipeline
            .triggers
            .iter()
            .find(|trigger| trigger.trigger_type == TriggerType::Threshold)
            .expect("阈值触发器");
        let op = trigger.op.expect("阈值触发器需要 op");
        // 余额/剩余容量低于阈值提醒；已用率/花费高于阈值提醒。
        let expected_op = match pack.id {
            "ai.deepseek-balance" | "ai.workbuddy-quota" => CompareOp::Lt,
            _ => CompareOp::Gt,
        };
        assert_eq!(op, expected_op, "{} 的阈值方向", pack.id);
    }
}

#[test]
fn openrouter_manifest_captures_monthly_usage_not_a_fake_balance() {
    let manifest =
        Manifest::from_package_dir(&official_root().join("ai.openrouter-usage")).expect("manifest");
    assert_eq!(
        manifest.pipeline.steps[0].capture["monthly"],
        "$.data.usage_monthly"
    );
    assert_eq!(
        manifest.pipeline.steps[0].request.url,
        "https://openrouter.ai/api/v1/key"
    );
}

#[test]
fn config_defaults_cover_credentials_and_threshold() {
    // 每个包的默认值 = 凭据字段（空）+ 阈值；不额外暴露主机、用户名等字段。
    for pack in &PACKS {
        let manifest = manifest_for(pack);
        let values: BTreeMap<String, Value> = manifest.config.defaults();
        assert_eq!(values.len(), pack.config.len() + 1, "{}", pack.id);
        assert_eq!(values["threshold"], json!(pack.threshold));
        for (key, _) in pack.config {
            assert_eq!(values[*key], json!(""), "{}.{}", pack.id, key);
        }
    }
}
