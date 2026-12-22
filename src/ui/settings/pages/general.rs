//! 「通用」页：启动与通知测试。

use eframe::egui::{self, vec2, Align, Color32, CornerRadius, FontId, Layout, Sense};

use crate::core::config::MotionPreference;
use crate::core::notify::channel::ChannelPreference;
use crate::i18n::t;
use crate::ui::settings::widgets;
use crate::ui::settings::{SettingsAction, SettingsView};
use crate::ui::theme::{self, TextRole};

/// 内容区宽度达到该阈值时启用「设置列 + 右侧预览栏」两栏布局（对应窗口宽度约 ≥1200）。
const RAIL_MIN_AVAILABLE_WIDTH: f32 = 880.0;
/// 右侧预览栏宽度。
const RAIL_WIDTH: f32 = 336.0;
/// 设置列与右侧预览栏的间距。
const RAIL_GAP: f32 = 20.0;

pub(crate) fn body(ui: &mut egui::Ui, view: &SettingsView<'_>) -> Option<SettingsAction> {
    let mut action = None;
    let settings = view.settings;
    let show_rail = ui.available_width() >= RAIL_MIN_AVAILABLE_WIDTH;

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if show_rail {
                let total = ui.available_width();
                let left_width = (total - RAIL_WIDTH - RAIL_GAP).max(360.0);
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(
                        vec2(left_width, 0.0),
                        Layout::top_down(Align::LEFT),
                        |ui| {
                            ui.set_width(left_width);
                            settings_column(ui, view, settings, &mut action);
                        },
                    );
                    ui.add_space(RAIL_GAP);
                    ui.allocate_ui_with_layout(
                        vec2(RAIL_WIDTH, 0.0),
                        Layout::top_down(Align::LEFT),
                        |ui| {
                            ui.set_width(RAIL_WIDTH);
                            preview_rail(ui);
                        },
                    );
                });
            } else {
                settings_column(ui, view, settings, &mut action);
            }
        });

    action
}

/// 设置列：启动 / 动效偏好与通知测试卡片。
fn settings_column(
    ui: &mut egui::Ui,
    view: &SettingsView<'_>,
    settings: &crate::core::config::Settings,
    action: &mut Option<SettingsAction>,
) {
    // 启动
    widgets::card(ui, |ui| {
        let mut autostart = settings.general.autostart;
        widgets::row(
            ui,
            t("settings.general.autostart"),
            t("settings.general.autostart_hint"),
            |ui| {
                if widgets::switch(ui, &mut autostart).changed() {
                    *action = Some(SettingsAction::SetAutostart(autostart));
                }
            },
        );
        widgets::divider(ui);
        let mut motion = settings.motion;
        widgets::row_control(
            ui,
            t("settings.general.motion"),
            t("settings.general.motion_hint"),
            204.0,
            |ui| {
                let options: Vec<(MotionPreference, &'static str)> = MotionPreference::ALL
                    .iter()
                    .map(|preference| (*preference, t(preference.label_key())))
                    .collect();
                if widgets::segmented(ui, &mut motion, &options, 64.0) {
                    *action = Some(SettingsAction::SetMotionPreference(motion));
                }
            },
        );
    });

    // 通知测试
    widgets::card(ui, |ui| {
        widgets::section(ui, t("settings.group.test"));
        let mut channel = settings.notification.test_channel;
        widgets::row_control(
            ui,
            t("settings.notification.channel"),
            t("settings.notification.channel_hint"),
            170.0,
            |ui| {
                egui::ComboBox::from_id_salt("test-source-channel")
                    .selected_text(t(channel.label_key()))
                    .width(170.0)
                    .show_ui(ui, |ui| {
                        for option in ChannelPreference::ALL {
                            ui.selectable_value(&mut channel, option, t(option.label_key()));
                        }
                    });
            },
        );
        if channel != settings.notification.test_channel {
            *action = Some(SettingsAction::SetTestChannel(channel));
        }
        let mut toast_silent = settings.notification.toast_silent;
        widgets::row(
            ui,
            t("settings.notification.toast_silent"),
            t("settings.notification.toast_silent_hint"),
            |ui| {
                if widgets::switch(ui, &mut toast_silent).changed() {
                    *action = Some(SettingsAction::SetToastSilent(toast_silent));
                }
            },
        );
        widgets::divider(ui);
        ui.horizontal_wrapped(|ui| {
            if widgets::primary_button(ui, t("settings.notification.send_test")).clicked() {
                *action = Some(SettingsAction::SendTestNotification);
            }
        });
        widgets::hint(ui, t("settings.notification.test_hint"));
    });

    let _ = view;
    widgets::hint(ui, t("settings.close_hint"));
}

/// 通用页右侧预览栏（概念图 C1）：窗口预览卡 + 品牌卡；宽度不足时折叠。
fn preview_rail(ui: &mut egui::Ui) {
    let palette = widgets::palette(ui);
    widgets::card(ui, |ui| {
        ui.label(
            theme::rich(TextRole::CardTitle, t("settings.general.preview_card"))
                .strong()
                .color(palette.text),
        );
        ui.add_space(2.0);
        preview_illustration(ui, &palette);
    });
    widgets::raised_card(ui, |ui| {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::hover());
            let center = rect.center();
            ui.painter().circle_filled(center, 15.0, palette.accent);
            ui.painter().circle_filled(
                center + vec2(-4.0, -5.0),
                5.0,
                Color32::from_rgba_unmultiplied(255, 255, 255, 160),
            );
            ui.painter()
                .circle_filled(center + vec2(1.5, 8.0), 5.5, palette.accent);
            ui.add_space(2.0);
            ui.vertical(|ui| {
                ui.label(
                    theme::rich(TextRole::CardTitle, t("settings.general.brand_title"))
                        .strong()
                        .color(palette.text),
                );
                ui.label(
                    theme::rich(TextRole::Secondary, t("settings.general.brand_subtitle"))
                        .color(palette.hint),
                );
            });
        });
    });
}

/// 通用页右栏的迷你桌面窗口示意图：深色桌面 + 居中的泡泡工具窗口缩略图。
fn preview_illustration(ui: &mut egui::Ui, palette: &theme::SettingsPalette) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 196.0), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let painter = ui.painter();
    let clip = painter.with_clip_rect(rect);
    // 桌面底：蓝黑渐变块 + 远山剪影。
    clip.rect_filled(rect, CornerRadius::same(10), Color32::from_rgb(17, 23, 33));
    clip.circle_filled(
        rect.left_top() + vec2(width * 0.78, 30.0),
        82.0,
        Color32::from_rgba_unmultiplied(62, 163, 248, 26),
    );
    let mountain = vec![
        rect.left_bottom() + vec2(0.0, 0.0),
        rect.left_bottom() + vec2(width * 0.24, -46.0),
        rect.left_bottom() + vec2(width * 0.42, -18.0),
        rect.left_bottom() + vec2(width * 0.58, -52.0),
        rect.left_bottom() + vec2(width * 0.82, -20.0),
        rect.left_bottom() + vec2(width, -38.0),
        rect.right_bottom(),
    ];
    clip.add(egui::Shape::convex_polygon(
        mountain,
        Color32::from_rgb(22, 31, 45),
        egui::Stroke::NONE,
    ));

    // 迷你主窗口。
    let window =
        egui::Rect::from_center_size(rect.center() + vec2(0.0, 2.0), vec2(width * 0.78, 132.0));
    clip.rect_filled(
        window.expand(2.0),
        CornerRadius::same(12),
        Color32::from_black_alpha(70),
    );
    clip.rect(
        window,
        CornerRadius::same(10),
        Color32::from_rgb(29, 29, 32),
        egui::Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 22)),
        egui::StrokeKind::Inside,
    );
    let header = egui::Rect::from_min_size(window.min, vec2(window.width(), 28.0));
    clip.rect_filled(
        header,
        CornerRadius {
            nw: 10,
            ne: 10,
            sw: 0,
            se: 0,
        },
        Color32::from_rgb(35, 35, 38),
    );
    clip.circle_filled(header.left_center() + vec2(16.0, 0.0), 6.0, palette.accent);
    clip.text(
        header.left_center() + vec2(28.0, 0.0),
        egui::Align2::LEFT_CENTER,
        "泡泡工具",
        FontId::proportional(10.5),
        palette.text,
    );
    // 搜索条。
    let search = egui::Rect::from_min_size(
        window.min + vec2(18.0, 42.0),
        vec2(window.width() - 36.0, 16.0),
    );
    clip.rect_filled(search, CornerRadius::same(8), Color32::from_rgb(25, 25, 28));
    // 四枚彩色快捷图标。
    let icon_colors = [
        palette.accent,
        palette.success,
        palette.warning,
        palette.danger,
    ];
    let icon_y = search.bottom() + 22.0;
    let icon_gap = (window.width() - 36.0 - 4.0 * 22.0) / 3.0;
    for (index, color) in icon_colors.iter().enumerate() {
        let center = egui::pos2(
            search.left() + 11.0 + index as f32 * (22.0 + icon_gap),
            icon_y,
        );
        clip.rect_filled(
            egui::Rect::from_center_size(center, vec2(22.0, 22.0)),
            CornerRadius::same(6),
            widgets::tint(*color, 52),
        );
        clip.circle_filled(center, 4.0, *color);
    }
    // 窗口内两张状态小卡。
    let card_y = icon_y + 22.0;
    let card_w = (window.width() - 44.0) / 2.0;
    for index in 0..2 {
        let card_rect = egui::Rect::from_min_size(
            egui::pos2(window.left() + 18.0 + index as f32 * (card_w + 8.0), card_y),
            vec2(card_w, 32.0),
        );
        clip.rect_filled(
            card_rect,
            CornerRadius::same(6),
            Color32::from_rgb(38, 38, 43),
        );
        clip.rect_filled(
            egui::Rect::from_min_size(card_rect.min + vec2(8.0, 8.0), vec2(card_w * 0.55, 5.0)),
            CornerRadius::same(2),
            Color32::from_rgb(160, 160, 168),
        );
        clip.rect_filled(
            egui::Rect::from_min_size(card_rect.min + vec2(8.0, 18.0), vec2(card_w * 0.78, 4.0)),
            CornerRadius::same(2),
            Color32::from_rgb(92, 92, 100),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::config::{AppPaths, Settings};
    use crate::core::dnd::{DndState, LocalClock};
    use crate::core::history::HistoryStore;
    use crate::core::todos::TodoStore;
    use crate::core::updater::UpdateStatus;
    use crate::test_support::TempDir;
    use crate::ui::settings::{
        HistoryView, MarketplaceView, MiniBarStatusView, PluginProbeView, PluginsView,
        SettingsPage, SettingsView, UpdateView,
    };
    use std::collections::BTreeMap;

    /// 绘制通用页并收集可见文字；传入点击坐标时同时返回按钮产生的操作。
    fn general_page_texts(
        ctx: &egui::Context,
        click: Option<egui::Pos2>,
    ) -> (Vec<(String, egui::Rect)>, Option<SettingsAction>) {
        let dir = TempDir::new("general-page");
        let paths = AppPaths::from_data_dir(dir.path().to_path_buf());
        let (history, _) = HistoryStore::load(&paths.history_file);
        let (todos, _) = TodoStore::load(&paths.todos_file);
        let settings = Settings::default();
        let update = UpdateStatus::default();
        let mut forms = BTreeMap::new();
        let view = SettingsView {
            page: SettingsPage::General,
            settings: &settings,
            status: None,
            dnd_state: DndState::OFF,
            clock: LocalClock::new(1_000_000, 18 * 60, 0),
            plugins: PluginsView {
                summaries: &[],
                forms: &mut forms,
                selected: None,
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
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(520.0, 900.0),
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
                action = body(ui, &view);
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
        (texts, action)
    }

    #[test]
    fn general_page_shows_only_one_test_notification_button() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let (texts, _) = general_page_texts(&ctx, None);
        let count = |key: &'static str| {
            texts
                .iter()
                .filter(|(text, _)| text.trim() == t(key))
                .count()
        };
        assert_eq!(
            count("settings.notification.send_test"),
            1,
            "通用页只保留一个发送测试通知按钮"
        );
        for label in ["系统通知测试", "合并演示", "冷却演示", "排队/溢出演示"] {
            assert_eq!(
                texts
                    .iter()
                    .filter(|(text, _)| text.trim() == label)
                    .count(),
                0,
                "通用页不应显示演示入口：{label}"
            );
        }
    }

    #[test]
    fn general_page_hides_data_and_logs_paths() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let (texts, _) = general_page_texts(&ctx, None);
        for label in ["数据与日志", "数据目录", "日志目录", "打开"] {
            assert!(
                texts.iter().all(|(text, _)| text.trim() != label),
                "通用页不应显示目录入口：{label}"
            );
        }
    }

    #[test]
    fn general_page_hides_dnd_card() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let (texts, _) = general_page_texts(&ctx, None);
        for key in [
            "settings.dnd",
            "settings.dnd.status",
            "settings.dnd.schedule_enabled",
            "settings.dnd.resume",
        ] {
            assert!(
                texts.iter().all(|(text, _)| text.trim() != t(key)),
                "通用页不应再显示免打扰：{key}"
            );
        }
    }

    #[test]
    fn general_page_shows_motion_preference_and_clicking_changes_it() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let (texts, _) = general_page_texts(&ctx, None);
        for key in [
            "settings.general.motion",
            "settings.general.motion.full",
            "settings.general.motion.system",
            "settings.general.motion.reduced",
        ] {
            assert!(
                texts.iter().any(|(text, _)| text.trim() == t(key)),
                "通用页应显示动效偏好：{key}"
            );
        }
        let (_, rect) = texts
            .iter()
            .find(|(text, _)| text.trim() == t("settings.general.motion.system"))
            .expect("应绘制跟随系统选项");
        let (_, action) = general_page_texts(&ctx, Some(rect.center()));
        assert_eq!(
            action,
            Some(SettingsAction::SetMotionPreference(
                MotionPreference::System
            )),
            "点击未选中的选项应发出动效偏好变更"
        );
    }

    #[test]
    fn test_notification_button_sends_test_notification() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let (texts, _) = general_page_texts(&ctx, None);
        let (_, rect) = texts
            .iter()
            .find(|(text, _)| text.trim() == t("settings.notification.send_test"))
            .expect("应绘制发送测试通知按钮");
        let (_, action) = general_page_texts(&ctx, Some(rect.center()));
        assert_eq!(
            action,
            Some(SettingsAction::SendTestNotification),
            "点击按钮应发出测试通知"
        );
    }
}
