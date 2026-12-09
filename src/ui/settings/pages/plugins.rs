//! 「插件」页：已安装列表、启停、按 configSchema 渲染配置表单与最近错误。

use eframe::egui::{self, RichText};
use serde_json::Value;

use crate::core::history;
use crate::core::plugins::manifest::{ConfigField, ConfigFieldType, PluginCategory};
use crate::core::plugins::runtime::PluginSummary;
use crate::i18n::t;
use crate::ui::icons::{CategoryIcon, ConsoleIcon};
use crate::ui::plugin_form::FormDraft;
use crate::ui::plugin_icon;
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

            let mut ordered: Vec<&PluginSummary> = summaries.iter().collect();
            ordered.sort_by_key(|summary| summary_category(summary).rank());
            let mut last_category: Option<PluginCategory> = None;
            for summary in ordered {
                let category = summary_category(summary);
                if last_category != Some(category) {
                    widgets::category_header(ui, category, &palette);
                    last_category = Some(category);
                }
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

                        // 配置默认折叠：仅选中的卡片渲染配置表单，其余保持收起。
                        if !is_selected {
                            return;
                        }
                        let Some(manifest) = &summary.manifest else {
                            return;
                        };
                        // 宿主为所有插件注入「托盘监控预览默认展开」开关（已声明则不重复）。
                        let schema = crate::ui::plugin_form::with_host_fields(&manifest.config);
                        widgets::section(ui, t("settings.plugins.config"));
                        let form = forms.entry(summary.id.clone()).or_insert_with(|| {
                            FormDraft::from_loaded(
                                &schema,
                                &summary.config,
                                &summary.secret_present,
                            )
                        });
                        let error_id = ui.id().with(("plugin-save-errors", summary.id.as_str()));
                        let mut changed = false;
                        for field in &schema.fields {
                            changed |= plugin_field(ui, &summary.id, field, form);
                        }
                        // 仅 Nacos / Jenkins 走「验证连接并保存」，其余插件保持原语义。
                        let probe_supported =
                            crate::core::plugins::probe::supports_probe(&summary.id);
                        let running = view.plugins.probe.running == Some(summary.id.as_str());
                        let button_text = if running {
                            t("settings.plugins.probing")
                        } else if probe_supported {
                            t("settings.plugins.verify_save")
                        } else {
                            t("settings.plugins.save")
                        };
                        let clicked = ui
                            .horizontal(|ui| {
                                let clicked =
                                    widgets::primary_button_enabled(ui, button_text, !running)
                                        .clicked();
                                // 结果常驻按钮右侧：成功绿色、失败红色。
                                if let Some(outcome) = view
                                    .plugins
                                    .probe
                                    .results
                                    .and_then(|results| results.get(&summary.id))
                                    .copied()
                                {
                                    ui.add_space(8.0);
                                    let color = if outcome.is_success() {
                                        palette.success
                                    } else {
                                        palette.danger
                                    };
                                    ui.label(
                                        RichText::new(t(outcome.label_key()))
                                            .size(12.0)
                                            .color(color),
                                    );
                                }
                                clicked
                            })
                            .inner;
                        if clicked {
                            match form.validate(&schema) {
                                Ok(()) => {
                                    ui.data_mut(|data| {
                                        data.remove_temp::<Vec<String>>(error_id);
                                    });
                                    let values = form.save_values(&schema);
                                    action = Some(if probe_supported {
                                        SettingsAction::ProbePluginConfig {
                                            id: summary.id.clone(),
                                            values,
                                        }
                                    } else {
                                        SettingsAction::SavePluginConfig {
                                            id: summary.id.clone(),
                                            values,
                                        }
                                    });
                                }
                                Err(errors) => {
                                    ui.data_mut(|data| {
                                        data.insert_temp(error_id, errors);
                                    });
                                }
                            }
                        }
                        if changed {
                            ui.data_mut(|data| data.remove_temp::<Vec<String>>(error_id));
                            // 字段变更后旧验证结果立即失效，避免误导。
                            if action.is_none()
                                && view
                                    .plugins
                                    .probe
                                    .results
                                    .is_some_and(|results| results.contains_key(&summary.id))
                            {
                                action = Some(SettingsAction::ClearPluginProbe(summary.id.clone()));
                            }
                        }
                        if let Some(errors) =
                            ui.data_mut(|data| data.get_temp::<Vec<String>>(error_id))
                        {
                            for error in errors {
                                ui.label(RichText::new(error).size(11.5).color(palette.danger));
                            }
                        }

                        // 多实例：首个实例可「添加实例」；附加实例可重命名/删除。
                        widgets::divider(ui);
                        let is_extra_instance = summary.id != summary.plugin_id();
                        ui.horizontal(|ui| {
                            if !is_extra_instance {
                                if ui.button(t("settings.plugins.add_instance")).clicked() {
                                    action = Some(SettingsAction::AddPluginInstance(
                                        summary.plugin_id().to_owned(),
                                    ));
                                }
                            } else if renaming_instance(ui).as_deref() == Some(summary.id.as_str())
                            {
                                let mut buffer = ui
                                    .data(|data| data.get_temp::<String>(rename_buffer_id()))
                                    .unwrap_or_default();
                                ui.label(
                                    RichText::new(t("settings.plugins.instance_name")).size(12.0),
                                );
                                if ui.text_edit_singleline(&mut buffer).changed() {
                                    ui.data_mut(|data| {
                                        data.insert_temp(rename_buffer_id(), buffer.clone());
                                    });
                                }
                                if ui.button(t("settings.saved")).clicked() {
                                    let name = ui
                                        .data(|data| data.get_temp::<String>(rename_buffer_id()))
                                        .unwrap_or(buffer);
                                    clear_rename_state(ui);
                                    action = Some(SettingsAction::RenamePluginInstance {
                                        id: summary.id.clone(),
                                        name,
                                    });
                                }
                                if ui.button(t("settings.cancel")).clicked() {
                                    clear_rename_state(ui);
                                }
                            } else {
                                if ui.button(t("settings.plugins.rename_instance")).clicked() {
                                    ui.data_mut(|data| {
                                        data.insert_temp(rename_target_id(), summary.id.clone());
                                        data.insert_temp(
                                            rename_buffer_id(),
                                            summary.name().to_owned(),
                                        );
                                    });
                                }
                                if ui.button(t("settings.plugins.delete_instance")).clicked() {
                                    action = Some(SettingsAction::DeletePluginInstance(
                                        summary.id.clone(),
                                    ));
                                }
                            }
                        });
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

fn rename_target_id() -> egui::Id {
    egui::Id::new("plugin-rename-target")
}

fn rename_buffer_id() -> egui::Id {
    egui::Id::new("plugin-rename-buffer")
}

/// 正在重命名的实例 id。
fn renaming_instance(ui: &egui::Ui) -> Option<String> {
    ui.data(|data| data.get_temp::<String>(rename_target_id()))
}

fn clear_rename_state(ui: &mut egui::Ui) {
    ui.data_mut(|data| {
        data.remove_temp::<String>(rename_target_id());
        data.remove_temp::<String>(rename_buffer_id());
    });
}

/// 插件分类；未声明归「其他」。
fn summary_category(summary: &PluginSummary) -> PluginCategory {
    summary
        .manifest
        .as_ref()
        .map(|manifest| manifest.category)
        .unwrap_or(PluginCategory::Other)
}

/// 插件图标：优先包内 PNG 纹理，缺失/失败回退分类符号。
fn plugin_header_icon(ui: &mut egui::Ui, id: &str, category: PluginCategory, size: f32) {
    if let Some(texture) = plugin_icon::get(id) {
        let sized = egui::load::SizedTexture::new(texture.id(), texture.size_vec2());
        ui.add(egui::Image::new(sized).fit_to_exact_size(egui::vec2(size, size)));
    } else {
        ui.label(RichText::new(CategoryIcon::from_category(category).glyph()).size(size));
    }
}

/// 插件卡片头部：
/// 1. 先把开关放到最右，选中标记紧邻其左侧。
/// 2. 标题与标签在剩余区域从左到右弹性布局，窄宽度下也不会被开关压住。
/// 3. 开关左侧的整块区域响应点击，用于切换该插件的配置展开状态。
pub(crate) fn plugin_card_header(
    ui: &mut egui::Ui,
    summary: &PluginSummary,
    is_selected: bool,
    action: &mut Option<SettingsAction>,
) -> (egui::Response, egui::Response) {
    let palette = widgets::palette(ui);
    let row_left = ui.cursor().left();
    let row = ui.horizontal(|ui| {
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
                    let category = summary_category(summary);
                    let name_color = if is_selected {
                        palette.accent
                    } else {
                        palette.text
                    };
                    plugin_header_icon(ui, &summary.id, category, 16.0);
                    ui.add_space(6.0);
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
                        if summary.id != summary.plugin_id() {
                            widgets::chip(ui, t("settings.plugins.instance_chip"), ChipTone::Off);
                        }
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
    });
    let (name, switch) = row.inner;
    // 点击区域止于开关左缘：点开关只切换启用，点卡片其余区域切换展开。
    let toggle_rect = egui::Rect::from_min_max(
        egui::pos2(row_left, row.response.rect.top()),
        egui::pos2(switch.rect.left(), row.response.rect.bottom()),
    );
    let toggle = ui.interact(
        toggle_rect,
        ui.id().with(("plugin-card-toggle", summary.id.as_str())),
        egui::Sense::click(),
    );
    if toggle.clicked() {
        *action = Some(SettingsAction::SelectPlugin(toggled_selection(
            is_selected,
            &summary.id,
        )));
    }
    let _ = toggle.on_hover_cursor(egui::CursorIcon::PointingHand);
    (name, switch)
}

/// 点击卡片时的选中切换：点已展开的卡片收起，点其它卡片展开该插件。
fn toggled_selection(is_selected: bool, id: &str) -> Option<String> {
    if is_selected {
        None
    } else {
        Some(id.to_owned())
    }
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
    let help = field.help.as_deref().unwrap_or("");
    ui.push_id((plugin_id, field.key.as_str()), |ui| {
        match field.field_type {
            ConfigFieldType::Text => {
                let mut text = form.text(&field.key);
                widgets::row_control(ui, &label, help, 320.0, |ui| {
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
                });
            }
            ConfigFieldType::Textarea => {
                // 长文本保持整行，避免横排拥挤。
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
                if !help.is_empty() {
                    widgets::hint(ui, help);
                }
            }
            ConfigFieldType::Password => {
                let mut text = form.text(&field.key);
                let hint = if form.secret_is_set(&field.key) {
                    t("settings.plugins.secret_saved")
                } else {
                    field.placeholder.as_deref().unwrap_or("")
                };
                widgets::row_control(ui, &label, help, 430.0, |ui| {
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut text)
                                .password(true)
                                .hint_text(hint)
                                .desired_width(300.0),
                        )
                        .changed()
                    {
                        form.set_secret(&field.key, &text);
                        changed = true;
                    }
                    if form.secret_is_set(&field.key)
                        && widgets::icon_button(
                            ui,
                            ConsoleIcon::Broom.glyph(),
                            t("settings.plugins.clear_secret"),
                            palette.text_secondary,
                            18.0,
                        )
                        .clicked()
                    {
                        form.clear_secret(&field.key);
                        changed = true;
                    }
                });
            }
            ConfigFieldType::Number => {
                let mut number = form
                    .value(&field.key)
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0);
                widgets::row_control(ui, &label, help, 140.0, |ui| {
                    let mut drag = egui::DragValue::new(&mut number).speed(0.1);
                    let (min, max) = match (field.min, field.max) {
                        (Some(min), Some(max)) => {
                            drag = drag.range(min..=max);
                            (min, max)
                        }
                        (Some(min), None) => {
                            drag = drag.range(min..=f64::MAX);
                            (min, f64::MAX)
                        }
                        (None, Some(max)) => {
                            drag = drag.range(f64::MIN..=max);
                            (f64::MIN, max)
                        }
                        (None, None) => (f64::MIN, f64::MAX),
                    };
                    let response = ui.add(drag);
                    let mut wheel_changed = false;
                    if let Some(next) =
                        widgets::wheel_adjust_f64(ui, &response, number, 1.0, min, max)
                    {
                        number = next;
                        wheel_changed = true;
                    }
                    if response.changed() || wheel_changed {
                        form.set_value(&field.key, Value::from(number));
                        changed = true;
                    }
                });
            }
            ConfigFieldType::Switch => {
                let mut value = form
                    .value(&field.key)
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                widgets::row(ui, &label, help, |ui| {
                    if widgets::switch(ui, &mut value).changed() {
                        form.set_value(&field.key, Value::Bool(value));
                        changed = true;
                    }
                });
            }
            ConfigFieldType::Select => {
                let current = form.value(&field.key).cloned().unwrap_or(Value::Null);
                let selected = field
                    .options
                    .iter()
                    .find(|option| option.value == current)
                    .map(|option| option.label.clone())
                    .unwrap_or_else(|| t("settings.plugins.select_placeholder").to_owned());
                widgets::row_control(ui, &label, help, 240.0, |ui| {
                    egui::ComboBox::from_id_salt(("plugin-select", plugin_id, field.key.as_str()))
                        .selected_text(selected)
                        .width(240.0)
                        .show_ui(ui, |ui| {
                            for option in &field.options {
                                if ui
                                    .selectable_label(
                                        option.value == current,
                                        option.label.as_str(),
                                    )
                                    .clicked()
                                {
                                    form.set_value(&field.key, option.value.clone());
                                    changed = true;
                                }
                            }
                        });
                });
            }
            ConfigFieldType::MultiSelect => {
                let mut selected = form
                    .value(&field.key)
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let summary = selected
                    .iter()
                    .filter_map(|value| {
                        field
                            .options
                            .iter()
                            .find(|option| option.value == *value)
                            .map(|option| option.label.clone())
                    })
                    .collect::<Vec<_>>()
                    .join("、");
                let mut toggled = false;
                let selected_text = if summary.is_empty() {
                    t("settings.plugins.select_placeholder").to_owned()
                } else {
                    summary
                };
                widgets::row_control(ui, &label, help, 320.0, |ui| {
                    egui::ComboBox::from_id_salt((
                        "plugin-multiselect",
                        plugin_id,
                        field.key.as_str(),
                    ))
                    .selected_text(selected_text)
                    .width(320.0)
                    .show_ui(ui, |ui| {
                        for option in &field.options {
                            let on = selected.contains(&option.value);
                            if ui.selectable_label(on, option.label.as_str()).clicked() {
                                if on {
                                    selected.retain(|value| value != &option.value);
                                } else {
                                    selected.push(option.value.clone());
                                }
                                toggled = true;
                            }
                        }
                    });
                });
                if toggled {
                    form.set_value(&field.key, Value::Array(selected));
                    changed = true;
                }
            }
        }
    });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::config::{AppPaths, Settings};
    use crate::core::dnd::{DndState, LocalClock};
    use crate::core::history::HistoryStore;
    use crate::core::plugins::manifest::Manifest;
    use crate::core::plugins::probe::ProbeOutcome;
    use crate::core::plugins::runtime::PluginSummary;
    use crate::core::todos::TodoStore;
    use crate::core::updater::UpdateStatus;
    use crate::test_support::TempDir;
    use crate::ui::settings::{
        HistoryView, MarketplaceView, MiniBarStatusView, PluginProbeView, PluginsView,
        SettingsPage, SettingsView, UpdateView,
    };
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
            instance_name: None,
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

    /// 带一项文本配置的插件，用于验证配置展开/折叠。
    fn configurable_summary(id: &str, name: &str, enabled: bool) -> PluginSummary {
        configurable_summary_in(id, name, enabled, PluginCategory::Other)
    }

    fn category_value(category: PluginCategory) -> &'static str {
        match category {
            PluginCategory::AiBalance => "ai-balance",
            PluginCategory::Middleware => "middleware",
            PluginCategory::Weather => "weather",
            PluginCategory::Other => "other",
        }
    }

    fn configurable_summary_in(
        id: &str,
        name: &str,
        enabled: bool,
        category: PluginCategory,
    ) -> PluginSummary {
        let manifest = Manifest::from_json(
            format!(
                r#"{{
                  "id":"{id}","kind":"declarative","apiVersion":1,
                  "category":"{}",
                  "name":"{name}","version":"1.0.0","interval":60,
                  "config":{{"fields":[
                    {{"key":"endpoint","label":"{name} 地址","type":"text"}}
                  ]}},
                  "pipeline":{{"steps":[]}}}}"#,
                category_value(category)
            )
            .as_bytes(),
        )
        .expect("manifest");
        PluginSummary {
            id: id.to_owned(),
            instance_name: None,
            manifest: Some(manifest),
            enabled,
            config: BTreeMap::new(),
            secret_present: BTreeSet::new(),
            last_error: None,
            last_poll_unix: None,
            config_warning: None,
            load_error: None,
        }
    }

    /// 带一个已保存密码字段的插件，用于验证「清除已保存密钥」的呈现。
    fn password_summary(id: &str, name: &str) -> PluginSummary {
        let manifest = Manifest::from_json(
            format!(
                r#"{{
                  "id":"{id}","kind":"declarative","apiVersion":1,
                  "category":"other",
                  "name":"{name}","version":"1.0.0","interval":60,
                  "config":{{"fields":[
                    {{"key":"apiKey","label":"API Key","type":"password","required":true}}
                  ]}},
                  "pipeline":{{"steps":[]}}}}"#
            )
            .as_bytes(),
        )
        .expect("manifest");
        let mut secret_present = BTreeSet::new();
        secret_present.insert("apiKey".to_owned());
        PluginSummary {
            id: id.to_owned(),
            instance_name: None,
            manifest: Some(manifest),
            enabled: true,
            config: BTreeMap::new(),
            secret_present,
            last_error: None,
            last_poll_unix: None,
            config_warning: None,
            load_error: None,
        }
    }

    /// Nacos 监控插件（支持连通性验证），地址字段带占位提示，便于定位输入框。
    fn nacos_summary() -> PluginSummary {
        let manifest = Manifest::from_json(
            r#"{
              "id":"nacos.monitor","kind":"declarative","apiVersion":1,
              "category":"middleware",
              "name":"Nacos 监控","version":"1.1.1","interval":60,
              "config":{"fields":[
                {"key":"server","label":"服务器地址","type":"text","placeholder":"127.0.0.1:8848"}
              ]},
              "pipeline":{"steps":[]}}"#
                .as_bytes(),
        )
        .expect("manifest");
        PluginSummary {
            id: "nacos.monitor".to_owned(),
            instance_name: None,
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

    fn count_text(texts: &[(String, egui::Rect)], needle: &str) -> usize {
        texts
            .iter()
            .filter(|(text, _)| text.trim() == needle)
            .count()
    }

    /// 插件页渲染输出：文字、文字颜色、动作与已创建草稿的插件 id。
    struct PluginsPageOutput {
        texts: Vec<(String, egui::Rect)>,
        colors: Vec<(String, egui::Color32)>,
        action: Option<SettingsAction>,
        forms: Vec<String>,
    }

    /// 多帧驱动插件页：逐帧注入事件，收集最后一帧的文字、颜色与动作。
    fn drive_plugins_page(
        ctx: &egui::Context,
        plugins: &[PluginSummary],
        selected: Option<&str>,
        probe: PluginProbeView<'_>,
        frames: &[Vec<egui::Event>],
    ) -> PluginsPageOutput {
        let dir = TempDir::new("plugins-page");
        let paths = AppPaths::from_data_dir(dir.path().to_path_buf());
        let (history, _) = HistoryStore::load(&paths.history_file);
        let (todos, _) = TodoStore::load(&paths.todos_file);
        let settings = Settings::default();
        let update = UpdateStatus::default();
        let mut forms = BTreeMap::new();
        let mut action = None;
        let mut texts = Vec::new();
        let mut colors = Vec::new();
        for events in frames {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 900.0),
                )),
                events: events.clone(),
                ..Default::default()
            };
            let output = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let mut view = SettingsView {
                        page: SettingsPage::Plugins,
                        settings: &settings,
                        status: None,
                        dnd_state: DndState::OFF,
                        clock: LocalClock::new(1_000_000, 18 * 60, 0),
                        plugins: PluginsView {
                            summaries: plugins,
                            forms: &mut forms,
                            selected,
                            scroll_to_selected: false,
                            probe,
                        },
                        marketplace: MarketplaceView {
                            listings: &[],
                            auto_update: false,
                            busy: false,
                            error: None,
                            pending: None,
                            confirm_uninstall: None,
                            filter: None,
                        },
                        history: HistoryView {
                            store: &history,
                            filter: None,
                            clear_confirm: false,
                        },
                        todos: &todos,
                        minibar_status: MiniBarStatusView::default(),
                        update: UpdateView {
                            status: &update,
                            current_version: "0.1.0",
                            debug_blocked: false,
                        },
                    };
                    action = crate::ui::settings::settings_page(ui, &mut view);
                });
            });
            texts.clear();
            colors.clear();
            for clipped in &output.shapes {
                if let egui::epaint::Shape::Text(shape) = &clipped.shape {
                    let text = shape.galley.text().to_owned();
                    texts.push((
                        text.clone(),
                        shape.galley.rect.translate(shape.pos.to_vec2()),
                    ));
                    let color = shape
                        .galley
                        .job
                        .sections
                        .first()
                        .map(|section| section.format.color)
                        .or(shape.override_text_color)
                        .unwrap_or(egui::Color32::PLACEHOLDER);
                    colors.push((text, color));
                }
            }
        }
        PluginsPageOutput {
            texts,
            colors,
            action,
            forms: forms.keys().cloned().collect(),
        }
    }

    /// 单帧入口：`click` 传入时模拟一次左键点击。
    fn run_plugins_page(
        ctx: &egui::Context,
        plugins: &[PluginSummary],
        selected: Option<&str>,
        click: Option<egui::Pos2>,
        probe: PluginProbeView<'_>,
    ) -> PluginsPageOutput {
        let events = click
            .map(|pos| {
                let mut events = vec![egui::Event::PointerMoved(pos)];
                for pressed in [true, false] {
                    events.push(egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::default(),
                    });
                }
                events
            })
            .unwrap_or_default();
        drive_plugins_page(ctx, plugins, selected, probe, &[events])
    }

    /// 默认无验证状态的便捷入口。
    fn plugins_page(
        ctx: &egui::Context,
        plugins: &[PluginSummary],
        selected: Option<&str>,
        click: Option<egui::Pos2>,
    ) -> (
        Vec<(String, egui::Rect)>,
        Option<SettingsAction>,
        Vec<String>,
    ) {
        let output = run_plugins_page(ctx, plugins, selected, click, PluginProbeView::default());
        (output.texts, output.action, output.forms)
    }

    /// 两帧模拟：首帧取得控件位置，次帧在目标处点击并返回产生的动作。
    fn header_click_action(
        summary: &PluginSummary,
        is_selected: bool,
        on_switch: bool,
    ) -> Option<SettingsAction> {
        let ctx = egui::Context::default();
        let raw_input = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(640.0, 480.0),
            )),
            ..Default::default()
        };
        let mut switch_rect = egui::Rect::NOTHING;
        let mut name_rect = egui::Rect::NOTHING;
        let _ = ctx.run(raw_input(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut action = None;
                let (name, switch) = plugin_card_header(ui, summary, is_selected, &mut action);
                switch_rect = switch.rect;
                name_rect = name.rect;
            });
        });
        let target = if on_switch {
            switch_rect.center()
        } else {
            name_rect.center()
        };
        let mut input = raw_input();
        input.events.push(egui::Event::PointerMoved(target));
        for pressed in [true, false] {
            input.events.push(egui::Event::PointerButton {
                pos: target,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            });
        }
        let mut action = None;
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut result = None;
                let _ = plugin_card_header(ui, summary, is_selected, &mut result);
                action = result;
            });
        });
        action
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

    /// 打开插件页（selected 为 None）时所有卡片配置默认折叠。
    #[test]
    fn plugin_configs_default_collapsed_on_open() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let plugins = vec![
            configurable_summary("alpha.plugin", "甲插件", true),
            configurable_summary("beta.plugin", "乙插件", false),
        ];
        let (texts, action, forms) = plugins_page(&ctx, &plugins, None, None);
        assert!(action.is_none(), "首帧不应产生操作");
        assert_eq!(
            count_text(&texts, t("settings.plugins.config")),
            0,
            "默认应全部折叠"
        );
        assert!(forms.is_empty(), "折叠时不应创建配置表单草稿");
    }

    /// 点击某张卡片只产生该插件的选中动作，渲染时仅该卡片展开配置。
    #[test]
    fn clicking_card_expands_only_that_card() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let plugins = vec![
            configurable_summary("alpha.plugin", "甲插件", true),
            configurable_summary("beta.plugin", "乙插件", false),
        ];
        let (texts, _, _) = plugins_page(&ctx, &plugins, None, None);
        let target = texts
            .iter()
            .find(|(text, _)| text.trim() == "乙插件")
            .map(|(_, rect)| rect.center())
            .expect("找到乙插件标题");
        let (_, action, _) = plugins_page(&ctx, &plugins, None, Some(target));
        assert_eq!(
            action,
            Some(SettingsAction::SelectPlugin(Some("beta.plugin".to_owned()))),
            "点击卡片应选中该插件"
        );

        let (texts, action, forms) = plugins_page(&ctx, &plugins, Some("beta.plugin"), None);
        assert!(action.is_none());
        assert_eq!(
            count_text(&texts, t("settings.plugins.config")),
            1,
            "只应展开一张卡片的配置"
        );
        assert!(
            texts.iter().any(|(text, _)| text.trim() == "乙插件 地址"),
            "被点击卡片应展示配置字段"
        );
        assert!(
            !texts.iter().any(|(text, _)| text.trim() == "甲插件 地址"),
            "其余卡片应保持折叠"
        );
        assert_eq!(
            forms,
            vec!["beta.plugin".to_owned()],
            "只有展开的卡片创建表单"
        );
    }

    /// 密码字段的「清除已保存密钥」统一为扫把图标，不再渲染文字按钮。
    #[test]
    fn password_clear_entry_is_a_broom_icon() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let plugins = vec![password_summary("alpha.plugin", "甲插件")];
        let (texts, _, forms) = plugins_page(&ctx, &plugins, Some("alpha.plugin"), None);
        assert_eq!(forms, vec!["alpha.plugin".to_owned()]);
        assert!(
            texts.iter().any(|(text, _)| text.trim() == "\u{EA99}"),
            "已保存密码字段应渲染扫把图标：{texts:?}"
        );
        assert!(
            !texts
                .iter()
                .any(|(text, _)| text.trim() == t("settings.plugins.clear_secret")),
            "不应再渲染「清除已保存密钥」文字按钮：{texts:?}"
        );
    }

    /// 支持验证的插件使用「验证连接并保存」，其余插件仍是「保存配置」。
    #[test]
    fn probe_capable_plugin_uses_verify_and_save_label() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let plugins = vec![
            nacos_summary(),
            configurable_summary("alpha.plugin", "甲插件", true),
        ];
        let (texts, _, _) = plugins_page(&ctx, &plugins, Some("nacos.monitor"), None);
        assert!(
            texts
                .iter()
                .any(|(text, _)| text.trim() == t("settings.plugins.verify_save")),
            "Nacos 监控应显示「验证连接并保存」：{texts:?}"
        );
        assert!(
            !texts
                .iter()
                .any(|(text, _)| text.trim() == t("settings.plugins.save")),
            "展开 Nacos 时不应出现普通「保存配置」：{texts:?}"
        );
    }

    /// 验证进行中按钮显示「验证中…」，点击被禁用。
    #[test]
    fn probe_running_state_disables_button() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let plugins = vec![nacos_summary()];
        let probe = PluginProbeView {
            running: Some("nacos.monitor"),
            results: None,
        };
        let output = run_plugins_page(&ctx, &plugins, Some("nacos.monitor"), None, probe);
        assert!(
            output
                .texts
                .iter()
                .any(|(text, _)| text.trim() == t("settings.plugins.probing")),
            "验证中应显示「验证中…」：{:?}",
            output.texts
        );
        let target = output
            .texts
            .iter()
            .find(|(text, _)| text.trim() == t("settings.plugins.probing"))
            .map(|(_, rect)| rect.center())
            .expect("找到验证中按钮");
        let output = run_plugins_page(&ctx, &plugins, Some("nacos.monitor"), Some(target), probe);
        assert!(
            output.action.is_none(),
            "验证中点击不应触发任何动作：{:?}",
            output.action
        );
    }

    /// 验证结果按成败着色：成功用主题绿、失败用主题红。
    #[test]
    fn probe_result_is_colored_by_outcome() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        ctx.set_visuals(egui::Visuals::dark());
        let plugins = vec![nacos_summary()];
        let palette = crate::ui::theme::settings_palette(true);

        let mut success = BTreeMap::new();
        success.insert("nacos.monitor".to_owned(), ProbeOutcome::Success);
        let output = run_plugins_page(
            &ctx,
            &plugins,
            Some("nacos.monitor"),
            None,
            PluginProbeView {
                running: None,
                results: Some(&success),
            },
        );
        let success_color = output
            .colors
            .iter()
            .find(|(text, _)| text.trim() == t("settings.plugins.probe.success"))
            .map(|(_, color)| *color);
        assert_eq!(
            success_color,
            Some(palette.success),
            "成功结果应为主题绿：{:?}",
            output.colors
        );

        let mut failure = BTreeMap::new();
        failure.insert("nacos.monitor".to_owned(), ProbeOutcome::Unreachable);
        let output = run_plugins_page(
            &ctx,
            &plugins,
            Some("nacos.monitor"),
            None,
            PluginProbeView {
                running: None,
                results: Some(&failure),
            },
        );
        let failure_color = output
            .colors
            .iter()
            .find(|(text, _)| text.trim() == t("settings.plugins.probe.unreachable"))
            .map(|(_, color)| *color);
        assert_eq!(
            failure_color,
            Some(palette.danger),
            "失败结果应为主题红：{:?}",
            output.colors
        );
    }

    /// 字段变更后立即清除该插件上一次的验证结果。
    #[test]
    fn editing_field_clears_stale_probe_result() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let plugins = vec![nacos_summary()];
        let mut results = BTreeMap::new();
        results.insert("nacos.monitor".to_owned(), ProbeOutcome::Success);
        let probe = PluginProbeView {
            running: None,
            results: Some(&results),
        };

        // 首帧定位地址输入框（占位提示文字的中心）。
        let first = run_plugins_page(&ctx, &plugins, Some("nacos.monitor"), None, probe);
        let target = first
            .texts
            .iter()
            .find(|(text, _)| text.trim() == "127.0.0.1:8848")
            .map(|(_, rect)| rect.center())
            .expect("找到地址输入框占位提示");
        let click = || {
            let mut events = vec![egui::Event::PointerMoved(target)];
            for pressed in [true, false] {
                events.push(egui::Event::PointerButton {
                    pos: target,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::default(),
                });
            }
            events
        };
        let output = drive_plugins_page(
            &ctx,
            &plugins,
            Some("nacos.monitor"),
            probe,
            &[click(), vec![egui::Event::Text("a".to_owned())]],
        );
        assert_eq!(
            output.action,
            Some(SettingsAction::ClearPluginProbe("nacos.monitor".to_owned())),
            "字段变更应清除陈旧验证结果"
        );
    }

    /// 已展开的卡片可通过再次点击收起。
    #[test]
    fn clicking_selected_card_collapses_it() {
        let summary = configurable_summary("alpha.plugin", "甲插件", false);
        assert_eq!(
            header_click_action(&summary, true, false),
            Some(SettingsAction::SelectPlugin(None)),
            "再次点击已展开卡片应收起"
        );
    }

    /// 禁用插件仍可选中并查看配置：启用状态与展开状态解耦。
    #[test]
    fn disabled_plugin_can_expand_config() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let plugins = vec![configurable_summary("alpha.plugin", "甲插件", false)];
        let (texts, _, forms) = plugins_page(&ctx, &plugins, Some("alpha.plugin"), None);
        assert!(
            texts.iter().any(|(text, _)| text.trim() == "甲插件 地址"),
            "禁用插件仍应展开配置"
        );
        assert_eq!(forms, vec!["alpha.plugin".to_owned()]);
    }

    /// 点击启用开关只切换启用，不改变选中/展开状态。
    #[test]
    fn clicking_switch_only_toggles_enable() {
        let summary = configurable_summary("alpha.plugin", "甲插件", true);
        assert_eq!(
            header_click_action(&summary, true, true),
            Some(SettingsAction::SetPluginEnabled {
                id: "alpha.plugin".to_owned(),
                enabled: false,
            }),
            "点开关只应产生启停动作，不应改变展开状态"
        );
    }

    /// 插件页按分类分组，组顺序固定（AI 余额 → 组件监控 → 天气 → 其他）。
    #[test]
    fn plugin_page_groups_by_category() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let plugins = vec![
            configurable_summary_in("beta.component", "乙插件", true, PluginCategory::Middleware),
            configurable_summary_in("alpha.ai", "甲插件", true, PluginCategory::AiBalance),
        ];
        let (texts, _, _) = plugins_page(&ctx, &plugins, None, None);
        let ai = t("plugins.category.ai_balance");
        let component = t("plugins.category.middleware");
        assert_eq!(count_text(&texts, ai), 1, "AI 余额分组标题：{texts:?}");
        assert_eq!(
            count_text(&texts, component),
            1,
            "组件监控分组标题：{texts:?}"
        );
        let position = |label: &str| {
            texts
                .iter()
                .position(|(text, _)| text.trim() == label)
                .unwrap_or_else(|| panic!("缺少 {label}"))
        };
        assert!(
            position(ai) < position(component),
            "AI 余额分组应在组件监控之前：{texts:?}"
        );
    }
}
