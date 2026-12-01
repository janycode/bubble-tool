//! 设置窗口的通用页与外观页。

use eframe::egui::{self, vec2, CornerRadius, RichText, Sense, Stroke, StrokeKind};

use crate::core::config::{
    AppPaths, Settings, OPACITY_PERCENT_MAX, OPACITY_PERCENT_MIN, WARNING_SECONDS_MAX,
    WARNING_SECONDS_MIN,
};
use crate::core::dnd::{self, DndState, LocalClock};
use crate::i18n::t;
use crate::ui::bubble::layout::Anchor;

/// 九宫格选择器的单格边长与格间距（逻辑点）。
const ANCHOR_CELL: f32 = 34.0;
const ANCHOR_GAP: f32 = 6.0;
/// 格内迷你气泡尺寸与内缩，用于预览真实停靠位置。
const ANCHOR_MINI: egui::Vec2 = vec2(12.0, 7.0);
const ANCHOR_MINI_INSET: f32 = 4.0;

/// 设置页返回的操作，由 `BubbleApp` 执行副作用（写注册表、落盘、打开目录、发通知）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsAction {
    SetAutostart(bool),
    SetAnchor(Anchor),
    SetFollowCursorMonitor(bool),
    SetOpacity(u8),
    SetWarningSeconds(u8),
    ResumeDnd,
    SetDndScheduleEnabled(bool),
    SetDndScheduleStart(u16),
    SetDndScheduleEnd(u16),
    OpenDataDir,
    OpenLogsDir,
    SendTestNotification,
    SendMergeDemo,
    SendCooldownDemo,
    SendQueueDemo,
}

/// 绘制设置页：应用名与版本、开机自启、气泡外观、免打扰、通知演示与数据目录。
///
/// 页面内容可能超过默认窗口高度，统一放进纵向滚动区。
pub fn general_page(
    ui: &mut egui::Ui,
    settings: &Settings,
    paths: &AppPaths,
    dnd_state: DndState,
    clock: LocalClock,
    status: Option<(&str, bool)>,
) -> Option<SettingsAction> {
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            page_body(ui, settings, paths, dnd_state, clock, status)
        })
        .inner
}

fn page_body(
    ui: &mut egui::Ui,
    settings: &Settings,
    paths: &AppPaths,
    dnd_state: DndState,
    clock: LocalClock,
    status: Option<(&str, bool)>,
) -> Option<SettingsAction> {
    let mut action = None;

    ui.horizontal(|ui| {
        ui.heading(t("app.name"));
        ui.add_space(8.0);
        ui.label(
            RichText::new(format!(
                "{} {}",
                t("settings.version"),
                env!("CARGO_PKG_VERSION")
            ))
            .weak(),
        );
    });
    ui.separator();
    ui.heading(t("settings.general"));
    ui.add_space(4.0);

    let mut autostart = settings.general.autostart;
    if ui
        .checkbox(&mut autostart, t("settings.general.autostart"))
        .changed()
    {
        action = Some(SettingsAction::SetAutostart(autostart));
    }
    ui.label(
        RichText::new(t("settings.general.autostart_hint"))
            .weak()
            .small(),
    );
    ui.add_space(12.0);

    ui.heading(t("settings.appearance"));
    ui.add_space(4.0);
    ui.label(t("settings.appearance.anchor"));
    if let Some(anchor) = anchor_picker(ui, settings.appearance.anchor) {
        action = Some(SettingsAction::SetAnchor(anchor));
    }
    ui.label(
        RichText::new(t("settings.appearance.anchor_hint"))
            .weak()
            .small(),
    );
    ui.add_space(8.0);

    let mut follow_cursor = settings.appearance.follow_cursor_monitor;
    if ui
        .checkbox(
            &mut follow_cursor,
            t("settings.appearance.follow_cursor_monitor"),
        )
        .changed()
    {
        action = Some(SettingsAction::SetFollowCursorMonitor(follow_cursor));
    }
    ui.label(
        RichText::new(t("settings.appearance.follow_cursor_hint"))
            .weak()
            .small(),
    );
    ui.add_space(8.0);

    ui.label(t("settings.appearance.opacity"));
    if let Some(opacity) = slider_u8(
        ui,
        "opacity",
        settings.appearance.opacity_percent,
        OPACITY_PERCENT_MIN..=OPACITY_PERCENT_MAX,
        t("unit.percent"),
    ) {
        action = Some(SettingsAction::SetOpacity(opacity));
    }
    ui.label(
        RichText::new(t("settings.appearance.opacity_hint"))
            .weak()
            .small(),
    );
    ui.add_space(8.0);

    ui.label(t("settings.appearance.warning_duration"));
    if let Some(seconds) = slider_u8(
        ui,
        "warning-seconds",
        settings.appearance.warning_seconds,
        WARNING_SECONDS_MIN..=WARNING_SECONDS_MAX,
        &format!(" {}", t("unit.seconds")),
    ) {
        action = Some(SettingsAction::SetWarningSeconds(seconds));
    }
    ui.label(
        RichText::new(t("settings.appearance.warning_duration_hint"))
            .weak()
            .small(),
    );
    ui.add_space(12.0);

    ui.heading(t("settings.dnd"));
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(t("settings.dnd.status"));
        if dnd_state.paused_manual {
            let until = settings.dnd.manual_until.unwrap_or_default();
            let label = format!(
                "{} {}",
                t("settings.dnd.paused_until"),
                dnd::format_minutes(dnd::local_minute_of_epoch(clock, until))
            );
            ui.colored_label(egui::Color32::from_rgb(210, 140, 40), label);
            if ui.button(t("settings.dnd.resume")).clicked() {
                action = Some(SettingsAction::ResumeDnd);
            }
        } else {
            ui.label(t("settings.dnd.not_paused"));
        }
    });
    if dnd_state.in_schedule {
        ui.colored_label(
            egui::Color32::from_rgb(210, 140, 40),
            t("settings.dnd.in_schedule"),
        );
    }
    ui.add_space(8.0);

    let mut schedule_enabled = settings.dnd.schedule.enabled;
    if ui
        .checkbox(&mut schedule_enabled, t("settings.dnd.schedule_enabled"))
        .changed()
    {
        action = Some(SettingsAction::SetDndScheduleEnabled(schedule_enabled));
    }
    ui.horizontal(|ui| {
        ui.label(t("settings.dnd.schedule_start"));
        if let Some(minutes) =
            time_of_day_editor(ui, "dnd-start", settings.dnd.schedule.start_minutes)
        {
            action = Some(SettingsAction::SetDndScheduleStart(minutes));
        }
        ui.add_space(8.0);
        ui.label(t("settings.dnd.schedule_end"));
        if let Some(minutes) = time_of_day_editor(ui, "dnd-end", settings.dnd.schedule.end_minutes)
        {
            action = Some(SettingsAction::SetDndScheduleEnd(minutes));
        }
    });
    ui.label(
        RichText::new(t("settings.dnd.schedule_hint"))
            .weak()
            .small(),
    );
    ui.add_space(12.0);

    ui.heading(t("settings.notification"));
    ui.add_space(4.0);
    if ui.button(t("settings.notification.send_test")).clicked() {
        action = Some(SettingsAction::SendTestNotification);
    }
    ui.label(
        RichText::new(t("settings.notification.test_hint"))
            .weak()
            .small(),
    );
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        if ui.button(t("settings.notification.merge_demo")).clicked() {
            action = Some(SettingsAction::SendMergeDemo);
        }
        if ui
            .button(t("settings.notification.cooldown_demo"))
            .clicked()
        {
            action = Some(SettingsAction::SendCooldownDemo);
        }
        if ui.button(t("settings.notification.queue_demo")).clicked() {
            action = Some(SettingsAction::SendQueueDemo);
        }
    });
    ui.label(
        RichText::new(t("settings.notification.demo_hint"))
            .weak()
            .small(),
    );
    ui.add_space(12.0);

    egui::Grid::new("bubble-tool-settings-paths")
        .num_columns(3)
        .spacing([10.0, 8.0])
        .show(ui, |ui| {
            ui.label(t("settings.general.data_dir"));
            ui.add(
                egui::Label::new(RichText::new(paths.data_dir.display().to_string()).monospace())
                    .truncate(),
            );
            if ui.button(t("settings.open")).clicked() {
                action = Some(SettingsAction::OpenDataDir);
            }
            ui.end_row();

            ui.label(t("settings.general.logs_dir"));
            ui.add(
                egui::Label::new(RichText::new(paths.logs_dir.display().to_string()).monospace())
                    .truncate(),
            );
            if ui.button(t("settings.open")).clicked() {
                action = Some(SettingsAction::OpenLogsDir);
            }
            ui.end_row();
        });

    ui.add_space(12.0);
    if let Some((text, is_error)) = status {
        let color = if is_error {
            egui::Color32::from_rgb(220, 70, 70)
        } else {
            egui::Color32::from_rgb(60, 160, 90)
        };
        ui.colored_label(color, text);
    }

    ui.add_space(16.0);
    ui.separator();
    ui.label(RichText::new(t("settings.close_hint")).weak().small());

    action
}

/// 数值滑杆：拖动时用临时草稿保持移动，松手（或键盘/点击改值）后才返回新值。
///
/// 返回 `Some` 表示调用方应落盘并应用；拖动过程中的每一帧不写文件，避免
/// 高频原子写拖慢界面。
fn slider_u8(
    ui: &mut egui::Ui,
    id_salt: &str,
    value: u8,
    range: std::ops::RangeInclusive<u8>,
    suffix: &str,
) -> Option<u8> {
    let id = ui.id().with(id_salt);
    let mut draft = ui.data_mut(|data| data.get_temp::<u8>(id)).unwrap_or(value);
    let response = ui.add(egui::Slider::new(&mut draft, range).suffix(suffix));
    if response.drag_stopped() || (response.changed() && !response.dragged()) {
        ui.data_mut(|data| data.remove_temp::<u8>(id));
        Some(draft)
    } else {
        if response.changed() {
            ui.data_mut(|data| data.insert_temp(id, draft));
        }
        None
    }
}

/// 小时:分钟编辑器：拖动中用临时草稿，松手后才返回新值（避免每帧落盘）。
fn time_of_day_editor(ui: &mut egui::Ui, id_salt: &str, minutes: u16) -> Option<u16> {
    let id = ui.id().with(id_salt);
    let draft = ui
        .data_mut(|data| data.get_temp::<u16>(id))
        .unwrap_or(minutes);
    let mut hour = draft / 60;
    let mut minute = draft % 60;
    let hour_response = ui.add(
        egui::DragValue::new(&mut hour)
            .range(0..=23)
            .suffix(format!(" {}", t("unit.hour"))),
    );
    let minute_response = ui.add(
        egui::DragValue::new(&mut minute)
            .range(0..=59)
            .suffix(format!(" {}", t("unit.minute"))),
    );
    let value = hour * 60 + minute;
    let changed = hour_response.changed() || minute_response.changed();
    let released = hour_response.drag_stopped()
        || minute_response.drag_stopped()
        || (changed && !hour_response.dragged() && !minute_response.dragged());
    if released {
        ui.data_mut(|data| data.remove_temp::<u16>(id));
        (value != minutes).then_some(value)
    } else {
        if changed {
            ui.data_mut(|data| data.insert_temp(id, value));
        }
        None
    }
}

/// 3×3 锚点选择器：每格里的迷你气泡贴住对应边/角，预览位置与真实气泡一致。
fn anchor_picker(ui: &mut egui::Ui, selected: Anchor) -> Option<Anchor> {
    let mut picked = None;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = vec2(ANCHOR_GAP, ANCHOR_GAP);
        for row in 0..3 {
            ui.horizontal(|ui| {
                for col in 0..3 {
                    let anchor = Anchor::ALL[row * 3 + col];
                    if anchor_cell(ui, anchor, anchor == selected).clicked() {
                        picked = Some(anchor);
                    }
                }
            });
        }
    });
    picked
}

/// 单个锚点格子：选中态用主题选中色填充，未选中态随 hover 提亮。
fn anchor_cell(ui: &mut egui::Ui, anchor: Anchor, selected: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ANCHOR_CELL, ANCHOR_CELL), Sense::click());
    if ui.is_rect_visible(rect) {
        let visuals = ui.visuals();
        let (bg, border, bubble_color) = if selected {
            (
                visuals.selection.bg_fill,
                visuals.selection.stroke.color,
                visuals.selection.stroke.color,
            )
        } else if response.hovered() {
            (
                visuals.widgets.hovered.bg_fill,
                visuals.widgets.hovered.bg_stroke.color,
                visuals.widgets.hovered.fg_stroke.color,
            )
        } else {
            (
                visuals.widgets.inactive.bg_fill,
                visuals.widgets.inactive.bg_stroke.color,
                visuals.widgets.inactive.fg_stroke.color,
            )
        };

        let painter = ui.painter();
        painter.rect(
            rect,
            CornerRadius::same(6),
            bg,
            Stroke::new(1.0_f32, border),
            StrokeKind::Inside,
        );
        let (row, col) = anchor.grid_position();
        let bubble_min = egui::pos2(
            match col {
                0 => rect.left() + ANCHOR_MINI_INSET,
                1 => rect.center().x - ANCHOR_MINI.x / 2.0,
                _ => rect.right() - ANCHOR_MINI_INSET - ANCHOR_MINI.x,
            },
            match row {
                0 => rect.top() + ANCHOR_MINI_INSET,
                1 => rect.center().y - ANCHOR_MINI.y / 2.0,
                _ => rect.bottom() - ANCHOR_MINI_INSET - ANCHOR_MINI.y,
            },
        );
        painter.rect_filled(
            egui::Rect::from_min_size(bubble_min, ANCHOR_MINI),
            CornerRadius::same(2),
            bubble_color,
        );
    }

    let label = t(anchor.label_key());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, selected, label)
    });
    response
        .on_hover_text(label)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}
