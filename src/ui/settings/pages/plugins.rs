//! 「插件」页：已安装列表、启停、按 configSchema 渲染配置表单与最近错误。

use eframe::egui::{self, RichText};
use serde_json::Value;

use crate::core::history;
use crate::core::plugins::manifest::{ConfigField, ConfigFieldType};
use crate::core::plugins::runtime::PluginSummary;
use crate::i18n::t;
use crate::ui::plugin_form::FormDraft;
use crate::ui::settings::widgets::{self, ChipTone};
use crate::ui::settings::{SettingsAction, SettingsView};

pub(crate) fn body(ui: &mut egui::Ui, view: &mut SettingsView<'_>) -> Option<SettingsAction> {
    let mut action = None;
    let palette = widgets::palette(ui);

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(t("settings.plugins.reload")).clicked() {
                        action = Some(SettingsAction::ReloadPlugins);
                    }
                    ui.label(
                        RichText::new(t("settings.plugins.hint"))
                            .size(11.5)
                            .color(palette.hint),
                    );
                });
            });

            let summaries = view.plugins.summaries;
            let selected = view.plugins.selected;
            let scroll_to_selected = view.plugins.scroll_to_selected;
            let forms = &mut *view.plugins.forms;
            if summaries.is_empty() {
                ui.add_space(24.0);
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new(t("settings.plugins.empty"))
                            .size(12.0)
                            .color(palette.hint),
                    );
                });
                return;
            }

            for summary in summaries {
                let is_selected = plugin_is_selected(selected, &summary.id);
                let entry = ui.scope(|ui| {
                    widgets::card(ui, |ui| {
                        plugin_card_header(ui, summary, is_selected, &mut action);
                        if let Some(error) = &summary.load_error {
                            ui.label(
                                RichText::new(format!(
                                    "{}：{error}",
                                    t("settings.plugins.load_failed")
                                ))
                                .size(11.5)
                                .color(palette.danger),
                            );
                        }
                        if let Some(warning) = &summary.config_warning {
                            ui.label(RichText::new(warning).size(11.5).color(palette.warning));
                        }
                        match &summary.last_error {
                            Some(error) => {
                                ui.label(
                                    RichText::new(format!(
                                        "{}：{error}",
                                        t("settings.plugins.last_error")
                                    ))
                                    .size(11.5)
                                    .color(palette.danger),
                                );
                            }
                            None => match summary.last_poll_unix {
                                Some(timestamp) => {
                                    ui.label(
                                        RichText::new(format!(
                                            "{} {}",
                                            t("settings.plugins.last_poll"),
                                            history::format_timestamp(timestamp)
                                        ))
                                        .size(11.5)
                                        .color(palette.hint),
                                    );
                                }
                                None => {
                                    ui.label(
                                        RichText::new(t("settings.plugins.never_polled"))
                                            .size(11.5)
                                            .color(palette.hint),
                                    );
                                }
                            },
                        }

                        let Some(manifest) = &summary.manifest else {
                            return;
                        };
                        if manifest.config.fields.is_empty() {
                            return;
                        }
                        let form = forms.entry(summary.id.clone()).or_insert_with(|| {
                            FormDraft::from_loaded(
                                &manifest.config,
                                &summary.config,
                                &summary.secret_present,
                            )
                        });
                        let error_id = ui.id().with(("plugin-save-errors", summary.id.as_str()));
                        let mut changed = false;
                        egui::CollapsingHeader::new(t("settings.plugins.config"))
                            .id_salt(format!("plugin-config-{}", summary.id))
                            .default_open(true)
                            .show(ui, |ui| {
                                for field in &manifest.config.fields {
                                    changed |= plugin_field(ui, &summary.id, field, form);
                                }
                                if widgets::primary_button(ui, t("settings.plugins.save")).clicked()
                                {
                                    match form.validate(&manifest.config) {
                                        Ok(()) => {
                                            ui.data_mut(|data| {
                                                data.remove_temp::<Vec<String>>(error_id);
                                            });
                                            action = Some(SettingsAction::SavePluginConfig {
                                                id: summary.id.clone(),
                                                values: form.save_values(&manifest.config),
                                            });
                                        }
                                        Err(errors) => {
                                            ui.data_mut(|data| {
                                                data.insert_temp(error_id, errors);
                                            });
                                        }
                                    }
                                }
                            });
                        if changed {
                            ui.data_mut(|data| data.remove_temp::<Vec<String>>(error_id));
                        }
                        if let Some(errors) =
                            ui.data_mut(|data| data.get_temp::<Vec<String>>(error_id))
                        {
                            for error in errors {
                                ui.label(RichText::new(error).size(11.5).color(palette.danger));
                            }
                        }
                    });
                });
                if is_selected {
                    // 在卡片外描一圈强调边框，不改变布局。
                    widgets::stroke_rect(
                        ui,
                        entry.response.rect.expand(1.0),
                        10,
                        egui::Stroke::new(1.5_f32, palette.accent),
                    );
                    if scroll_to_selected {
                        ui.scroll_to_rect(entry.response.rect, Some(egui::Align::Min));
                    }
                }
            }
        });

    action
}

/// 插件卡片头部：
/// 1. 先把开关放到最右，选中标记紧邻其左侧。
/// 2. 标题与标签在剩余区域从左到右弹性布局，窄宽度下也不会被开关压住。
pub(crate) fn plugin_card_header(
    ui: &mut egui::Ui,
    summary: &PluginSummary,
    is_selected: bool,
    action: &mut Option<SettingsAction>,
) -> (egui::Response, egui::Response) {
    let palette = widgets::palette(ui);
    let (name, switch) = ui
        .horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut enabled = summary.enabled;
                let response = widgets::switch(ui, &mut enabled);
                if response.changed() {
                    *action = Some(SettingsAction::SetPluginEnabled {
                        id: summary.id.clone(),
                        enabled,
                    });
                }
                if is_selected {
                    widgets::chip(ui, t("settings.plugins.selected_hint"), ChipTone::On);
                }
                // 右侧开关与选中标记占位后，剩余宽度全部留给标题和标签。
                let name = ui
                    .with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let name_color = if is_selected {
                            palette.accent
                        } else {
                            palette.text
                        };
                        let name = ui.add(
                            egui::Label::new(
                                RichText::new(summary.name()).size(13.0).color(name_color),
                            )
                            .wrap(),
                        );
                        if let Some(manifest) = &summary.manifest {
                            widgets::chip(
                                ui,
                                &format!("{} {}", t("settings.plugins.version"), manifest.version),
                                ChipTone::Off,
                            );
                            widgets::chip(ui, t(manifest.kind.label_key()), ChipTone::Off);
                            widgets::chip(
                                ui,
                                &format!(
                                    "{} {} {}",
                                    t("settings.plugins.interval"),
                                    manifest.effective_interval(),
                                    t("unit.seconds")
                                ),
                                ChipTone::Off,
                            );
                        }
                        name
                    })
                    .inner;
                (name, response)
            })
            .inner
        })
        .inner;
    (name, switch)
}

/// 选中判断独立成函数：`forms` 可变借用期间无法再借用整个 [`SettingsView`]。
pub(crate) fn plugin_is_selected(selected: Option<&str>, id: &str) -> bool {
    selected == Some(id)
}

/// 渲染单个配置字段；返回是否修改了草稿。
fn plugin_field(
    ui: &mut egui::Ui,
    plugin_id: &str,
    field: &ConfigField,
    form: &mut FormDraft,
) -> bool {
    let palette = widgets::palette(ui);
    let mut changed = false;
    let label = if field.required {
        format!("{} *", field.display_label())
    } else {
        field.display_label().to_owned()
    };
    ui.push_id((plugin_id, field.key.as_str()), |ui| {
        match field.field_type {
            ConfigFieldType::Text => {
                ui.label(RichText::new(&label).size(12.5).color(palette.text));
                let mut text = form.text(&field.key);
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut text)
                            .hint_text(field.placeholder.as_deref().unwrap_or(""))
                            .desired_width(320.0),
                    )
                    .changed()
                {
                    form.set_value(&field.key, Value::String(text));
                    changed = true;
                }
            }
            ConfigFieldType::Textarea => {
                ui.label(RichText::new(&label).size(12.5).color(palette.text));
                let mut text = form.text(&field.key);
                if ui
                    .add(
                        egui::TextEdit::multiline(&mut text)
                            .hint_text(field.placeholder.as_deref().unwrap_or(""))
                            .desired_rows(3)
                            .desired_width(320.0),
                    )
                    .changed()
                {
                    form.set_value(&field.key, Value::String(text));
                    changed = true;
                }
            }
            ConfigFieldType::Password => {
                ui.label(RichText::new(&label).size(12.5).color(palette.text));
                let mut text = form.text(&field.key);
                let hint = if form.secret_is_set(&field.key) {
                    t("settings.plugins.secret_saved")
                } else {
                    field.placeholder.as_deref().unwrap_or("")
                };
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut text)
                            .password(true)
                            .hint_text(hint)
                            .desired_width(320.0),
                    )
                    .changed()
                {
                    form.set_secret(&field.key, &text);
                    changed = true;
                }
                if form.secret_is_set(&field.key) {
                    ui.horizontal(|ui| {
                        if ui.button(t("settings.plugins.clear_secret")).clicked() {
                            form.clear_secret(&field.key);
                            changed = true;
                        }
                    });
                }
            }
            ConfigFieldType::Number => {
                ui.label(RichText::new(&label).size(12.5).color(palette.text));
                let mut number = form
                    .value(&field.key)
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0);
                let mut drag = egui::DragValue::new(&mut number).speed(0.1);
                match (field.min, field.max) {
                    (Some(min), Some(max)) => drag = drag.range(min..=max),
                    (Some(min), None) => drag = drag.range(min..=f64::MAX),
                    (None, Some(max)) => drag = drag.range(f64::MIN..=max),
                    (None, None) => {}
                }
                if ui.add(drag).changed() {
                    form.set_value(&field.key, Value::from(number));
                    changed = true;
                }
            }
            ConfigFieldType::Switch => {
                let mut value = form
                    .value(&field.key)
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                widgets::row(ui, &label, "", |ui| {
                    if widgets::switch(ui, &mut value).changed() {
                        form.set_value(&field.key, Value::Bool(value));
                        changed = true;
                    }
                });
            }
            ConfigFieldType::Select => {
                ui.label(RichText::new(&label).size(12.5).color(palette.text));
                let current = form.value(&field.key).cloned().unwrap_or(Value::Null);
                let selected = field
                    .options
                    .iter()
                    .find(|option| option.value == current)
                    .map(|option| option.label.clone())
                    .unwrap_or_else(|| t("settings.plugins.select_placeholder").to_owned());
                egui::ComboBox::from_id_salt(("plugin-select", plugin_id, field.key.as_str()))
                    .selected_text(selected)
                    .width(240.0)
                    .show_ui(ui, |ui| {
                        for option in &field.options {
                            if ui
                                .selectable_label(option.value == current, option.label.as_str())
                                .clicked()
                            {
                                form.set_value(&field.key, option.value.clone());
                                changed = true;
                            }
                        }
                    });
            }
        }
        if let Some(help) = &field.help {
            widgets::hint(ui, help);
        }
    });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::plugins::manifest::Manifest;
    use crate::core::plugins::runtime::PluginSummary;
    use std::collections::{BTreeMap, BTreeSet};

    fn demo_summary() -> PluginSummary {
        let manifest = Manifest::from_json(
            r#"{
              "id":"demo.ui","kind":"declarative","apiVersion":1,
              "name":"UI 演示","version":"1.0.0","interval":60,
              "permissions":{"http":{"hosts":["api.example.com"]}},
              "config":{"fields":[]},
              "pipeline":{"steps":[]}}"#
                .as_bytes(),
        )
        .expect("manifest");
        PluginSummary {
            id: "demo.ui".to_owned(),
            manifest: Some(manifest),
            enabled: true,
            config: BTreeMap::new(),
            secret_present: BTreeSet::new(),
            last_error: None,
            last_poll_unix: None,
            config_warning: None,
            load_error: None,
        }
    }

    /// 插件卡片开关必须贴在可用区最右，且标题不能被开关挤占。
    #[test]
    fn plugin_card_switch_stays_right_of_title() {
        let summary = demo_summary();
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(640.0, 480.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut action = None;
                let (name, switch) = plugin_card_header(ui, &summary, true, &mut action);
                assert!(action.is_none(), "首帧不应产生操作");
                assert!(
                    switch.rect.right() >= ui.max_rect().right() - 1.0,
                    "开关未贴齐可用区最右"
                );
                assert!(name.rect.right() <= switch.rect.left(), "标题被开关挤压");
            });
        });
    }

    /// 窄卡片 + 长标题：开关仍贴右，标题换行而不被开关覆盖。
    #[test]
    fn plugin_card_header_keeps_long_title_left_of_switch() {
        let mut summary = demo_summary();
        summary.manifest.as_mut().expect("manifest").name =
            "一个名字非常长的插件用于验证标题不会被开关遮挡".to_owned();
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(300.0, 480.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let row_right = ui.cursor().left() + ui.available_width();
                let mut action = None;
                let (name, switch) = plugin_card_header(ui, &summary, true, &mut action);
                assert!(
                    switch.rect.right() >= row_right - 1.0,
                    "窄卡片下开关未贴齐可用区最右"
                );
                assert!(
                    name.rect.right() <= switch.rect.left(),
                    "窄卡片下标题被开关覆盖"
                );
                assert!(name.rect.width() > 0.0, "标题被压缩为零宽");
            });
        });
    }
}
