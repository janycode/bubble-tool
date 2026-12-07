//! 「预览卡片」页：逐卡控制预览面板显示（只影响展示，不影响采集与提醒）。

use std::collections::BTreeMap;

use eframe::egui;

use crate::i18n::t;
use crate::ui::settings::widgets;
use crate::ui::settings::{SettingsAction, SettingsView};

pub(crate) fn body(ui: &mut egui::Ui, view: &SettingsView<'_>) -> Option<SettingsAction> {
    let mut action = None;
    let settings = view.settings;

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            widgets::card(ui, |ui| {
                widgets::section(ui, t("settings.preview_cards"));
                widgets::hint(ui, t("settings.preview_cards.hint"));
                let rows = preview_card_rows(view);
                let mut effective =
                    effective_preview_visibility(settings.preview_card_visibility.as_ref(), &rows);
                let mut changed = false;
                for (id, label) in &rows {
                    let mut visible = effective.get(id).copied().unwrap_or(false);
                    widgets::row(ui, label, "", |ui| {
                        if widgets::switch(ui, &mut visible).changed() {
                            effective.insert(id.clone(), visible);
                            changed = true;
                        }
                    });
                }
                if changed {
                    action = Some(SettingsAction::SetPreviewCardVisibility(effective));
                }
            });
        });

    action
}

/// 可管理的预览卡片：内建性能/电量 + 已安装且有 manifest 的插件（key 用稳定 id）。
fn preview_card_rows(view: &SettingsView<'_>) -> Vec<(String, String)> {
    let mut rows = vec![
        (
            "performance".to_owned(),
            t("settings.preview_cards.performance").to_owned(),
        ),
        (
            "battery".to_owned(),
            t("settings.preview_cards.battery").to_owned(),
        ),
    ];
    for summary in view.plugins.summaries {
        if summary.manifest.is_some() {
            rows.push((summary.id.clone(), summary.name().to_owned()));
        }
    }
    rows
}

/// 把「旧配置全部可见 / 显式配置缺省隐藏」展开为逐卡状态，供开关与落盘使用。
fn effective_preview_visibility(
    visibility: Option<&BTreeMap<String, bool>>,
    rows: &[(String, String)],
) -> BTreeMap<String, bool> {
    rows.iter()
        .map(|(id, _)| {
            let visible = visibility.is_none_or(|cards| cards.get(id).copied().unwrap_or(false));
            (id.clone(), visible)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows() -> Vec<(String, String)> {
        vec![
            ("performance".to_owned(), "性能".to_owned()),
            ("battery".to_owned(), "电量".to_owned()),
        ]
    }

    #[test]
    fn legacy_visibility_expands_to_every_card_visible() {
        let effective = effective_preview_visibility(None, &rows());
        assert_eq!(
            effective,
            BTreeMap::from([
                ("performance".to_owned(), true),
                ("battery".to_owned(), true),
            ]),
            "旧配置缺字段时逐卡开关应全部显示为开"
        );
    }

    #[test]
    fn explicit_visibility_defaults_missing_cards_to_hidden_and_toggles_independently() {
        let explicit = BTreeMap::from([("performance".to_owned(), true)]);
        let mut effective = effective_preview_visibility(Some(&explicit), &rows());
        assert!(effective["performance"]);
        assert!(!effective["battery"], "显式配置未登记的卡片默认隐藏");

        effective.insert("battery".to_owned(), true);
        assert!(effective["performance"]);
        assert!(effective["battery"]);
    }
}
