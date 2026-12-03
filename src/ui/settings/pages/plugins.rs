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

                        // 配置默认折叠：仅选中的卡片渲染配置表单，其余保持收起。
                        if !is_selected {
                            return;
                        }
                        let Some(manifest) = &summary.manifest else {
                            return;
                        };
                        if manifest.config.fields.is_empty() {
                            return;
                        }
                        widgets::section(ui, t("settings.plugins.config"));
                        let form = forms.entry(summary.id.clone()).or_insert_with(|| {
                            FormDraft::from_loaded(
                                &manifest.config,
                                &summary.config,
                                &summary.secret_present,
                            )
                        });
                        let error_id = ui.id().with(("plugin-save-errors", summary.id.as_str()));
                        let mut changed = false;
                        for field in &manifest.config.fields {
                            changed |= plugin_field(ui, &summary.id, field, form);
                        }
                        if widgets::primary_button(ui, t("settings.plugins.save")).clicked() {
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
    use crate::core::config::{AppPaths, Settings};
    use crate::core::dnd::{DndState, LocalClock};
    use crate::core::history::HistoryStore;
    use crate::core::plugins::manifest::Manifest;
    use crate::core::plugins::runtime::PluginSummary;
    use crate::core::todos::TodoStore;
    use crate::core::updater::UpdateStatus;
    use crate::test_support::TempDir;
    use crate::ui::settings::{
        HistoryView, MarketplaceView, MiniBarStatusView, PluginsView, SettingsPage, SettingsView,
        UpdateView,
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
        let manifest = Manifest::from_json(
            format!(
                r#"{{
                  "id":"{id}","kind":"declarative","apiVersion":1,
                  "name":"{name}","version":"1.0.0","interval":60,
                  "config":{{"fields":[
                    {{"key":"endpoint","label":"{name} 地址","type":"text"}}
                  ]}},
                  "pipeline":{{"steps":[]}}}}"#
            )
            .as_bytes(),
        )
        .expect("manifest");
        PluginSummary {
            id: id.to_owned(),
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

    fn count_text(texts: &[(String, egui::Rect)], needle: &str) -> usize {
        texts
            .iter()
            .filter(|(text, _)| text.trim() == needle)
            .count()
    }

    /// 绘制插件页并收集文字与矩形；`click` 传入时模拟一次左键点击。
    /// 同时返回已创建配置草稿的插件 ID，用于判断哪些卡片处于展开态。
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
        let dir = TempDir::new("plugins-page");
        let paths = AppPaths::from_data_dir(dir.path().to_path_buf());
        let (history, _) = HistoryStore::load(&paths.history_file);
        let (todos, _) = TodoStore::load(&paths.todos_file);
        let settings = Settings::default();
        let update = UpdateStatus::default();
        let mut forms = BTreeMap::new();
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 900.0),
            )),
            ..Default::default()
        };
        if let Some(pos) = click {
            input.events.push(egui::Event::PointerMoved(pos));
            for pressed in [true, false] {
                input.events.push(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::default(),
                });
            }
        }
        let mut action = None;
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
                    },
                    marketplace: MarketplaceView {
                        listings: &[],
                        auto_update: false,
                        busy: false,
                        error: None,
                        pending: None,
                        confirm_uninstall: None,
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
        let mut texts = Vec::new();
        for clipped in &output.shapes {
            if let egui::epaint::Shape::Text(shape) = &clipped.shape {
                texts.push((
                    shape.galley.text().to_owned(),
                    shape.galley.rect.translate(shape.pos.to_vec2()),
                ));
            }
        }
        (texts, action, forms.keys().cloned().collect())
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
}
