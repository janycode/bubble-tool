//! 「按键提示」页：全局开关、四项预设与自定义组合键规则。

use eframe::egui::{self, RichText};

use crate::core::config::{KeyHintPreset, KEYHINT_CUSTOM_RULES_MAX};
use crate::core::keyhint::Chord;
use crate::i18n::t;
use crate::ui::settings::widgets;
use crate::ui::settings::{SettingsAction, SettingsView};

pub(crate) fn body(ui: &mut egui::Ui, view: &SettingsView<'_>) -> Option<SettingsAction> {
    let mut action = None;
    let mut remove = None;
    let keyhint = &view.settings.keyhint;
    let palette = widgets::palette(ui);

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            widgets::card(ui, |ui| {
                let mut enabled = keyhint.enabled;
                widgets::row(
                    ui,
                    t("settings.keyhint.enabled"),
                    t("settings.keyhint.global_hint"),
                    |ui| {
                        if widgets::switch(ui, &mut enabled).changed() {
                            action = Some(SettingsAction::SetKeyHintEnabled(enabled));
                        }
                    },
                );
                widgets::hint(ui, t("settings.keyhint.hint"));
            });

            widgets::card(ui, |ui| {
                widgets::section(ui, t("settings.keyhint.presets"));
                for preset in KeyHintPreset::ALL {
                    let preset_settings = keyhint.preset(preset);
                    let mut checked = preset_settings.enabled;
                    widgets::row_control_grid(
                        ui,
                        t(preset.label_key()),
                        if preset.has_toggle_state() {
                            t("settings.keyhint.state_hint")
                        } else {
                            ""
                        },
                        // 220 输入框 + 8 间距 + 34 开关 + 8 行尾间距：控件区宽度取实际内容宽度，
                        // 否则每行会溢出 8pt 并逐行累积，把卡片撑出窗口右缘。
                        270.0,
                        |ui| {
                            if let Some(text) = widgets::text_editor(
                                ui,
                                &format!("keyhint-preset-{preset:?}"),
                                &preset_settings.text,
                                t("settings.keyhint.text_hint"),
                                220.0,
                            ) {
                                action =
                                    Some(SettingsAction::SetKeyHintPresetText { preset, text });
                            }
                            if widgets::switch(ui, &mut checked).changed() {
                                action = Some(SettingsAction::SetKeyHintPresetEnabled {
                                    preset,
                                    enabled: checked,
                                });
                            }
                        },
                    );
                    widgets::divider(ui);
                }
            });

            widgets::card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(t("settings.keyhint.custom"))
                            .size(13.0)
                            .color(palette.text),
                    );
                    ui.label(
                        RichText::new(format!(
                            "{}/{}",
                            keyhint.custom.len(),
                            KEYHINT_CUSTOM_RULES_MAX
                        ))
                        .size(11.5)
                        .color(palette.hint),
                    );
                });
                widgets::hint(ui, t("settings.keyhint.custom_hint"));

                for (index, rule) in keyhint.custom.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if let Some(chord) = widgets::text_editor(
                            ui,
                            &format!("keyhint-chord-{index}"),
                            &rule.chord,
                            t("settings.keyhint.custom_chord_hint"),
                            150.0,
                        ) {
                            action = Some(SettingsAction::UpdateKeyHintCustom {
                                index,
                                chord,
                                text: rule.text.clone(),
                            });
                        }
                        if let Some(text) = widgets::text_editor(
                            ui,
                            &format!("keyhint-custom-text-{index}"),
                            &rule.text,
                            t("settings.keyhint.text_hint"),
                            170.0,
                        ) {
                            action = Some(SettingsAction::UpdateKeyHintCustom {
                                index,
                                chord: rule.chord.clone(),
                                text,
                            });
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if widgets::danger_button(ui, t("settings.keyhint.custom_remove"))
                                .clicked()
                            {
                                remove = Some(index);
                            }
                        });
                    });
                    if Chord::parse(&rule.chord).is_none() || rule.text.trim().is_empty() {
                        ui.label(
                            RichText::new(t("settings.keyhint.custom_invalid"))
                                .size(11.5)
                                .color(palette.warning),
                        );
                    }
                    widgets::divider(ui);
                }

                if keyhint.custom.len() >= KEYHINT_CUSTOM_RULES_MAX {
                    widgets::hint(ui, t("settings.keyhint.custom_full"));
                } else if widgets::primary_button(ui, t("settings.keyhint.custom_add")).clicked() {
                    action = Some(SettingsAction::AddKeyHintCustom);
                }

                widgets::divider(ui);
                widgets::hint(ui, t("settings.keyhint.throttle_hint"));
                ui.label(
                    RichText::new(t("settings.keyhint.admin_hint"))
                        .size(11.5)
                        .color(palette.warning),
                );
            });
        });

    // 删除优先：同帧里其他行的编辑不应覆盖删除动作。
    remove.map(SettingsAction::RemoveKeyHintCustom).or(action)
}
