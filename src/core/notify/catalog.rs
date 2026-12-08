//! 气泡提醒目录：枚举应用可能产生的全部提醒项。
//!
//! 提醒项（Reminder Kind）是「一类提醒」的稳定标识，供鬼畜模式与提醒免打扰
//! 按类归属。内建提醒项硬编码在此；插件提醒项来自已安装插件摘要。

use crate::core::notify::Severity;
use crate::core::plugins::manifest::{CompareOp, EdgeKind, PluginKind, Trigger, TriggerType};
use crate::core::plugins::runtime::PluginSummary;

/// 展示文案：内建走 i18n key，插件用清单/实例字面的文本。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Label {
    Key(&'static str),
    Text(String),
}

impl Label {
    pub fn text(&self) -> &str {
        match self {
            Label::Key(key) => crate::i18n::t(key),
            Label::Text(text) => text,
        }
    }
}

/// 一条提醒项的展示信息。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReminderDef {
    /// 匹配键：与通知的 `reminder_key()` 对应。
    pub id: String,
    /// 来源分组键。
    pub source: String,
    pub source_label: Label,
    pub name: Label,
    pub scenario: Label,
    /// `None` 表示级别多级或未知（如 QuickJS 插件）。
    pub severity: Option<Severity>,
    /// 是否支持鬼畜模式（按键提示不支持）。
    pub burst_supported: bool,
    /// 是否记入通知历史（按键提示不入历史）。
    pub records_history: bool,
}

/// 内建提醒项。id 复用各自的冷却去重键，保持稳定。
pub fn builtin_reminders() -> Vec<ReminderDef> {
    vec![
        ReminderDef {
            id: "performance.cpu".to_owned(),
            source: "performance".to_owned(),
            source_label: Label::Key("reminder.source.performance"),
            name: Label::Key("notification.performance.cpu.title"),
            scenario: Label::Key("reminder.scenario.threshold_sustained"),
            severity: Some(Severity::Warning),
            burst_supported: true,
            records_history: true,
        },
        ReminderDef {
            id: "performance.memory".to_owned(),
            source: "performance".to_owned(),
            source_label: Label::Key("reminder.source.performance"),
            name: Label::Key("notification.performance.memory.title"),
            scenario: Label::Key("reminder.scenario.threshold_sustained"),
            severity: Some(Severity::Warning),
            burst_supported: true,
            records_history: true,
        },
        ReminderDef {
            id: "performance.disk".to_owned(),
            source: "performance".to_owned(),
            source_label: Label::Key("reminder.source.performance"),
            name: Label::Key("notification.performance.disk.title"),
            scenario: Label::Key("reminder.scenario.disk"),
            severity: Some(Severity::Warning),
            burst_supported: true,
            records_history: true,
        },
        ReminderDef {
            id: "battery.low".to_owned(),
            source: "battery".to_owned(),
            source_label: Label::Key("reminder.source.battery"),
            name: Label::Key("notification.battery.low.title"),
            scenario: Label::Key("reminder.scenario.battery"),
            severity: Some(Severity::Warning),
            burst_supported: true,
            records_history: true,
        },
        ReminderDef {
            id: "battery.critical".to_owned(),
            source: "battery".to_owned(),
            source_label: Label::Key("reminder.source.battery"),
            name: Label::Key("notification.battery.critical.title"),
            scenario: Label::Key("reminder.scenario.battery"),
            severity: Some(Severity::Urgent),
            burst_supported: true,
            records_history: true,
        },
        ReminderDef {
            id: "todo".to_owned(),
            source: "todo".to_owned(),
            source_label: Label::Key("reminder.source.todo"),
            name: Label::Key("reminder.builtin.todo"),
            scenario: Label::Key("reminder.scenario.todo"),
            severity: Some(Severity::Warning),
            burst_supported: true,
            records_history: true,
        },
        ReminderDef {
            id: "app-update".to_owned(),
            source: "app-update".to_owned(),
            source_label: Label::Key("reminder.source.app"),
            name: Label::Key("reminder.builtin.app_update"),
            scenario: Label::Key("reminder.scenario.update"),
            severity: Some(Severity::Reminder),
            burst_supported: true,
            records_history: true,
        },
        keyhint_reminder("keyhint.copy", "reminder.builtin.keyhint.copy"),
        keyhint_reminder("keyhint.save", "reminder.builtin.keyhint.save"),
        keyhint_reminder("keyhint.caps-lock", "reminder.builtin.keyhint.caps_lock"),
        keyhint_reminder("keyhint.insert", "reminder.builtin.keyhint.insert"),
        keyhint_reminder("keyhint.custom", "reminder.builtin.keyhint.custom"),
    ]
}

fn keyhint_reminder(id: &str, name_key: &'static str) -> ReminderDef {
    ReminderDef {
        id: id.to_owned(),
        source: "keyhint".to_owned(),
        source_label: Label::Key("reminder.source.keyhint"),
        name: Label::Key(name_key),
        scenario: Label::Key("reminder.scenario.keyhint"),
        severity: Some(Severity::Reminder),
        burst_supported: false,
        records_history: false,
    }
}

/// 从已安装插件摘要枚举提醒项。
///
/// - 声明式：每个 trigger 一项，id 为 `<实例 id>#<trigger id>`，与实际通知一致。
/// - QuickJS：每个实例一项（id = 实例 id），因为宿主无法静态枚举脚本推送。
pub fn plugin_reminders(summaries: &[PluginSummary]) -> Vec<ReminderDef> {
    let mut reminders = Vec::new();
    for summary in summaries {
        let Some(manifest) = summary.manifest.as_ref() else {
            continue;
        };
        let source_label = Label::Text(summary.name().to_owned());
        match manifest.kind {
            PluginKind::Declarative => {
                for trigger in &manifest.pipeline.triggers {
                    let name = if trigger.title.trim().is_empty() {
                        manifest.name.clone()
                    } else {
                        trigger.title.clone()
                    };
                    reminders.push(ReminderDef {
                        id: format!("{}#{}", summary.id, trigger.id),
                        source: summary.id.clone(),
                        source_label: source_label.clone(),
                        name: Label::Text(name),
                        scenario: Label::Text(trigger_scenario(trigger)),
                        severity: Some(trigger.severity.into()),
                        burst_supported: true,
                        records_history: true,
                    });
                }
            }
            PluginKind::Quickjs => {
                reminders.push(ReminderDef {
                    id: summary.id.clone(),
                    source: summary.id.clone(),
                    source_label,
                    name: Label::Text(summary.name().to_owned()),
                    scenario: Label::Key("reminder.scenario.plugin"),
                    severity: None,
                    burst_supported: true,
                    records_history: true,
                });
            }
        }
    }
    reminders
}

/// 触发器 → 人类可读的触发场景。
fn trigger_scenario(trigger: &Trigger) -> String {
    match trigger.trigger_type {
        TriggerType::Threshold => {
            let op = trigger.op.map(op_label).unwrap_or_default();
            let threshold = trigger.threshold.clone().unwrap_or_default();
            let sustained = trigger
                .for_seconds
                .map(|seconds| format!("，持续 {seconds} 秒"))
                .unwrap_or_default();
            format!("阈值：{}{}{}", op, threshold, sustained)
        }
        TriggerType::Edge => {
            let direction = match trigger.event {
                Some(EdgeKind::Appeared) => "出现",
                Some(EdgeKind::Disappeared) => "消失",
                None => "边沿",
            };
            format!("边沿：{direction}")
        }
        TriggerType::Changed => "变化：数值改变".to_owned(),
        TriggerType::Failure => "失败：采集失败".to_owned(),
        TriggerType::Recovered => "恢复：采集恢复".to_owned(),
    }
}

fn op_label(op: CompareOp) -> &'static str {
    match op {
        CompareOp::Gt => ">",
        CompareOp::Ge => "≥",
        CompareOp::Lt => "<",
        CompareOp::Le => "≤",
        CompareOp::Eq => "==",
        CompareOp::Ne => "!=",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_ids_are_unique() {
        let reminders = builtin_reminders();
        let mut ids: Vec<_> = reminders
            .iter()
            .map(|reminder| reminder.id.clone())
            .collect();
        ids.sort();
        let len = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), len, "内建提醒项 id 必须唯一");
    }

    #[test]
    fn keyhint_entries_do_not_support_burst_and_skip_history() {
        for reminder in builtin_reminders()
            .into_iter()
            .filter(|reminder| reminder.source == "keyhint")
        {
            assert!(!reminder.burst_supported, "{}", reminder.id);
            assert!(!reminder.records_history, "{}", reminder.id);
        }
    }

    #[test]
    fn trigger_scenario_names_the_type_and_threshold() {
        use crate::core::plugins::manifest::SeverityName;
        let trigger = Trigger {
            id: "low".to_owned(),
            trigger_type: TriggerType::Threshold,
            value: Some("{{balance}}".to_owned()),
            op: Some(CompareOp::Lt),
            threshold: Some("10".to_owned()),
            for_seconds: Some(30),
            event: None,
            severity: SeverityName::Info,
            title: String::new(),
            body: String::new(),
            dedup_key: None,
            r#in: None,
            actions: Vec::new(),
        };
        assert_eq!(trigger_scenario(&trigger), "阈值：<10，持续 30 秒");

        let edge = Trigger {
            trigger_type: TriggerType::Edge,
            event: Some(EdgeKind::Appeared),
            ..trigger
        };
        assert_eq!(trigger_scenario(&edge), "边沿：出现");
    }

    fn summary(id: &str, manifest: crate::core::plugins::manifest::Manifest) -> PluginSummary {
        PluginSummary {
            id: id.to_owned(),
            instance_name: None,
            manifest: Some(manifest),
            enabled: true,
            config: Default::default(),
            secret_present: Default::default(),
            last_error: None,
            last_poll_unix: None,
            config_warning: None,
            load_error: None,
        }
    }

    #[test]
    fn declarative_plugin_yields_one_reminder_per_trigger_matching_notification_ids() {
        let manifest: crate::core::plugins::manifest::Manifest = serde_json::from_str(
            r#"{
                "id":"demo.balance","kind":"declarative","apiVersion":1,
                "name":"余额演示","version":"1.0.0","interval":5,
                "pipeline":{"triggers":[
                    {"id":"low","type":"threshold","value":"{{balance}}","op":"<","threshold":"10","severity":"warn","title":"余额不足"},
                    {"id":"recover","type":"recovered","severity":"info","title":"余额恢复"}
                ]}
            }"#,
        )
        .expect("manifest");
        let reminders = plugin_reminders(&[summary("demo.balance", manifest)]);
        let ids: Vec<_> = reminders
            .iter()
            .map(|reminder| reminder.id.as_str())
            .collect();
        assert_eq!(ids, ["demo.balance#low", "demo.balance#recover"]);
        assert_eq!(reminders[0].severity, Some(Severity::Warning));
        assert_eq!(reminders[1].severity, Some(Severity::Reminder));
        assert!(reminders.iter().all(|reminder| reminder.burst_supported));
    }

    #[test]
    fn quickjs_plugin_is_one_reminder_per_instance() {
        let manifest: crate::core::plugins::manifest::Manifest = serde_json::from_str(
            r#"{"id":"demo.quick","kind":"quickjs","apiVersion":1,"name":"脚本演示","version":"1.0.0","interval":5}"#,
        )
        .expect("manifest");
        let mut instance = summary("demo.quick#1", manifest);
        instance.instance_name = Some("备用实例".to_owned());
        let reminders = plugin_reminders(&[instance]);
        assert_eq!(reminders.len(), 1);
        assert_eq!(reminders[0].id, "demo.quick#1");
        assert_eq!(reminders[0].severity, None, "QuickJS 级别未知");
        assert_eq!(reminders[0].source_label.text(), "备用实例");
    }
}
