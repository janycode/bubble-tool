//! 「插件」页：卡片网格（每行 3 个）、启停、齿轮打开配置弹窗与最近错误。

use eframe::egui::{self, vec2, Align, Layout, RichText};
use serde_json::Value;

use crate::core::history;
use crate::core::plugins::manifest::{ConfigField, ConfigFieldType, PluginCategory};
use crate::core::plugins::runtime::PluginSummary;
use crate::i18n::t;
use crate::ui::icons::{CategoryIcon, ConsoleIcon};
use crate::ui::motion;
use crate::ui::plugin_form::FormDraft;
use crate::ui::plugin_icon;
use crate::ui::settings::widgets::{self, ChipTone};
use crate::ui::settings::{SettingsAction, SettingsView};
use crate::ui::theme::{self, SettingsPalette, TextRole};

/// 密码字段控件区宽度：与其它输入框同为 320，眼睛按钮占输入框内部右侧。
const PASSWORD_CONTROL_WIDTH: f32 = 320.0;
/// 网格单元最小宽度：低于此宽自动降列，保证卡片内容不被挤压。
const GRID_MIN_CELL_WIDTH: f32 = 240.0;
/// 网格横向与纵向间距。
const GRID_GAP: f32 = 10.0;
/// 卡片固定高度：名称两行 + 标签行 + 状态行 + 底部开关行。
const CARD_HEIGHT: f32 = 180.0;
/// 配置弹窗宽度：需容纳 320 控件区与左侧标签。
const PLUGIN_CONFIG_WINDOW_WIDTH: f32 = 560.0;

pub(crate) fn body(ui: &mut egui::Ui, view: &mut SettingsView<'_>) -> Option<SettingsAction> {
    let mut action = None;
    let palette = widgets::palette(ui);

    let config_open = view.plugins.selected.is_some();
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        // 配置弹窗打开时把滚轮让给弹窗，否则列表先截获增量导致弹窗无法滚动。
        .enable_scrolling(!config_open)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(t("settings.plugins.reload")).clicked() {
                        action = Some(SettingsAction::ReloadPlugins);
                    }
                    ui.label(
                        theme::rich(TextRole::Secondary, t("settings.plugins.hint"))
                            .color(palette.hint),
                    );
                });
            });

            let summaries = view.plugins.summaries;
            if summaries.is_empty() {
                ui.add_space(24.0);
                ui.vertical_centered(|ui| {
                    ui.label(
                        theme::rich(TextRole::Secondary, t("settings.plugins.empty"))
                            .color(palette.hint),
                    );
                });
                return;
            }

            let mut ordered: Vec<&PluginSummary> = summaries.iter().collect();
            ordered.sort_by_key(|summary| summary_category(summary).rank());
            let mut selected_rect: Option<egui::Rect> = None;
            let mut index = 0;
            while index < ordered.len() {
                let category = summary_category(ordered[index]);
                let group_end = ordered[index + 1..]
                    .iter()
                    .position(|summary| summary_category(summary) != category)
                    .map(|offset| index + 1 + offset)
                    .unwrap_or(ordered.len());
                widgets::category_header(ui, category, &palette);
                render_plugin_grid(
                    ui,
                    &ordered[index..group_end],
                    view,
                    &palette,
                    &mut action,
                    &mut selected_rect,
                );
                index = group_end;
            }
            if view.plugins.scroll_to_selected {
                if let Some(rect) = selected_rect {
                    ui.scroll_to_rect(rect, Some(Align::Min));
                }
            }
        });

    // 配置弹窗：选中某个插件后只渲染该插件的配置，字段与原内联表单一致。
    if let Some(id) = view.plugins.selected {
        let summaries = view.plugins.summaries;
        if let Some(summary) = summaries.iter().find(|summary| summary.id == id) {
            plugin_config_modal(ui, summary, view, &mut action);
        }
    }

    action
}

/// 渲染一组插件卡片网格：每行最多 3 张，行内卡片等宽等高。
fn render_plugin_grid(
    ui: &mut egui::Ui,
    group: &[&PluginSummary],
    view: &SettingsView<'_>,
    palette: &SettingsPalette,
    action: &mut Option<SettingsAction>,
    selected_rect: &mut Option<egui::Rect>,
) {
    let available = ui.available_width();
    let columns = widgets::grid_columns(available, GRID_MIN_CELL_WIDTH, GRID_GAP);
    let gap_count = (columns as f32 - 1.0).max(0.0);
    let cell_width = ((available - GRID_GAP * gap_count) / columns as f32).max(0.0);
    for chunk in group.chunks(columns) {
        ui.horizontal(|ui| {
            for summary in chunk {
                let is_selected = view.plugins.selected == Some(summary.id.as_str());
                ui.allocate_ui_with_layout(
                    vec2(cell_width, CARD_HEIGHT),
                    Layout::top_down(Align::LEFT),
                    |ui| {
                        let entry = ui.scope(|ui| {
                            plugin_grid_card(ui, summary, view, palette, action);
                        });
                        if is_selected {
                            // 在卡片外描一圈强调边框，不改变布局。
                            widgets::stroke_rect(
                                ui,
                                entry.response.rect.expand(1.0),
                                10,
                                egui::Stroke::new(1.5_f32, palette.accent),
                            );
                            *selected_rect = Some(entry.response.rect);
                        }
                    },
                );
            }
        });
        ui.add_space(GRID_GAP);
    }
}

/// 单张插件卡片：图标 + 名称 + 标签 + 状态行 + 启用开关与配置齿轮。
fn plugin_grid_card(
    ui: &mut egui::Ui,
    summary: &PluginSummary,
    view: &SettingsView<'_>,
    palette: &SettingsPalette,
    action: &mut Option<SettingsAction>,
) {
    let is_selected = view.plugins.selected == Some(summary.id.as_str());
    egui::Frame::NONE
        .fill(palette.card)
        .corner_radius(10.0)
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            let category = summary_category(summary);
            let name_color = if is_selected {
                palette.accent
            } else {
                palette.text
            };
            ui.horizontal(|ui| {
                plugin_header_icon(ui, &summary.id, category, 16.0);
                ui.add_space(6.0);
                let name_width = ui.available_width();
                ui.allocate_ui_with_layout(
                    vec2(name_width, 0.0),
                    Layout::top_down(Align::LEFT),
                    |ui| {
                        ui.add(
                            egui::Label::new(
                                theme::rich(TextRole::Body, truncate_chars(summary.name(), 40))
                                    .color(name_color),
                            )
                            .wrap(),
                        );
                    },
                );
            });
            if let Some(manifest) = &summary.manifest {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(4.0, 2.0);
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
                });
            }
            plugin_status_line(ui, summary, palette);
            ui.horizontal(|ui| {
                let mut enabled = summary.enabled;
                if widgets::switch(ui, &mut enabled).changed() {
                    *action = Some(SettingsAction::SetPluginEnabled {
                        id: summary.id.clone(),
                        enabled,
                    });
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    // 齿轮只负责打开配置弹窗，与左侧启用开关互不干扰。
                    let gear = widgets::icon_button(
                        ui,
                        ConsoleIcon::Settings.glyph(),
                        t("settings.plugins.config_hint"),
                        palette.text_secondary,
                        18.0,
                    );
                    if gear.clicked() {
                        widgets::prepare_modal_open(
                            ui.ctx(),
                            plugin_config_modal_id(&summary.id),
                            Some(gear.rect.center()),
                        );
                        *action = Some(SettingsAction::SelectPlugin(Some(summary.id.clone())));
                    }
                });
            });
        });
}

/// 卡片状态行：加载失败 / 配置告警 / 最近错误 / 最近轮询。
fn plugin_status_line(ui: &mut egui::Ui, summary: &PluginSummary, palette: &SettingsPalette) {
    if let Some(error) = &summary.load_error {
        ui.add(
            egui::Label::new(
                theme::rich(
                    TextRole::Secondary,
                    format!("{}：{error}", t("settings.plugins.load_failed")),
                )
                .color(palette.danger),
            )
            .wrap(),
        );
        return;
    }
    if let Some(warning) = &summary.config_warning {
        ui.add(
            egui::Label::new(
                theme::rich(TextRole::Secondary, warning.clone()).color(palette.warning),
            )
            .wrap(),
        );
        return;
    }
    match &summary.last_error {
        Some(error) => ui.add(
            egui::Label::new(
                theme::rich(
                    TextRole::Secondary,
                    format!("{}：{error}", t("settings.plugins.last_error")),
                )
                .color(palette.danger),
            )
            .wrap(),
        ),
        None => match summary.last_poll_unix {
            Some(timestamp) => ui.add(egui::Label::new(
                theme::rich(
                    TextRole::Secondary,
                    format!(
                        "{} {}",
                        t("settings.plugins.last_poll"),
                        history::format_timestamp(timestamp)
                    ),
                )
                .color(palette.hint),
            )),
            None => ui.add(egui::Label::new(
                theme::rich(TextRole::Secondary, t("settings.plugins.never_polled"))
                    .color(palette.hint),
            )),
        },
    };
}

/// 配置弹窗 id：按插件实例区分。
fn plugin_config_modal_id(id: &str) -> egui::Id {
    egui::Id::new(("plugin-config-window", id))
}

/// 配置弹窗：标题为「插件名 · 配置」，字段与按钮沿用原内联表单。
///
/// 以 `egui::Modal` 展示：遮罩拦截背景、点遮罩不关闭；Esc / 取消先播退场动画，
/// 动画结束后再发 `SelectPlugin(None)` 收起。
fn plugin_config_modal(
    ui: &mut egui::Ui,
    summary: &PluginSummary,
    view: &mut SettingsView<'_>,
    action: &mut Option<SettingsAction>,
) {
    let ctx = ui.ctx().clone();
    let palette = widgets::palette(ui);
    let modal_id = plugin_config_modal_id(&summary.id);
    let page_max_height = ui.max_rect().height();
    let anim = widgets::modal_animation(&ctx, modal_id, motion::reduced(&ctx));
    if anim.finished {
        *action = Some(SettingsAction::SelectPlugin(None));
        return;
    }
    let title = format!("{} · {}", summary.name(), t("settings.plugins.config"));
    // 退场动画期间忽略弹窗内操作，避免重复提交。
    let mut modal_action: Option<SettingsAction> = None;
    widgets::modal_show(&ctx, modal_id, &anim, &palette, |ui| {
        ui.set_width(PLUGIN_CONFIG_WINDOW_WIDTH);
        ui.label(
            theme::rich(TextRole::CardTitle, &title)
                .strong()
                .color(palette.text),
        );
        ui.add_space(8.0);
        // 内容超高时在弹窗内滚动，保存按钮始终可达；高度不越过设置窗口内容区。
        let scroll_max_height = (page_max_height - 88.0).max(120.0);
        egui::ScrollArea::vertical()
            .max_height(scroll_max_height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                if summary.manifest.is_some() {
                    plugin_config_form(ui, summary, view, &mut modal_action);
                } else {
                    widgets::hint(ui, t("settings.plugins.config_none"));
                }
            });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button(t("settings.cancel")).clicked() {
                    widgets::request_modal_close(&ctx, modal_id, widgets::ModalCloseKind::Cancel);
                }
            });
        });
    });
    if !anim.closing && modal_action.is_some() {
        *action = modal_action;
    }
}

/// 配置表单：字段循环、保存/验证按钮、校验错误与多实例操作。
fn plugin_config_form(
    ui: &mut egui::Ui,
    summary: &PluginSummary,
    view: &mut SettingsView<'_>,
    action: &mut Option<SettingsAction>,
) {
    let palette = widgets::palette(ui);
    let Some(manifest) = &summary.manifest else {
        return;
    };
    // 宿主为所有插件注入「托盘监控预览默认展开」开关（已声明则不重复）。
    let schema = crate::ui::plugin_form::with_host_fields(&manifest.config);
    widgets::section(ui, t("settings.plugins.config"));
    let forms = &mut *view.plugins.forms;
    let form = forms.entry(summary.id.clone()).or_insert_with(|| {
        FormDraft::from_loaded(&schema, &summary.config, &summary.secret_present)
    });
    let error_id = ui.id().with(("plugin-save-errors", summary.id.as_str()));
    let mut changed = false;
    for field in &schema.fields {
        changed |= plugin_field(ui, &summary.id, field, form);
    }
    // 仅 Nacos / Jenkins 走「验证连接并保存」，其余插件保持原语义。
    let probe_supported = crate::core::plugins::probe::supports_probe(&summary.id);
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
            let clicked = widgets::primary_button_enabled(ui, button_text, !running).clicked();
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
                ui.label(theme::rich(TextRole::Secondary, t(outcome.label_key())).color(color));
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
                *action = Some(if probe_supported {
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
            *action = Some(SettingsAction::ClearPluginProbe(summary.id.clone()));
        }
    }
    if let Some(errors) = ui.data_mut(|data| data.get_temp::<Vec<String>>(error_id)) {
        for error in errors {
            ui.label(theme::rich(TextRole::Secondary, error).color(palette.danger));
        }
    }

    // 多实例：首个实例可「添加实例」；附加实例可重命名/删除。
    widgets::divider(ui);
    let is_extra_instance = summary.id != summary.plugin_id();
    ui.horizontal(|ui| {
        if !is_extra_instance {
            if ui.button(t("settings.plugins.add_instance")).clicked() {
                *action = Some(SettingsAction::AddPluginInstance(
                    summary.plugin_id().to_owned(),
                ));
            }
        } else if renaming_instance(ui).as_deref() == Some(summary.id.as_str()) {
            let mut buffer = ui
                .data(|data| data.get_temp::<String>(rename_buffer_id()))
                .unwrap_or_default();
            ui.label(theme::rich(
                TextRole::Secondary,
                t("settings.plugins.instance_name"),
            ));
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
                *action = Some(SettingsAction::RenamePluginInstance {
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
                    data.insert_temp(rename_buffer_id(), summary.name().to_owned());
                });
            }
            if ui.button(t("settings.plugins.delete_instance")).clicked() {
                *action = Some(SettingsAction::DeletePluginInstance(summary.id.clone()));
            }
        }
    });
}

/// 按字符数截断（一个汉字算 1 个），超出加省略号。
fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_owned()
    } else {
        let mut out: String = text.chars().take(max).collect();
        out.push('…');
        out
    }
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
                ui.label(theme::rich(TextRole::Body, &label).color(palette.text));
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
                // 1. 控件区与文本字段同为 320，输入框占满两个图标按钮之外的剩余宽度。
                widgets::row_control(ui, &label, help, PASSWORD_CONTROL_WIDTH, |ui| {
                    // 2. 默认明文；按住眼睛期间保持明文，松开恢复掩码。
                    let held = widgets::hold_icon_button(
                        ui,
                        ConsoleIcon::EyeOff.glyph(),
                        t("settings.plugins.show_password"),
                        palette.text_secondary,
                        18.0,
                    );
                    // 3. 清空按钮只在已保存时出现，输入框宽度须扣除它与间距，
                    //    否则三件总宽超出控件区会把整行撑出可用区。
                    let show_clear = form.secret_is_set(&field.key);
                    let gap = ui.spacing().item_spacing.x;
                    let clear_width = if show_clear { 18.0 + gap } else { 0.0 };
                    let edit_width = (PASSWORD_CONTROL_WIDTH - 18.0 - gap - clear_width).max(80.0);
                    let edit = egui::TextEdit::singleline(&mut text)
                        .password(!held)
                        .hint_text(hint)
                        .desired_width(edit_width);
                    if ui.add(edit).changed() {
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
                // 控件区与其他输入框同为 320，滚轮与拖拽值占满宽度，右缘对齐。
                widgets::row_control(ui, &label, help, 320.0, |ui| {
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

    /// 带多个长文本字段的插件，用于撑高配置弹窗。
    fn tall_config_summary(id: &str) -> PluginSummary {
        let fields = (0..12)
            .map(|index| {
                format!(r#"{{"key":"field{index}","label":"字段{index}","type":"textarea"}}"#)
            })
            .collect::<Vec<_>>()
            .join(",");
        let manifest = Manifest::from_json(
            format!(
                r#"{{
                  "id":"{id}","kind":"declarative","apiVersion":1,
                  "category":"other","name":"高表单","version":"1.0.0","interval":60,
                  "config":{{"fields":[{fields}]}},
                  "pipeline":{{"steps":[]}}}}"#
            )
            .as_bytes(),
        )
        .expect("manifest");
        PluginSummary {
            id: id.to_owned(),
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

    /// 插件页渲染输出：文字、矩形、文字颜色、动作与已创建草稿的插件 id。
    struct PluginsPageOutput {
        texts: Vec<(String, egui::Rect)>,
        rects: Vec<egui::Rect>,
        colors: Vec<(String, egui::Color32)>,
        action: Option<SettingsAction>,
        forms: Vec<String>,
    }

    /// 默认测试画布：足够高，配置弹窗不会被挤压。
    fn test_screen() -> egui::Rect {
        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 900.0))
    }

    /// 多帧驱动插件页：逐帧注入事件，收集最后一帧的文字、颜色与动作。
    fn drive_plugins_page(
        ctx: &egui::Context,
        plugins: &[PluginSummary],
        selected: Option<&str>,
        probe: PluginProbeView<'_>,
        screen: egui::Rect,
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
        let mut rects = Vec::new();
        let mut colors = Vec::new();
        for events in frames {
            let input = egui::RawInput {
                screen_rect: Some(screen),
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
            rects.clear();
            for clipped in &output.shapes {
                if let egui::epaint::Shape::Rect(rect) = &clipped.shape {
                    rects.push(rect.rect);
                }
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
            rects,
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
        // 1. 配置弹窗首次出现的一帧是 egui sizing pass，只计算尺寸不绘制内容。
        // 2. 空跑两帧让窗口尺寸与位置稳定，否则断言取不到弹窗内的控件。
        if selected.is_some() {
            drive_plugins_page(
                ctx,
                plugins,
                selected,
                probe,
                test_screen(),
                &[Vec::new(), Vec::new()],
            );
        }
        drive_plugins_page(ctx, plugins, selected, probe, test_screen(), &[events])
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

    /// 找到首个开关控件（34×20 胶囊）的中心。
    fn first_switch_center(output: &PluginsPageOutput) -> egui::Pos2 {
        output
            .rects
            .iter()
            .find(|rect| {
                (33.0..=35.0).contains(&rect.width()) && (19.0..=21.0).contains(&rect.height())
            })
            .map(|rect| rect.center())
            .expect("应渲染启用开关")
    }

    /// 点启用开关只切换启停，不打开配置弹窗。
    #[test]
    fn clicking_switch_only_toggles_enable() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let plugins = vec![configurable_summary("alpha.plugin", "甲插件", true)];
        let first = run_plugins_page(&ctx, &plugins, None, None, PluginProbeView::default());
        let target = first_switch_center(&first);
        let output = run_plugins_page(
            &ctx,
            &plugins,
            None,
            Some(target),
            PluginProbeView::default(),
        );
        assert_eq!(
            output.action,
            Some(SettingsAction::SetPluginEnabled {
                id: "alpha.plugin".to_owned(),
                enabled: false,
            }),
            "点开关只应产生启停动作，不应打开配置"
        );
        assert!(output.forms.is_empty(), "点开关不应创建配置表单");
    }

    /// 点齿轮只打开该插件的配置弹窗，不切换启用状态。
    #[test]
    fn clicking_gear_opens_only_that_plugin_config() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let plugins = vec![
            configurable_summary("alpha.plugin", "甲插件", true),
            configurable_summary("beta.plugin", "乙插件", false),
        ];
        let first = run_plugins_page(&ctx, &plugins, None, None, PluginProbeView::default());
        let gears: Vec<egui::Pos2> = first
            .texts
            .iter()
            .filter(|(text, rect)| {
                text.trim() == ConsoleIcon::Settings.glyph().to_string() && rect.left() > 200.0
            })
            .map(|(_, rect)| rect.center())
            .collect();
        assert_eq!(gears.len(), 2, "应渲染两个齿轮：{:?}", first.texts);
        let target = gears[1];
        let output = run_plugins_page(
            &ctx,
            &plugins,
            None,
            Some(target),
            PluginProbeView::default(),
        );
        assert_eq!(
            output.action,
            Some(SettingsAction::SelectPlugin(Some("beta.plugin".to_owned()))),
            "点击齿轮应打开该插件配置"
        );

        let (texts, action, forms) = plugins_page(&ctx, &plugins, Some("beta.plugin"), None);
        assert!(action.is_none());
        assert!(
            texts.iter().any(|(text, _)| text.trim() == "乙插件 地址"),
            "被点击插件应展示配置字段：{texts:?}"
        );
        assert!(
            !texts.iter().any(|(text, _)| text.trim() == "甲插件 地址"),
            "其余插件不应展示配置字段：{texts:?}"
        );
        assert_eq!(forms, vec!["beta.plugin".to_owned()]);
    }

    /// 卡片网格每行最多 3 张：同类插件前三个应同行。
    #[test]
    fn plugin_cards_use_three_columns() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let plugins = vec![
            configurable_summary("p.one", "插件一", true),
            configurable_summary("p.two", "插件二", true),
            configurable_summary("p.three", "插件三", true),
        ];
        let (texts, _, _) = plugins_page(&ctx, &plugins, None, None);
        let y_of = |name: &str| {
            texts
                .iter()
                .find(|(text, _)| text.trim() == name)
                .map(|(_, rect)| rect.center().y)
                .unwrap_or_else(|| panic!("缺少插件名 {name}：{texts:?}"))
        };
        assert!(
            (y_of("插件一") - y_of("插件二")).abs() < 1.0,
            "前两张卡片应同行：{texts:?}"
        );
        assert!(
            (y_of("插件一") - y_of("插件三")).abs() < 1.0,
            "三张卡片应同行：{texts:?}"
        );
    }

    /// 长插件名不得溢出卡片：名称文字右缘保持在窗口内。
    #[test]
    fn long_plugin_name_stays_inside_card() {
        let mut summary = demo_summary();
        summary.manifest.as_mut().expect("manifest").name =
            "一个名字非常长的插件用于验证标题不会被卡片边界截断或溢出".to_owned();
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let plugins = vec![summary];
        let (texts, _, _) = plugins_page(&ctx, &plugins, None, None);
        let name = texts
            .iter()
            .find(|(text, _)| text.starts_with("一个名字非常长的插件"))
            .map(|(_, rect)| *rect)
            .expect("找到长标题");
        assert!(name.width() > 0.0, "标题被压缩为零宽");
        assert!(name.right() <= 1200.0 - 8.0, "标题右缘溢出窗口：{name:?}");
    }

    /// 打开插件页（selected 为 None）时所有配置保持关闭，不创建表单草稿。
    #[test]
    fn plugin_config_closed_by_default() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let plugins = vec![
            configurable_summary("alpha.plugin", "甲插件", true),
            configurable_summary("beta.plugin", "乙插件", false),
        ];
        let (texts, action, forms) = plugins_page(&ctx, &plugins, None, None);
        assert!(action.is_none(), "首帧不应产生操作");
        assert!(
            !texts.iter().any(|(text, _)| text.trim() == "甲插件 地址"),
            "默认不应展示配置字段：{texts:?}"
        );
        assert!(
            !texts.iter().any(|(text, _)| text.trim() == "乙插件 地址"),
            "默认不应展示配置字段：{texts:?}"
        );
        assert!(forms.is_empty(), "未打开配置时不应创建表单草稿");
    }

    /// 密码字段：眼睛图标负责显示明文，扫把图标负责清除已保存密钥。
    #[test]
    fn password_field_has_eye_and_clear_icons() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let plugins = vec![password_summary("alpha.plugin", "甲插件")];
        let (texts, _, forms) = plugins_page(&ctx, &plugins, Some("alpha.plugin"), None);
        assert_eq!(forms, vec!["alpha.plugin".to_owned()]);
        assert!(
            texts.iter().any(|(text, _)| text.trim() == "\u{E738}"),
            "密码字段应渲染眼睛图标：{texts:?}"
        );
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
            test_screen(),
            &[click(), vec![egui::Event::Text("a".to_owned())]],
        );
        assert_eq!(
            output.action,
            Some(SettingsAction::ClearPluginProbe("nacos.monitor".to_owned())),
            "字段变更应清除陈旧验证结果"
        );
    }

    /// 配置弹窗内点击「取消」：先播退场动画（期间内容仍在、不发动作），结束后再收起并清空选中状态。
    #[test]
    fn closing_config_window_clears_selection() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let plugins = vec![configurable_summary("alpha.plugin", "甲插件", true)];
        let first = run_plugins_page(
            &ctx,
            &plugins,
            Some("alpha.plugin"),
            None,
            PluginProbeView::default(),
        );
        let cancel = first
            .texts
            .iter()
            .find(|(text, _)| text.trim() == t("settings.cancel"))
            .map(|(_, rect)| rect.center())
            .expect("找到取消按钮");
        let mut events = vec![egui::Event::PointerMoved(cancel)];
        for pressed in [true, false] {
            events.push(egui::Event::PointerButton {
                pos: cancel,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            });
        }
        let clicked = drive_plugins_page(
            &ctx,
            &plugins,
            Some("alpha.plugin"),
            PluginProbeView::default(),
            test_screen(),
            &[events],
        );
        assert_eq!(clicked.action, None, "点击取消帧只请求关闭，不立刻发动作");
        assert!(
            clicked
                .texts
                .iter()
                .any(|(text, _)| text.trim() == t("settings.cancel")),
            "退场动画期间弹窗内容仍应可见"
        );

        let mut finished = None;
        for _ in 0..16 {
            let frame = drive_plugins_page(
                &ctx,
                &plugins,
                Some("alpha.plugin"),
                PluginProbeView::default(),
                test_screen(),
                &[Vec::new()],
            );
            if frame.action.is_some() {
                finished = Some(frame);
                break;
            }
            assert!(
                frame
                    .texts
                    .iter()
                    .any(|(text, _)| text.trim() == t("settings.cancel")),
                "退场动画未结束前弹窗内容应继续呈现"
            );
        }
        let finished = finished.expect("退场动画结束后应发出 SelectPlugin(None)");
        assert_eq!(
            finished.action,
            Some(SettingsAction::SelectPlugin(None)),
            "退场结束后应清空选中状态"
        );
        assert!(
            !finished
                .texts
                .iter()
                .any(|(text, _)| text.trim() == t("settings.cancel")),
            "退场结束后弹窗内容应移除"
        );
    }

    fn click_at(pos: egui::Pos2) -> Vec<egui::Event> {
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
    }

    fn escape_event() -> egui::Event {
        egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// 弹窗期间存在全屏遮罩；点遮罩不关闭也不产生动作；背景控件被遮罩拦截点不到。
    #[test]
    fn config_modal_scrim_blocks_background_and_ignores_backdrop_click() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let plugins = vec![configurable_summary("alpha.plugin", "甲插件", true)];

        // 无弹窗时定位背景开关中心，作为「弹窗期间背景不可点」的靶点。
        let bare = run_plugins_page(&ctx, &plugins, None, None, PluginProbeView::default());
        let switch_center = first_switch_center(&bare);

        // 有弹窗：先空跑两帧让 Modal 完成 sizing pass 并稳定。
        let opened = drive_plugins_page(
            &ctx,
            &plugins,
            Some("alpha.plugin"),
            PluginProbeView::default(),
            test_screen(),
            &[Vec::new(), Vec::new()],
        );
        assert!(opened.action.is_none());
        let palette = crate::ui::theme::settings_palette(ctx.style().visuals.dark_mode);
        let screen = test_screen();
        // 弹窗期间应绘制全屏遮罩，颜色取 palette.scrim（终态不透明度）。
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                let dir = TempDir::new("plugins-modal-scrim-color");
                let paths = AppPaths::from_data_dir(dir.path().to_path_buf());
                let (history, _) = HistoryStore::load(&paths.history_file);
                let (todos, _) = TodoStore::load(&paths.todos_file);
                let settings = Settings::default();
                let update = UpdateStatus::default();
                let mut forms = BTreeMap::new();
                egui::CentralPanel::default().show(ctx, |ui| {
                    let mut view = SettingsView {
                        page: SettingsPage::Plugins,
                        settings: &settings,
                        status: None,
                        dnd_state: DndState::OFF,
                        clock: LocalClock::new(1_000_000, 18 * 60, 0),
                        plugins: PluginsView {
                            summaries: &plugins,
                            forms: &mut forms,
                            selected: Some("alpha.plugin"),
                            scroll_to_selected: false,
                            probe: PluginProbeView::default(),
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
                    let _ = crate::ui::settings::settings_page(ui, &mut view);
                });
            },
        );
        let full_screen_fills: Vec<egui::Color32> = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Rect(rect)
                    if rect.rect.width() >= screen.width() - 1.0
                        && rect.rect.height() >= screen.height() - 1.0 =>
                {
                    Some(rect.fill)
                }
                _ => None,
            })
            .collect();
        assert!(
            full_screen_fills.contains(&palette.scrim),
            "弹窗期间应绘制 palette.scrim 全屏遮罩：{full_screen_fills:?}"
        );

        // 点遮罩角落：不关闭、无动作。
        let corner_click = drive_plugins_page(
            &ctx,
            &plugins,
            Some("alpha.plugin"),
            PluginProbeView::default(),
            screen,
            &[click_at(egui::pos2(8.0, 8.0))],
        );
        assert_eq!(corner_click.action, None, "点遮罩不应产生动作");
        let still_open = drive_plugins_page(
            &ctx,
            &plugins,
            Some("alpha.plugin"),
            PluginProbeView::default(),
            screen,
            &[Vec::new()],
        );
        assert!(
            still_open
                .texts
                .iter()
                .any(|(text, _)| text.trim() == t("settings.cancel")),
            "点遮罩不应关闭弹窗"
        );

        // 点背景开关位置：被遮罩拦截，不得切换启停。
        let blocked_click = drive_plugins_page(
            &ctx,
            &plugins,
            Some("alpha.plugin"),
            PluginProbeView::default(),
            screen,
            &[click_at(switch_center)],
        );
        assert!(
            !matches!(
                blocked_click.action,
                Some(SettingsAction::SetPluginEnabled { .. })
            ),
            "弹窗期间背景开关不可点：{:?}",
            blocked_click.action
        );
        assert_eq!(blocked_click.action, None, "背景点击不应产生任何动作");
    }

    /// Esc 关闭配置弹窗：先退场，动画结束后发 SelectPlugin(None)。
    #[test]
    fn config_modal_escape_closes_after_exit_animation() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let plugins = vec![configurable_summary("alpha.plugin", "甲插件", true)];
        let opened = run_plugins_page(
            &ctx,
            &plugins,
            Some("alpha.plugin"),
            None,
            PluginProbeView::default(),
        );
        assert!(opened
            .texts
            .iter()
            .any(|(text, _)| text.trim() == t("settings.cancel")));

        let esc_frame = drive_plugins_page(
            &ctx,
            &plugins,
            Some("alpha.plugin"),
            PluginProbeView::default(),
            test_screen(),
            &[vec![escape_event()]],
        );
        assert_eq!(esc_frame.action, None, "Esc 帧只发起退场，不立刻发动作");

        let mut finished = None;
        for _ in 0..16 {
            let frame = drive_plugins_page(
                &ctx,
                &plugins,
                Some("alpha.plugin"),
                PluginProbeView::default(),
                test_screen(),
                &[Vec::new()],
            );
            if frame.action.is_some() {
                finished = Some(frame);
                break;
            }
        }
        let finished = finished.expect("Esc 退场结束后应发出 SelectPlugin(None)");
        assert_eq!(finished.action, Some(SettingsAction::SelectPlugin(None)));
    }

    /// 矮屏下配置弹窗被限制在设置窗口内，保存按钮可滚动进入可视区。
    #[test]
    fn config_window_scrolls_save_button_into_view_on_short_screen() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let plugins = vec![tall_config_summary("tall.plugin")];
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 480.0));

        let first = drive_plugins_page(
            &ctx,
            &plugins,
            Some("tall.plugin"),
            PluginProbeView::default(),
            screen,
            &[vec![], vec![], vec![]],
        );
        assert!(
            first
                .texts
                .iter()
                .all(|(text, _)| text.trim() != t("settings.plugins.save")),
            "矮屏下保存按钮初始应被裁剪而不可见：{:?}",
            first.texts
        );

        let center = screen.center();
        let mut frames: Vec<Vec<egui::Event>> = vec![vec![egui::Event::PointerMoved(center)]];
        // 字号阶梯调整后弹窗内容略高，滚动帧数留足余量直到触底。
        for _ in 0..16 {
            frames.push(vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -300.0),
                modifiers: egui::Modifiers::default(),
            }]);
        }
        // 末帧空跑，让上一帧的增量计入 smooth_scroll_delta。
        frames.push(Vec::new());
        let output = drive_plugins_page(
            &ctx,
            &plugins,
            Some("tall.plugin"),
            PluginProbeView::default(),
            screen,
            &frames,
        );
        let save = output
            .texts
            .iter()
            .find(|(text, _)| text.trim() == t("settings.plugins.save"))
            .map(|(_, rect)| *rect)
            .expect("滚动后保存按钮应进入弹窗可视区");
        assert!(
            // 无头测试的嵌套面板 max_rect 略大于 screen（egui 锚点取面板中心），允许 2px 取整误差。
            screen.expand(2.0).contains_rect(save),
            "滚动后保存按钮应完整落在可视区内：{save:?}"
        );
    }

    /// 禁用插件仍可打开配置弹窗：启用状态与配置入口解耦。
    #[test]
    fn disabled_plugin_can_open_config() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let plugins = vec![configurable_summary("alpha.plugin", "甲插件", false)];
        let (texts, _, forms) = plugins_page(&ctx, &plugins, Some("alpha.plugin"), None);
        assert!(
            texts.iter().any(|(text, _)| text.trim() == "甲插件 地址"),
            "禁用插件仍应展示配置字段"
        );
        assert_eq!(forms, vec!["alpha.plugin".to_owned()]);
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
