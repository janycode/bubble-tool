//! 官方天气包夹具测试：加载仓库内真实 manifest，用假 HTTP 驱动声明式引擎。
//!
//! 覆盖 Open-Meteo / 和风天气 × 手动城市 / 自动定位四种包的结构、安装与配置，
//! 以及基线静默、变化/阈值/预警边沿、失败退避与恢复。不访问真实网络。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{json, Value};

use crate::core::notify::{Notification, Severity};
use crate::core::plugins::card::Tone;
use crate::core::plugins::config::ConfigRepository;
use crate::core::plugins::engine::{PluginEngine, PluginState, PollStatus};
use crate::core::plugins::http::tests::{response, FakeTransport};
use crate::core::plugins::http::{HttpError, HttpResponse};
use crate::core::plugins::install::PluginStore;
use crate::core::plugins::manifest::{ConfigFieldType, Manifest, PluginKind, TriggerType};
use crate::test_support::TempDir;
use crate::ui::plugin_form::FormDraft;

const WEATHER_DIR: &str = "plugins/official/weather";
const INTERVAL_SECS: u64 = 900;
const FAILURE_RETRY_SECS: u64 = 600;

struct PackageSpec {
    dir: &'static str,
    id: &'static str,
    hosts: &'static [&'static str],
    has_city: bool,
    has_key: bool,
    has_warning: bool,
    has_high_low: bool,
}

const PACKAGES: &[PackageSpec] = &[
    PackageSpec {
        dir: "open-meteo",
        id: "official.weather-open-meteo",
        hosts: &["geocoding-api.open-meteo.com", "api.open-meteo.com"],
        has_city: true,
        has_key: false,
        has_warning: false,
        has_high_low: true,
    },
    PackageSpec {
        dir: "open-meteo-auto",
        id: "official.weather-open-meteo-auto",
        hosts: &["ipwho.is", "api.open-meteo.com"],
        has_city: false,
        has_key: false,
        has_warning: false,
        has_high_low: true,
    },
    PackageSpec {
        dir: "qweather",
        id: "official.weather-qweather",
        hosts: &["geoapi.qweather.com", "devapi.qweather.com"],
        has_city: true,
        has_key: true,
        has_warning: true,
        has_high_low: false,
    },
    PackageSpec {
        dir: "qweather-auto",
        id: "official.weather-qweather-auto",
        hosts: &["ipwho.is", "devapi.qweather.com"],
        has_city: false,
        has_key: true,
        has_warning: true,
        has_high_low: false,
    },
];

fn weather_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(WEATHER_DIR)
}

fn source_dir(name: &str) -> PathBuf {
    weather_dir().join(name)
}

fn load_package(name: &str) -> Manifest {
    Manifest::from_package_dir(&source_dir(name))
        .unwrap_or_else(|error| panic!("加载 {name} manifest 失败：{error}"))
}

fn config_values(pairs: &[(&str, Value)]) -> BTreeMap<String, Value> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_owned(), value.clone()))
        .collect()
}

fn engine(
    manifest: Manifest,
    values: &[(&str, Value)],
    responses: Vec<Result<HttpResponse, HttpError>>,
) -> (PluginEngine, Arc<FakeTransport>) {
    let transport = Arc::new(FakeTransport::new(responses));
    let engine = PluginEngine::new(
        manifest,
        &config_values(values),
        PluginState::default(),
        transport.clone(),
    )
    .expect("创建天气插件引擎");
    (engine, transport)
}

fn titles(notifications: &[Notification]) -> Vec<&str> {
    notifications
        .iter()
        .map(|notification| notification.title.as_str())
        .collect()
}

fn find<'a>(notifications: &'a [Notification], title: &str) -> &'a Notification {
    notifications
        .iter()
        .find(|notification| notification.title == title)
        .unwrap_or_else(|| panic!("未找到通知「{title}」，实际：{:?}", titles(notifications)))
}

fn geocoding_body() -> &'static str {
    r#"{"results":[{"name":"杭州","latitude":30.2741,"longitude":120.1551,"country":"中国"}]}"#
}

fn ip_body() -> &'static str {
    r#"{"success":true,"city":"广州","latitude":30.2741,"longitude":120.1551}"#
}

fn ip_failure_body() -> &'static str {
    r#"{"success":false,"message":"Reserved range"}"#
}

fn open_meteo_body(temp: i64, weather: i64, high: i64, low: i64) -> String {
    format!(
        r#"{{"current":{{"temperature_2m":{temp},"weather_code":{weather}}},
            "daily":{{"temperature_2m_max":[{high}],"temperature_2m_min":[{low}]}}}}"#
    )
}

fn qweather_geo_body() -> &'static str {
    r#"{"code":"200","location":[{"name":"杭州","id":"101210101","lat":"30.29","lon":"120.16"}]}"#
}

fn qweather_now_body(temp: &str, text: &str) -> String {
    format!(r#"{{"code":"200","now":{{"temp":"{temp}","text":"{text}","icon":"100"}}}}"#)
}

fn qweather_warning_body(warnings: &str) -> String {
    if warnings.is_empty() {
        r#"{"code":"200"}"#.to_owned()
    } else {
        format!(r#"{{"code":"200","warning":[{warnings}]}}"#)
    }
}

fn warning_json(id: &str, title: &str, type_name: &str) -> String {
    format!(
        r#"{{"id":"{id}","title":"{title}","typeName":"{type_name}",
            "severity":"Moderate","status":"active","text":"{title}正文"}}"#
    )
}

#[test]
fn repository_packages_expose_complete_manifests() {
    for spec in PACKAGES {
        let manifest = load_package(spec.dir);
        assert_eq!(manifest.id, spec.id, "{}", spec.dir);
        assert_eq!(manifest.kind, PluginKind::Declarative);
        assert_eq!(manifest.api_version, 1);
        assert_eq!(manifest.interval, INTERVAL_SECS);
        assert_eq!(manifest.effective_interval(), INTERVAL_SECS);
        assert_eq!(manifest.version, "1.0.0");
        assert_eq!(manifest.min_app_version.as_deref(), Some("0.1.0"));

        assert_eq!(
            manifest.permissions.http.effective_methods(),
            vec!["GET".to_owned()],
            "{} 只应声明 GET",
            spec.dir
        );
        let hosts: Vec<&str> = manifest
            .permissions
            .http
            .hosts
            .iter()
            .map(String::as_str)
            .collect();
        assert_eq!(hosts, spec.hosts, "{} 主机白名单", spec.dir);

        let source = manifest
            .config
            .field("dataSource")
            .unwrap_or_else(|| panic!("{} 缺少 dataSource", spec.dir));
        assert_eq!(source.field_type, ConfigFieldType::Select);
        assert_eq!(source.options.len(), 1, "数据源由包固定");
        assert_eq!(manifest.config.field("city").is_some(), spec.has_city);
        assert_eq!(manifest.config.field("apiKey").is_some(), spec.has_key);
        assert_eq!(
            manifest.config.password_keys().len(),
            usize::from(spec.has_key)
        );
        assert_eq!(
            manifest.config.field("tempHigh").unwrap().default,
            Some(json!(35))
        );
        assert_eq!(
            manifest.config.field("tempLow").unwrap().default,
            Some(json!(-10))
        );

        let card = manifest.card.as_ref().expect("卡片");
        assert_eq!(card.title.as_deref(), Some("天气 · {{config.dataSource}}"));
        let labels: Vec<&str> = card.items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(labels[0], "位置");
        assert!(labels.contains(&"天气"));
        assert!(labels.contains(&"温度"));
        assert_eq!(labels.contains(&"今日"), spec.has_high_low, "{}", spec.dir);
        assert_eq!(labels.contains(&"预警"), spec.has_warning, "{}", spec.dir);

        let types: Vec<TriggerType> = manifest
            .pipeline
            .triggers
            .iter()
            .map(|trigger| trigger.trigger_type)
            .collect();
        assert!(types.contains(&TriggerType::Changed), "{}", spec.dir);
        assert!(types.contains(&TriggerType::Threshold), "{}", spec.dir);
        assert!(types.contains(&TriggerType::Failure), "{}", spec.dir);
        assert!(types.contains(&TriggerType::Recovered), "{}", spec.dir);
        assert_eq!(
            types.contains(&TriggerType::Edge),
            spec.has_warning,
            "{}",
            spec.dir
        );
        if spec.has_warning {
            let entities = manifest.pipeline.entities.as_ref().expect("entities");
            assert_eq!(entities.path, "$.warning[*]");
            assert_eq!(entities.key, "{{id}}");
        }
        assert!(manifest.pipeline.steps.len() <= 3, "引擎上限 3 步");

        // 自动定位只允许 HTTPS：包内 manifest 不得出现明文 HTTP。
        let raw = std::fs::read_to_string(source_dir(spec.dir).join("manifest.json"))
            .expect("读取 manifest");
        assert!(!raw.contains("http://"), "{} 不应出现明文 HTTP", spec.dir);
        assert!(raw.contains("https://"), "{} 应使用 HTTPS", spec.dir);

        let readme = std::fs::read_to_string(source_dir(spec.dir).join("README.md"))
            .unwrap_or_else(|error| panic!("{} 缺少 README：{error}", spec.dir));
        assert!(readme.contains(spec.id));
    }

    let shared = std::fs::read_to_string(weather_dir().join("README.md")).expect("共享 README");
    for needle in ["Open-Meteo", "和风天气", "900", "ipwho.is", "https"] {
        assert!(shared.contains(needle), "共享 README 缺少「{needle}」");
    }
}

#[test]
fn repository_packages_install_and_persist_config() {
    let dir = TempDir::new("official-weather-install");
    let store = PluginStore::new(dir.path().join("plugins"));
    let repo = ConfigRepository::new(dir.path().join("secrets.bin"));

    for spec in PACKAGES {
        let installed = store
            .install_from_dir(&source_dir(spec.dir))
            .unwrap_or_else(|error| panic!("安装 {} 失败：{error}", spec.dir));
        assert_eq!(installed.id, spec.id);
        assert_eq!(installed.version, "1.0.0");
        assert!(installed.enabled);
        assert!(store.package_dir(spec.id).join("manifest.json").is_file());
        assert!(store.package_dir(spec.id).join("README.md").is_file());

        let manifest = store.load_manifest(spec.id).expect("安装后加载 manifest");
        assert_eq!(manifest.id, spec.id);

        let source = manifest.config.field("dataSource").expect("dataSource");
        let mut values = BTreeMap::new();
        values.insert("dataSource".to_owned(), source.default_value());
        values.insert("tempHigh".to_owned(), json!(30));
        values.insert("tempLow".to_owned(), json!(-5));
        if spec.has_city {
            values.insert("city".to_owned(), json!("Hangzhou"));
        }
        if spec.has_key {
            values.insert("apiKey".to_owned(), json!("test-key"));
        }
        repo.save_for(&store, &manifest, &values)
            .unwrap_or_else(|error| panic!("保存 {} 配置失败：{error}", spec.dir));

        let loaded = repo.load_for(&store, &manifest);
        assert_eq!(loaded.values["tempHigh"], json!(30));
        assert_eq!(loaded.values["tempLow"], json!(-5));
        if spec.has_city {
            assert_eq!(loaded.values["city"], json!("Hangzhou"));
        }
        if spec.has_key {
            assert_eq!(loaded.resolved["apiKey"], json!("test-key"));
            assert!(loaded.secret_present.contains("apiKey"));
            assert!(
                !loaded.values.contains_key("apiKey"),
                "密钥不落 config.json"
            );
        }
    }

    let registry = store.load_registry().expect("注册表");
    assert_eq!(registry.plugins.len(), PACKAGES.len());
}

#[test]
fn open_meteo_city_baseline_change_threshold_and_rearm() {
    let (mut engine, transport) = engine(
        load_package("open-meteo"),
        &[
            ("city", json!("Hangzhou")),
            ("tempHigh", json!(30)),
            ("tempLow", json!(0)),
        ],
        vec![
            Ok(response(200, geocoding_body())),
            Ok(response(200, &open_meteo_body(31, 1, 33, 22))),
            // 第二轮：温度仍高、天气不变 → 高温只提醒一次。
            Ok(response(200, geocoding_body())),
            Ok(response(200, &open_meteo_body(31, 1, 33, 22))),
            // 第三轮：回到阈值内、天气变化 → 只提醒天气变化。
            Ok(response(200, geocoding_body())),
            Ok(response(200, &open_meteo_body(29, 61, 30, 20))),
            // 第四轮：再次越界 → 重新武装后再次提醒一次。
            Ok(response(200, geocoding_body())),
            Ok(response(200, &open_meteo_body(31, 61, 33, 22))),
            // 第五轮：条件持续、天气不变 → 不重复提醒。
            Ok(response(200, geocoding_body())),
            Ok(response(200, &open_meteo_body(31, 61, 33, 22))),
        ],
    );

    let report = engine.poll(0);
    assert_eq!(report.status, PollStatus::Success { baseline: true });
    assert!(report.notifications.is_empty(), "首轮必须基线静默");
    let card = report.card.as_ref().expect("首轮卡片");
    assert_eq!(card.title, "天气 · Open-Meteo");
    assert_eq!(card.status, Tone::Neutral);
    assert_eq!(card.items[0].value, "杭州");
    assert_eq!(card.items[1].value, "WMO 1");
    assert_eq!(card.items[2].value, "31 °C");
    assert_eq!(card.items[3].value, "22 ~ 33 °C");
    let requests = transport.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[0].url,
        "https://geocoding-api.open-meteo.com/v1/search?name=Hangzhou&count=1&language=zh&format=json"
    );
    assert_eq!(
        requests[1].url,
        "https://api.open-meteo.com/v1/forecast?latitude=30.2741&longitude=120.1551\
         &current=temperature_2m,weather_code&hourly=temperature_2m,weather_code\
         &daily=temperature_2m_max,temperature_2m_min&timezone=auto&forecast_days=1"
    );

    let report = engine.poll(900);
    assert_eq!(report.status, PollStatus::Success { baseline: false });
    assert_eq!(titles(&report.notifications), vec!["高温提醒 · 杭州"]);
    let high = find(&report.notifications, "高温提醒 · 杭州");
    assert_eq!(high.severity, Severity::Warning);
    assert!(high.body.contains("31 °C"));
    assert!(high.body.contains("30 °C"));
    assert_eq!(high.dedup_key.as_deref(), Some("temp-high"));
    assert_eq!(report.next_delay_secs, INTERVAL_SECS);

    let report = engine.poll(1800);
    assert_eq!(
        titles(&report.notifications),
        vec!["天气变化 · 杭州"],
        "温度回到阈值内不提醒，天气变化提醒一次"
    );
    let changed = find(&report.notifications, "天气变化 · 杭州");
    assert_eq!(changed.severity, Severity::Reminder);
    assert!(changed.body.contains("WMO 天气码变为 61"));

    let report = engine.poll(2700);
    assert_eq!(
        titles(&report.notifications),
        vec!["高温提醒 · 杭州"],
        "条件解除后再次越界应重新提醒"
    );
    assert!(engine.poll(3600).notifications.is_empty());
}

#[test]
fn weather_package_schema_renders_complete_form_draft() {
    for spec in PACKAGES {
        let manifest = load_package(spec.dir);
        let draft = FormDraft::from_loaded(&manifest.config, &BTreeMap::new(), &BTreeSet::new());
        assert_eq!(draft.text("tempHigh"), "35", "{}", spec.dir);
        assert_eq!(draft.text("tempLow"), "-10", "{}", spec.dir);
        assert_eq!(
            draft.text("dataSource"),
            if spec.has_key {
                "和风天气"
            } else {
                "Open-Meteo"
            },
            "{}",
            spec.dir
        );

        if spec.has_city {
            assert_eq!(draft.text("city"), "", "{} 城市默认空", spec.dir);
            let errors = draft
                .validate(&manifest.config)
                .expect_err("手动城市版未填城市不能保存");
            assert!(
                errors.iter().any(|error| error.contains("城市")),
                "{}: {errors:?}",
                spec.dir
            );
        }
        if spec.has_key {
            assert_eq!(draft.text("apiKey"), "", "{} 密钥不预填", spec.dir);
            assert!(!draft.secret_is_set("apiKey"));
            let errors = draft
                .validate(&manifest.config)
                .expect_err("未填 Key 不能保存");
            assert!(
                errors.iter().any(|error| error.contains("API Key")),
                "{}: {errors:?}",
                spec.dir
            );
        }
        if !spec.has_city && !spec.has_key {
            draft
                .validate(&manifest.config)
                .expect("自动定位免 Key 版默认值应可直接保存");
        }

        let mut filled = draft;
        if spec.has_city {
            filled.set_value("city", json!("Hangzhou"));
        }
        if spec.has_key {
            filled.set_secret("apiKey", "test-key");
        }
        filled
            .validate(&manifest.config)
            .unwrap_or_else(|errors| panic!("{} 填好必填项后仍不能保存：{errors:?}", spec.dir));
    }
}

#[test]
fn open_meteo_city_geocoding_miss_fails_the_round() {
    let (mut engine, _) = engine(
        load_package("open-meteo"),
        &[
            ("city", json!("Nowhere")),
            ("tempHigh", json!(40)),
            ("tempLow", json!(-20)),
        ],
        vec![
            // 地理编码无结果：没有 results，经纬度捕获为空。
            Ok(response(200, r#"{"generationtime_ms":0.1}"#)),
            // 天气请求因经纬度为空返回 400。
            Ok(response(400, "latitude is required")),
            // 同一失败状态再次失败：不重复提醒。
            Ok(response(200, r#"{"generationtime_ms":0.1}"#)),
            Ok(response(400, "latitude is required")),
        ],
    );

    let report = engine.poll(0);
    assert!(report.is_failure());
    assert_eq!(report.next_delay_secs, FAILURE_RETRY_SECS);
    assert_eq!(titles(&report.notifications), vec!["天气采集失败"]);
    assert!(find(&report.notifications, "天气采集失败")
        .body
        .contains("第 2 步返回 HTTP 400"));
    assert_eq!(engine.state().consecutive_failures, 1);

    let report = engine.poll(600);
    assert!(report.is_failure());
    assert!(report.notifications.is_empty(), "同一失败状态只提醒一次");
    assert_eq!(engine.state().consecutive_failures, 2);
}

#[test]
fn open_meteo_auto_location_failure_backoff_and_recovery() {
    let (mut engine, transport) = engine(
        load_package("open-meteo-auto"),
        &[("tempHigh", json!(40)), ("tempLow", json!(-20))],
        vec![
            // 定位失败：ipwho.is 返回 success:false，坐标为空，天气请求返回 400。
            Ok(response(200, ip_failure_body())),
            Ok(response(400, "bad request")),
            // 恢复：首次成功仍建立基线，只发恢复通知。
            Ok(response(200, ip_body())),
            Ok(response(200, &open_meteo_body(20, 2, 25, 15))),
            // 接口失败：天气接口 500。
            Ok(response(200, ip_body())),
            Ok(response(500, "upstream error")),
            Ok(response(200, ip_body())),
            Ok(response(200, &open_meteo_body(20, 2, 25, 15))),
            // 恢复后再成功一轮：不重复提醒。
            Ok(response(200, ip_body())),
            Ok(response(200, &open_meteo_body(20, 2, 25, 15))),
        ],
    );

    let report = engine.poll(0);
    assert!(report.is_failure());
    assert_eq!(report.next_delay_secs, FAILURE_RETRY_SECS);
    assert_eq!(titles(&report.notifications), vec!["天气采集失败"]);
    let failure = find(&report.notifications, "天气采集失败");
    assert_eq!(failure.severity, Severity::Warning);
    assert!(
        failure.body.contains("第 2 步返回 HTTP 400"),
        "{}",
        failure.body
    );
    assert_eq!(engine.state().consecutive_failures, 1);
    let requests = transport.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[0].url,
        "https://ipwho.is/?fields=success,city,latitude,longitude&lang=zh-CN"
    );
    assert!(
        requests[1].url.contains("latitude=&longitude="),
        "定位失败后坐标为空：{}",
        requests[1].url
    );

    let report = engine.poll(600);
    assert_eq!(report.status, PollStatus::Success { baseline: true });
    assert_eq!(titles(&report.notifications), vec!["天气采集恢复"]);
    assert_eq!(report.next_delay_secs, INTERVAL_SECS);
    assert_eq!(report.card.as_ref().unwrap().items[0].value, "广州");
    assert_eq!(engine.state().consecutive_failures, 0);

    let report = engine.poll(1500);
    assert!(report.is_failure());
    assert_eq!(report.next_delay_secs, FAILURE_RETRY_SECS);
    assert_eq!(titles(&report.notifications), vec!["天气采集失败"]);
    assert!(find(&report.notifications, "天气采集失败")
        .body
        .contains("第 2 步返回 HTTP 500"));

    let report = engine.poll(2100);
    assert_eq!(report.status, PollStatus::Success { baseline: false });
    assert_eq!(titles(&report.notifications), vec!["天气采集恢复"]);
    assert!(engine.poll(3000).notifications.is_empty(), "恢复只提醒一次");
}

#[test]
fn qweather_city_warning_edges_change_and_threshold() {
    let warning_one = warning_json("w1", "高温橙色预警", "高温");
    let warning_two = warning_json("w2", "雷电黄色预警", "雷电");
    let (mut engine, transport) = engine(
        load_package("qweather"),
        &[
            ("city", json!("Hangzhou")),
            ("apiKey", json!("test-key")),
            ("tempHigh", json!(30)),
            ("tempLow", json!(0)),
        ],
        vec![
            Ok(response(200, qweather_geo_body())),
            Ok(response(200, &qweather_now_body("31", "晴"))),
            Ok(response(200, &qweather_warning_body(""))),
            Ok(response(200, qweather_geo_body())),
            Ok(response(200, &qweather_now_body("31", "晴"))),
            Ok(response(200, &qweather_warning_body(&warning_one))),
            Ok(response(200, qweather_geo_body())),
            Ok(response(200, &qweather_now_body("28", "多云"))),
            Ok(response(200, &qweather_warning_body(&warning_one))),
            Ok(response(200, qweather_geo_body())),
            Ok(response(200, &qweather_now_body("35", "多云"))),
            Ok(response(
                200,
                &qweather_warning_body(&format!("{warning_one},{warning_two}")),
            )),
            Ok(response(200, qweather_geo_body())),
            Ok(response(200, &qweather_now_body("35", "多云"))),
            Ok(response(200, &qweather_warning_body(&warning_one))),
        ],
    );

    let report = engine.poll(0);
    assert_eq!(report.status, PollStatus::Success { baseline: true });
    assert!(report.notifications.is_empty(), "首轮基线静默");
    let card = report.card.as_ref().expect("卡片");
    assert_eq!(card.title, "天气 · 和风天气");
    assert_eq!(card.items[0].value, "杭州");
    assert_eq!(card.items[1].value, "晴");
    assert_eq!(card.items[2].value, "31 °C");
    assert_eq!(card.items[3].value, "", "无预警时预警项为空");
    let requests = transport.requests();
    assert_eq!(
        requests[0].url,
        "https://geoapi.qweather.com/v2/city/lookup?location=Hangzhou&key=test-key&number=1&lang=zh"
    );
    assert_eq!(
        requests[1].url,
        "https://devapi.qweather.com/v7/weather/now?location=101210101&key=test-key&lang=zh"
    );
    assert_eq!(
        requests[2].url,
        "https://devapi.qweather.com/v7/warning/now?location=101210101&key=test-key&lang=zh"
    );

    let report = engine.poll(900);
    assert_eq!(
        titles(&report.notifications),
        vec!["高温提醒 · 杭州", "气象预警 · 杭州"],
        "温度阈值与新预警各提醒一次"
    );
    let warning = find(&report.notifications, "气象预警 · 杭州");
    assert_eq!(warning.severity, Severity::Warning);
    assert_eq!(warning.body, "高温橙色预警（高温）");
    assert_eq!(warning.dedup_key.as_deref(), Some("qweather-warning:w1"));
    assert_eq!(report.card.as_ref().unwrap().items[3].value, "高温橙色预警");

    let report = engine.poll(1800);
    assert_eq!(
        titles(&report.notifications),
        vec!["天气变化 · 杭州"],
        "预警不变、温度回到阈值内，只提醒天气变化"
    );

    let report = engine.poll(2700);
    assert_eq!(
        titles(&report.notifications),
        vec!["高温提醒 · 杭州", "气象预警 · 杭州"],
        "温度再次越界 + 新预警 w2"
    );
    let warning = find(&report.notifications, "气象预警 · 杭州");
    assert_eq!(warning.body, "雷电黄色预警（雷电）");
    assert_eq!(warning.dedup_key.as_deref(), Some("qweather-warning:w2"));

    let report = engine.poll(3600);
    assert!(
        report.notifications.is_empty(),
        "只做预警出现边沿，w2 消失不提醒"
    );
    assert_eq!(report.card.as_ref().unwrap().items[3].value, "高温橙色预警");
}

#[test]
fn qweather_auto_location_failure_recovery_and_warning() {
    let warning_one = warning_json("w1", "暴雨蓝色预警", "暴雨");
    let (mut engine, transport) = engine(
        load_package("qweather-auto"),
        &[
            ("apiKey", json!("test-key")),
            ("tempHigh", json!(40)),
            ("tempLow", json!(-20)),
        ],
        vec![
            Ok(response(200, ip_body())),
            Ok(response(200, &qweather_now_body("20", "阴"))),
            Ok(response(200, &qweather_warning_body(""))),
            Ok(response(200, ip_body())),
            Ok(response(500, "upstream error")),
            Ok(response(200, ip_body())),
            Ok(response(200, &qweather_now_body("20", "阴"))),
            Ok(response(200, &qweather_warning_body(&warning_one))),
            // 恢复后再成功一轮：预警保持，不重复提醒。
            Ok(response(200, ip_body())),
            Ok(response(200, &qweather_now_body("20", "阴"))),
            Ok(response(200, &qweather_warning_body(&warning_one))),
        ],
    );

    let report = engine.poll(0);
    assert_eq!(report.status, PollStatus::Success { baseline: true });
    assert!(report.notifications.is_empty());
    let card = report.card.as_ref().unwrap();
    assert_eq!(card.items[0].value, "广州");
    assert_eq!(card.items[1].value, "阴");
    assert_eq!(card.items[2].value, "20 °C");
    let requests = transport.requests();
    assert_eq!(
        requests[1].url,
        "https://devapi.qweather.com/v7/weather/now?location=广州&key=test-key&lang=zh"
    );
    assert_eq!(
        requests[2].url,
        "https://devapi.qweather.com/v7/warning/now?location=广州&key=test-key&lang=zh"
    );

    let report = engine.poll(900);
    assert!(report.is_failure(), "和风天气接口 500 应判为失败");
    assert_eq!(report.next_delay_secs, FAILURE_RETRY_SECS);
    assert_eq!(titles(&report.notifications), vec!["天气采集失败"]);
    assert!(find(&report.notifications, "天气采集失败")
        .body
        .contains("第 2 步返回 HTTP 500"));

    let report = engine.poll(1500);
    assert_eq!(report.status, PollStatus::Success { baseline: false });
    assert_eq!(
        titles(&report.notifications),
        vec!["天气采集恢复", "气象预警 · 广州"],
        "恢复与新预警各一次"
    );
    assert_eq!(
        find(&report.notifications, "气象预警 · 广州")
            .dedup_key
            .as_deref(),
        Some("qweather-warning:w1")
    );
    assert!(engine.poll(2400).notifications.is_empty());
}
