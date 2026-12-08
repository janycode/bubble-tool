//! 「托盘监控预览」页：逐卡控制预览面板显示与插件卡默认展开（只影响展示，不影响采集与提醒）。

use std::collections::BTreeMap;

use eframe::egui;
use serde_json::Value;

use crate::core::plugins::config::CARD_EXPANDED_KEY;
use crate::core::plugins::runtime::PluginSummary;
use crate::i18n::t;
use crate::ui::settings::widgets;
use crate::ui::settings::{SettingsAction, SettingsView};

/// 插件行两个开关（可见性 + 默认展开）所需控件区宽度。
const EXPANDABLE_ROW_WIDTH: f32 = 96.0;

pub(crate) fn body(ui: &mut egui::Ui, view: &SettingsView<'_>) -> Option<SettingsAction> {
    let mut action = None;
    let settings = view.settings;

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            widgets::card(ui, |ui| {
                widgets::section(ui, t("settings.preview_cards"));
                widgets::hint(ui, t("settings.preview_cards.hint"));
                let rows = preview_card_rows(view.plugins.summaries);
                let mut effective =
                    effective_preview_visibility(settings.preview_card_visibility.as_ref(), &rows);
                let expanded = effective_card_expanded(view.plugins.summaries, &rows);
                let mut changed = false;
                for row in &rows {
                    let mut visible = effective.get(&row.id).copied().unwrap_or(false);
                    if row.expandable {
                        let mut card_expanded = expanded.get(&row.id).copied().unwrap_or(false);
                        widgets::row_control(ui, &row.label, "", EXPANDABLE_ROW_WIDTH, |ui| {
                            let hint = widgets::palette(ui).hint;
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.label(
                                        egui::RichText::new(t("settings.preview_cards.visible"))
                                            .size(10.5)
                                            .color(hint),
                                    );
                                    if widgets::switch(ui, &mut visible).changed() {
                                        effective.insert(row.id.clone(), visible);
                                        changed = true;
                                    }
                                });
                                ui.add_space(8.0);
                                ui.vertical(|ui| {
                                    ui.label(
                                        egui::RichText::new(t(
                                            "settings.preview_cards.default_expanded",
                                        ))
                                        .size(10.5)
                                        .color(hint),
                                    );
                                    if widgets::switch(ui, &mut card_expanded).changed() {
                                        action = Some(SettingsAction::SetCardExpanded {
                                            id: row.id.clone(),
                                            expanded: card_expanded,
                                        });
                                    }
                                });
                            });
                        });
                    } else {
                        widgets::row(ui, &row.label, "", |ui| {
                            if widgets::switch(ui, &mut visible).changed() {
                                effective.insert(row.id.clone(), visible);
                                changed = true;
                            }
                        });
                    }
                }
                if changed && action.is_none() {
                    action = Some(SettingsAction::SetPreviewCardVisibility(effective));
                }
            });
        });

    action
}

/// 一行可管理的预览卡片：内建性能/电量 + 已安装且有 manifest 的插件（key 用稳定 id）。
struct PreviewCardRow {
    id: String,
    label: String,
    /// 是否提供「默认展开」开关：内建性能/电量只控制可见性。
    expandable: bool,
}

fn preview_card_rows(summaries: &[PluginSummary]) -> Vec<PreviewCardRow> {
    let mut rows = vec![
        PreviewCardRow {
            id: "performance".to_owned(),
            label: t("settings.preview_cards.performance").to_owned(),
            expandable: false,
        },
        PreviewCardRow {
            id: "battery".to_owned(),
            label: t("settings.preview_cards.battery").to_owned(),
            expandable: false,
        },
    ];
    for summary in summaries {
        if summary.manifest.is_some() {
            rows.push(PreviewCardRow {
                id: summary.id.clone(),
                label: summary.name().to_owned(),
                expandable: true,
            });
        }
    }
    rows
}

/// 把「旧配置全部可见 / 显式配置缺省隐藏」展开为逐卡状态，供开关与落盘使用。
fn effective_preview_visibility(
    visibility: Option<&BTreeMap<String, bool>>,
    rows: &[PreviewCardRow],
) -> BTreeMap<String, bool> {
    rows.iter()
        .map(|row| {
            let visible =
                visibility.is_none_or(|cards| cards.get(&row.id).copied().unwrap_or(false));
            (row.id.clone(), visible)
        })
        .collect()
}

/// 插件卡默认展开的初始状态：读取各实例配置的 `cardExpanded`，缺省折叠。
fn effective_card_expanded(
    summaries: &[PluginSummary],
    rows: &[PreviewCardRow],
) -> BTreeMap<String, bool> {
    rows.iter()
        .filter(|row| row.expandable)
        .map(|row| {
            let expanded = summaries
                .iter()
                .find(|summary| summary.id == row.id)
                .and_then(|summary| summary.config.get(CARD_EXPANDED_KEY))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            (row.id.clone(), expanded)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::plugins::manifest::Manifest;
    use crate::core::plugins::runtime::PluginSummary;
    use std::collections::BTreeSet;

    fn manifest(id: &str) -> Manifest {
        Manifest::from_json(
            format!(
                r#"{{"id":"{id}","kind":"declarative","apiVersion":1,"name":"{id}",
                   "config":{{"fields":[]}},"pipeline":{{"steps":[]}}}}"#
            )
            .as_bytes(),
        )
        .expect("manifest")
    }

    fn summary(
        id: &str,
        manifest: Option<Manifest>,
        config: BTreeMap<String, Value>,
    ) -> PluginSummary {
        PluginSummary {
            id: id.to_owned(),
            instance_name: None,
            manifest,
            enabled: true,
            config,
            secret_present: BTreeSet::new(),
            last_error: None,
            last_poll_unix: None,
            config_warning: None,
            load_error: None,
        }
    }

    fn summaries() -> Vec<PluginSummary> {
        vec![
            summary("demo.ui", Some(manifest("demo.ui")), BTreeMap::new()),
            summary("demo.broken", None, BTreeMap::new()),
        ]
    }

    #[test]
    fn legacy_visibility_expands_to_every_card_visible() {
        let rows = preview_card_rows(&summaries());
        let effective = effective_preview_visibility(None, &rows);
        assert_eq!(
            effective,
            BTreeMap::from([
                ("performance".to_owned(), true),
                ("battery".to_owned(), true),
                ("demo.ui".to_owned(), true),
            ]),
            "旧配置缺字段时逐卡开关应全部显示为开"
        );
    }

    #[test]
    fn explicit_visibility_defaults_missing_cards_to_hidden_and_toggles_independently() {
        let rows = preview_card_rows(&summaries());
        let explicit = BTreeMap::from([("performance".to_owned(), true)]);
        let mut effective = effective_preview_visibility(Some(&explicit), &rows);
        assert!(effective["performance"]);
        assert!(!effective["battery"], "显式配置未登记的卡片默认隐藏");
        assert!(!effective["demo.ui"]);

        effective.insert("battery".to_owned(), true);
        assert!(effective["performance"]);
        assert!(effective["battery"]);
    }

    #[test]
    fn built_in_cards_are_visibility_only_and_plugins_are_expandable() {
        let rows = preview_card_rows(&summaries());
        let row = |id: &str| {
            rows.iter()
                .find(|row| row.id == id)
                .unwrap_or_else(|| panic!("缺少卡片行 {id}"))
        };
        assert!(!row("performance").expandable, "内建性能卡只显示可见性");
        assert!(!row("battery").expandable, "内建电量卡只显示可见性");
        assert!(row("demo.ui").expandable, "插件卡片提供默认展开开关");
        assert!(
            !rows.iter().any(|row| row.id == "demo.broken"),
            "无 manifest 的插件不显示"
        );
    }

    #[test]
    fn card_expanded_reads_plugin_instance_config_defaulting_to_collapsed() {
        let mut config = BTreeMap::new();
        config.insert(CARD_EXPANDED_KEY.to_owned(), Value::Bool(true));
        let expanded_summaries = vec![summary("demo.ui", Some(manifest("demo.ui")), config)];
        let rows = preview_card_rows(&expanded_summaries);
        let expanded = effective_card_expanded(&expanded_summaries, &rows);
        assert!(expanded["demo.ui"], "读取实例配置的 cardExpanded");

        let collapsed_summaries = vec![summary(
            "demo.ui",
            Some(manifest("demo.ui")),
            BTreeMap::new(),
        )];
        let rows = preview_card_rows(&collapsed_summaries);
        let expanded = effective_card_expanded(&collapsed_summaries, &rows);
        assert!(!expanded["demo.ui"], "缺省折叠");
    }
}
