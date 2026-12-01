//! 官方 AI 余额包夹具测试（#19）。
//!
//! 直接读取仓库内 `plugins/official/` 的真实 manifest，用 [`FakeTransport`] 注入
//! 提供方响应，覆盖包结构、正常解析、阈值触发、401 失败与恢复。测试不触网。

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{json, Value};

use super::engine::{PluginEngine, PluginState, PollStatus};
use super::http::tests::{response, FakeTransport};
use super::http::{HttpError, HttpResponse};
use super::install::PluginStore;
use super::manifest::{ConfigFieldType, Manifest, PluginKind, TriggerType};
use crate::core::notify::Severity;
use crate::test_support::TempDir;

/// 一个官方包的夹具：真实 manifest + 最小响应样本。
struct PackFixture {
    id: &'static str,
    host: &'static str,
    /// 请求 URL 中必须出现的路径（不含查询串）。
    path: &'static str,
    threshold: i64,
    low_body: &'static str,
    healthy_body: &'static str,
    low_card: &'static str,
    healthy_card: &'static str,
    threshold_card: &'static str,
    card_title: &'static str,
    warn_title: &'static str,
    dedup_key: &'static str,
}

const PACKS: [PackFixture; 5] = [
    PackFixture {
        id: "ai.deepseek-balance",
        host: "api.deepseek.com",
        path: "/user/balance",
        threshold: 10,
        low_body: r#"{"is_available":true,"balance_infos":[{"currency":"CNY","total_balance":"8.20","granted_balance":"0.00","topped_up_balance":"8.20"}]}"#,
        healthy_body: r#"{"is_available":true,"balance_infos":[{"currency":"CNY","total_balance":"20.00","granted_balance":"0.00","topped_up_balance":"20.00"}]}"#,
        low_card: "8.20 CNY",
        healthy_card: "20.00 CNY",
        threshold_card: "10 CNY",
        card_title: "DeepSeek 余额",
        warn_title: "DeepSeek 余额不足",
        dedup_key: "deepseek-balance-low",
    },
    PackFixture {
        id: "ai.moonshot-balance",
        host: "api.moonshot.cn",
        path: "/v1/users/me/balance",
        threshold: 10,
        low_body: r#"{"code":0,"data":{"available_balance":8.25,"voucher_balance":8.25,"cash_balance":0},"scode":"0x0","status":true}"#,
        healthy_body: r#"{"code":0,"data":{"available_balance":20.5,"voucher_balance":20.5,"cash_balance":0},"scode":"0x0","status":true}"#,
        low_card: "8.25 CNY",
        healthy_card: "20.5 CNY",
        threshold_card: "10 CNY",
        card_title: "Moonshot 余额",
        warn_title: "Moonshot 余额不足",
        dedup_key: "moonshot-balance-low",
    },
    PackFixture {
        id: "ai.siliconflow-balance",
        host: "api.siliconflow.cn",
        path: "/v1/user/info",
        threshold: 10,
        low_body: r#"{"code":20000,"message":"OK","status":true,"data":{"id":"u1","balance":"8.88","chargeBalance":"0","totalBalance":"8.88"}}"#,
        healthy_body: r#"{"code":20000,"message":"OK","status":true,"data":{"id":"u1","balance":"88.00","chargeBalance":"0","totalBalance":"88.00"}}"#,
        low_card: "8.88 CNY",
        healthy_card: "88.00 CNY",
        threshold_card: "10 CNY",
        card_title: "硅基流动余额",
        warn_title: "硅基流动余额不足",
        dedup_key: "siliconflow-balance-low",
    },
    PackFixture {
        id: "ai.openrouter-usage",
        host: "openrouter.ai",
        path: "/api/v1/key",
        threshold: 5,
        low_body: r#"{"data":{"label":"sk-or-...","limit":50,"limit_remaining":42.5,"usage":7.5,"usage_daily":0.4,"usage_weekly":2.1,"usage_monthly":7.5}}"#,
        healthy_body: r#"{"data":{"label":"sk-or-...","limit":50,"limit_remaining":47.5,"usage":2.5,"usage_daily":0.1,"usage_weekly":1.1,"usage_monthly":2.5}}"#,
        low_card: "$7.5",
        healthy_card: "$2.5",
        threshold_card: "$5",
        card_title: "OpenRouter 用量",
        warn_title: "OpenRouter 本月花费超阈值",
        dedup_key: "openrouter-monthly-spend",
    },
    PackFixture {
        id: "ai.openai-usage",
        host: "api.openai.com",
        path: "/v1/organization/costs",
        threshold: 20,
        // 12.5 + 5 + 3 = 20.5，跨桶跨结果求和。
        low_body: r#"{"object":"page","data":[{"object":"bucket","start_time":1,"end_time":2,"results":[{"object":"organization.costs.result","amount":{"value":12.5,"currency":"usd"}}]},{"object":"bucket","start_time":2,"end_time":3,"results":[{"object":"organization.costs.result","amount":{"value":5,"currency":"usd"}},{"object":"organization.costs.result","amount":{"value":3,"currency":"usd"}}]}],"has_more":false,"next_page":null}"#,
        // 5 + 2.5 = 7.5。
        healthy_body: r#"{"object":"page","data":[{"object":"bucket","start_time":1,"end_time":2,"results":[{"object":"organization.costs.result","amount":{"value":5,"currency":"usd"}}]},{"object":"bucket","start_time":2,"end_time":3,"results":[{"object":"organization.costs.result","amount":{"value":2.5,"currency":"usd"}}]}],"has_more":false,"next_page":null}"#,
        low_card: "$20.5",
        healthy_card: "$7.5",
        threshold_card: "$20",
        card_title: "OpenAI 近 30 天花费",
        warn_title: "OpenAI 近 30 天花费超阈值",
        dedup_key: "openai-spend-30d",
    },
];

fn official_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("plugins")
        .join("official")
}

fn manifest_for(fixture: &PackFixture) -> Manifest {
    Manifest::from_package_dir(&official_root().join(fixture.id))
        .unwrap_or_else(|error| panic!("{} 的 manifest 应可加载：{error}", fixture.id))
}

fn engine_for(
    fixture: &PackFixture,
    responses: Vec<Result<HttpResponse, HttpError>>,
) -> (PluginEngine, Arc<FakeTransport>) {
    let transport = Arc::new(FakeTransport::new(responses));
    let mut config = BTreeMap::new();
    config.insert("apiKey".to_owned(), json!("sk-test"));
    config.insert("threshold".to_owned(), json!(fixture.threshold));
    let engine = PluginEngine::new(
        manifest_for(fixture),
        &config,
        PluginState::default(),
        transport.clone(),
    )
    .unwrap_or_else(|error| panic!("{} 引擎应可创建：{error}", fixture.id));
    (engine, transport)
}

fn ok(body: &str) -> Result<HttpResponse, HttpError> {
    Ok(response(200, body))
}

fn request_url(fixture: &PackFixture) -> String {
    format!("https://{}{}", fixture.host, fixture.path)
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
    let mut ids: Vec<&str> = PACKS.iter().map(|fixture| fixture.id).collect();
    ids.sort_unstable();
    assert_eq!(
        directories, ids,
        "plugins/official 下应恰好包含五个 AI 余额包"
    );

    for fixture in &PACKS {
        let dir = root.join(fixture.id);
        assert!(dir.join("manifest.json").is_file(), "{}", fixture.id);
        assert!(
            dir.join("README.md").is_file(),
            "{} 缺少 README",
            fixture.id
        );
        assert!(!dir.join("main.js").exists(), "声明式包不应带代码");

        let manifest = manifest_for(fixture);
        assert_eq!(manifest.id, fixture.id);
        assert_eq!(manifest.kind, PluginKind::Declarative);
        assert_eq!(manifest.api_version, 1);
        assert_eq!(manifest.interval, 3600, "{} 默认每小时轮询", fixture.id);
        assert_eq!(manifest.effective_interval(), 3600);
        assert!(!manifest.name.trim().is_empty());
        assert!(!manifest.description.trim().is_empty());

        assert_eq!(
            manifest.permissions.http.hosts,
            vec![fixture.host.to_owned()],
            "{} 只应声明各自 API 主机",
            fixture.id
        );
        assert_eq!(
            manifest.permissions.http.effective_methods(),
            vec!["GET".to_owned()],
            "{} 只读",
            fixture.id
        );

        let keys: Vec<&str> = manifest
            .config
            .fields
            .iter()
            .map(|field| field.key.as_str())
            .collect();
        assert_eq!(
            keys,
            ["apiKey", "threshold"],
            "{} 表单只要求 Key/阈值",
            fixture.id
        );
        let api_key = manifest.config.field("apiKey").expect("apiKey");
        assert_eq!(api_key.field_type, ConfigFieldType::Password);
        assert!(api_key.required);
        let threshold = manifest.config.field("threshold").expect("threshold");
        assert_eq!(threshold.field_type, ConfigFieldType::Number);
        assert!(threshold.required);
        assert_eq!(threshold.default, Some(json!(fixture.threshold)));

        assert_eq!(manifest.pipeline.steps.len(), 1, "{}", fixture.id);
        let step = &manifest.pipeline.steps[0];
        assert_eq!(step.request.method.to_ascii_uppercase(), "GET");
        assert!(
            step.request.url.starts_with(&request_url(fixture)),
            "{}: {}",
            fixture.id,
            step.request.url
        );
        assert_eq!(
            step.request.headers["Authorization"], "Bearer {{config.apiKey}}",
            "{} 使用 Bearer Key",
            fixture.id
        );
        assert!(!step.capture.is_empty(), "{} 应捕获指标", fixture.id);

        let card = manifest.card.as_ref().expect("卡片");
        assert_eq!(card.items.len(), 2, "{}", fixture.id);
        assert!(card.items.iter().all(|item| !item.value.trim().is_empty()));

        let types: Vec<TriggerType> = manifest
            .pipeline
            .triggers
            .iter()
            .map(|trigger| trigger.trigger_type)
            .collect();
        assert!(types.contains(&TriggerType::Threshold), "{}", fixture.id);
        assert!(types.contains(&TriggerType::Failure), "{}", fixture.id);
        assert!(types.contains(&TriggerType::Recovered), "{}", fixture.id);
        let threshold_trigger = manifest
            .pipeline
            .triggers
            .iter()
            .find(|trigger| trigger.trigger_type == TriggerType::Threshold)
            .expect("阈值触发器");
        assert_eq!(
            threshold_trigger.dedup_key.as_deref(),
            Some(fixture.dedup_key)
        );
        assert_eq!(threshold_trigger.actions.len(), 1);
        assert!(threshold_trigger.actions[0]
            .open_url
            .as_deref()
            .is_some_and(|url| url.starts_with("https://")));

        // 目录本身就是可安装的插件包，README 随包复制。
        let temp = TempDir::new("official-pack-install");
        let store = PluginStore::new(temp.path().join("plugins"));
        let installed = store
            .install_from_dir(&dir)
            .unwrap_or_else(|error| panic!("{} 应可安装：{error}", fixture.id));
        assert_eq!(installed.id, fixture.id);
        assert_eq!(installed.version, manifest.version);
        assert!(installed.enabled);
        assert!(store.package_dir(fixture.id).join("README.md").is_file());
    }
}

#[test]
fn first_low_poll_is_silent_then_threshold_warns_once() {
    for fixture in &PACKS {
        let (mut engine, transport) = engine_for(
            fixture,
            vec![
                ok(fixture.low_body),
                ok(fixture.low_body),
                ok(fixture.low_body),
            ],
        );

        let report = engine.poll(1_700_000_000);
        assert_eq!(
            report.status,
            PollStatus::Success { baseline: true },
            "{} 首轮成功建立基线",
            fixture.id
        );
        assert!(report.notifications.is_empty(), "{} 首轮静默", fixture.id);
        let card = report.card.expect("基线轮也更新卡片");
        assert_eq!(card.title, fixture.card_title, "{}", fixture.id);
        assert!(!card.items[0].label.trim().is_empty());
        assert_eq!(card.items[0].value, fixture.low_card, "{}", fixture.id);
        assert_eq!(
            card.items[1].value, fixture.threshold_card,
            "{}",
            fixture.id
        );

        let request = &transport.requests()[0];
        assert_eq!(request.method, "GET");
        assert!(
            request.url.starts_with(&request_url(fixture)),
            "{}: {}",
            fixture.id,
            request.url
        );
        assert_eq!(request.headers["Authorization"], "Bearer sk-test");
        assert_eq!(request.timeout.as_secs(), 15);
        if fixture.id == "ai.openai-usage" {
            // poll 时钟 1_700_000_000 - 30 天。
            assert!(
                request.url.contains("start_time=1697408000"),
                "{}",
                request.url
            );
            assert!(request.url.contains("bucket_width=1d"));
            assert!(request.url.contains("limit=31"));
        }

        let report = engine.poll(1_700_003_600);
        assert_eq!(report.notifications.len(), 1, "{} 阈值提醒一次", fixture.id);
        let notification = &report.notifications[0];
        assert_eq!(notification.source, fixture.id);
        assert_eq!(notification.severity, Severity::Warning);
        assert_eq!(notification.title, fixture.warn_title);
        assert_eq!(notification.dedup_key.as_deref(), Some(fixture.dedup_key));
        assert!(
            notification.body.contains(fixture.low_card),
            "{}: {}",
            fixture.id,
            notification.body
        );
        assert_eq!(notification.actions.len(), 1, "{}", fixture.id);
        assert!(notification.actions[0].url.starts_with("https://"));

        let report = engine.poll(1_700_007_200);
        assert!(
            report.notifications.is_empty(),
            "{} 条件持续期间不重复提醒",
            fixture.id
        );
    }
}

#[test]
fn unauthorized_round_fails_once_and_recovers_once() {
    for fixture in &PACKS {
        let unauthorized = Ok(response(401, r#"{"error":{"message":"invalid api key"}}"#));
        let (mut engine, _) = engine_for(
            fixture,
            vec![
                unauthorized.clone(),
                unauthorized,
                ok(fixture.healthy_body),
                ok(fixture.healthy_body),
            ],
        );

        let report = engine.poll(0);
        assert!(report.is_failure(), "{} 401 应失败", fixture.id);
        assert_eq!(report.notifications.len(), 1, "{} 失败提醒一次", fixture.id);
        let notification = &report.notifications[0];
        assert_eq!(notification.severity, Severity::Warning);
        assert!(
            notification.title.contains("查询失败"),
            "{}: {}",
            fixture.id,
            notification.title
        );
        assert!(
            notification.body.contains("HTTP 401"),
            "{}: {}",
            fixture.id,
            notification.body
        );
        assert!(report.card.is_none(), "失败轮不更新卡片");

        let report = engine.poll(60);
        assert!(
            report.notifications.is_empty(),
            "{} 同一失败状态只提醒一次",
            fixture.id
        );

        let report = engine.poll(120);
        assert_eq!(
            report.status,
            PollStatus::Success { baseline: true },
            "{} 恢复后重新建立基线",
            fixture.id
        );
        assert_eq!(report.notifications.len(), 1, "{} 恢复提醒一次", fixture.id);
        assert_eq!(report.notifications[0].severity, Severity::Reminder);
        assert!(report.notifications[0].title.contains("恢复"));
        let card = report.card.expect("恢复轮更新卡片");
        assert_eq!(card.title, fixture.card_title, "{}", fixture.id);
        assert_eq!(card.items[0].value, fixture.healthy_card, "{}", fixture.id);

        let report = engine.poll(180);
        assert!(
            report.notifications.is_empty(),
            "{} 恢复只提醒一次",
            fixture.id
        );
    }
}

#[test]
fn healthy_responses_render_cards_without_alerts() {
    for fixture in &PACKS {
        let (mut engine, _) = engine_for(
            fixture,
            vec![ok(fixture.healthy_body), ok(fixture.healthy_body)],
        );
        let report = engine.poll(0);
        assert!(report.notifications.is_empty(), "{}", fixture.id);
        let card = report.card.expect("卡片");
        assert_eq!(card.title, fixture.card_title, "{}", fixture.id);
        assert_eq!(card.items[0].value, fixture.healthy_card, "{}", fixture.id);
        assert_eq!(
            card.items[1].value, fixture.threshold_card,
            "{}",
            fixture.id
        );
        let report = engine.poll(3600);
        assert!(
            report.notifications.is_empty(),
            "{} 正常值不应提醒",
            fixture.id
        );
    }
}

#[test]
fn threshold_rearms_with_a_stable_dedup_key() {
    // 条件解除后重新武装；提醒键保持不变，宿主 30 分钟冷却才能跨轮抑制。
    for fixture in &PACKS {
        let (mut engine, _) = engine_for(
            fixture,
            vec![
                ok(fixture.low_body),
                ok(fixture.low_body),
                ok(fixture.healthy_body),
                ok(fixture.low_body),
                ok(fixture.low_body),
            ],
        );
        assert!(engine.poll(0).notifications.is_empty(), "基线");
        let first = engine.poll(60).notifications;
        assert_eq!(first.len(), 1, "{}", fixture.id);
        assert!(engine.poll(120).notifications.is_empty(), "条件解除");
        let second = engine.poll(180).notifications;
        assert_eq!(second.len(), 1, "{} 重新武装", fixture.id);
        assert_eq!(second[0].dedup_key, first[0].dedup_key);
        assert!(engine.poll(240).notifications.is_empty(), "再次抑制");
    }
}

#[test]
fn network_failure_is_reported_with_reason() {
    let fixture = &PACKS[0];
    let (mut engine, _) = engine_for(
        fixture,
        vec![
            Err(HttpError::Transport("connection refused".to_owned())),
            ok(fixture.healthy_body),
        ],
    );
    let report = engine.poll(0);
    assert!(report.is_failure());
    assert_eq!(report.notifications.len(), 1);
    assert!(report.notifications[0].body.contains("HTTP 请求失败"));
    let report = engine.poll(60);
    assert_eq!(report.notifications.len(), 1);
    assert!(report.notifications[0].title.contains("恢复"));
    assert_eq!(
        report.card.expect("卡片").items[0].value,
        fixture.healthy_card
    );
}

#[test]
fn openai_zero_spend_sums_to_zero_without_alerting() {
    let fixture = PACKS
        .iter()
        .find(|fixture| fixture.id == "ai.openai-usage")
        .expect("OpenAI 包");
    let empty = r#"{"object":"page","data":[],"has_more":false,"next_page":null}"#;
    let (mut engine, _) = engine_for(fixture, vec![ok(empty), ok(empty)]);
    let report = engine.poll(0);
    assert!(report.notifications.is_empty());
    assert_eq!(report.card.expect("卡片").items[0].value, "$0");
    let report = engine.poll(3600);
    assert!(
        report.notifications.is_empty(),
        "0 花费不应超过阈值：{report:?}"
    );
}

#[test]
fn captured_values_are_strings_for_threshold_parsing() {
    // 防止 manifest 误把数值字段写成非 JSONPath/非数字，导致阈值被静默跳过。
    for fixture in &PACKS {
        let manifest = manifest_for(fixture);
        for path in manifest.pipeline.steps[0].capture.values() {
            assert!(
                path.starts_with('$') || path.starts_with("sum:$"),
                "{}: {path}",
                fixture.id
            );
        }
        let trigger = manifest
            .pipeline
            .triggers
            .iter()
            .find(|trigger| trigger.trigger_type == TriggerType::Threshold)
            .expect("阈值触发器");
        let op = trigger.op.expect("阈值触发器需要 op");
        let expected_op = match fixture.id {
            "ai.openrouter-usage" | "ai.openai-usage" => super::manifest::CompareOp::Gt,
            _ => super::manifest::CompareOp::Lt,
        };
        assert_eq!(op, expected_op, "{} 的阈值方向", fixture.id);
    }
}

#[test]
fn openai_manifest_uses_sum_capture_and_time_window() {
    let manifest =
        Manifest::from_package_dir(&official_root().join("ai.openai-usage")).expect("manifest");
    let url = &manifest.pipeline.steps[0].request.url;
    assert!(url.contains("start_time={{now-30d}}"), "{url}");
    assert!(url.contains("bucket_width=1d"));
    assert!(url.contains("limit=31"));
    assert_eq!(
        manifest.pipeline.steps[0].capture["spend"],
        "sum:$.data[*].results[*].amount.value"
    );
    let card = manifest.card.expect("卡片");
    assert!(card.items[0].value.contains("{{spend}}"));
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
fn config_values_are_only_key_and_threshold() {
    // 与 issue 验收对齐：五包表单只要求 Key/阈值，不额外暴露主机、用户名等字段。
    for fixture in &PACKS {
        let manifest = manifest_for(fixture);
        let keys: Vec<&str> = manifest
            .config
            .fields
            .iter()
            .map(|field| field.key.as_str())
            .collect();
        assert_eq!(keys, ["apiKey", "threshold"], "{}", fixture.id);
        let values: BTreeMap<String, Value> = manifest.config.defaults();
        assert_eq!(values.len(), 2);
        assert_eq!(values["threshold"], json!(fixture.threshold));
        assert_eq!(values["apiKey"], json!(""));
    }
}
