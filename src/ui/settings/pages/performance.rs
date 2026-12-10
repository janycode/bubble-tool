//! 「性能与电量」页：系统告警阈值。

use eframe::egui;

use crate::core::config::{
    BATTERY_URGENT_PERCENT_MAX, BATTERY_URGENT_PERCENT_MIN, BATTERY_WARN_PERCENT_MAX,
    BATTERY_WARN_PERCENT_MIN, DISK_FREE_PERCENT_MAX, DISK_FREE_PERCENT_MIN,
    PERFORMANCE_LOAD_PERCENT_MAX, PERFORMANCE_LOAD_PERCENT_MIN, PERFORMANCE_SUSTAIN_MINUTES_MAX,
    PERFORMANCE_SUSTAIN_MINUTES_MIN,
};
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
                widgets::section(ui, t("settings.performance.console"));
                widgets::hint(ui, t("settings.performance.console_hint"));
                let mut performance = settings.performance.clone();
                widgets::row(
                    ui,
                    t("settings.performance.temperature_monitoring"),
                    t("settings.performance.temperature_monitoring_hint"),
                    |ui| {
                        if widgets::switch(ui, &mut performance.temperature_monitoring).changed() {
                            action = Some(SettingsAction::SetPerformance(performance.clone()));
                        }
                    },
                );
                widgets::divider(ui);
                widgets::row(
                    ui,
                    t("settings.performance.process_ranking"),
                    t("settings.performance.process_ranking_hint"),
                    |ui| {
                        if widgets::switch(ui, &mut performance.process_ranking).changed() {
                            action = Some(SettingsAction::SetPerformance(performance.clone()));
                        }
                    },
                );
            });
            widgets::card(ui, |ui| {
                widgets::section(ui, t("settings.performance"));
                widgets::hint(ui, t("settings.performance.hint"));
                let mut performance = settings.performance.clone();
                let mut performance_changed = false;
                performance_changed |= perf_slider(
                    ui,
                    t("settings.performance.cpu_threshold"),
                    "",
                    "performance-cpu",
                    &mut performance.cpu_percent,
                    PERFORMANCE_LOAD_PERCENT_MIN..=PERFORMANCE_LOAD_PERCENT_MAX,
                    1,
                    t("unit.percent"),
                );
                performance_changed |= perf_slider(
                    ui,
                    t("settings.performance.memory_threshold"),
                    "",
                    "performance-memory",
                    &mut performance.memory_percent,
                    PERFORMANCE_LOAD_PERCENT_MIN..=PERFORMANCE_LOAD_PERCENT_MAX,
                    1,
                    t("unit.percent"),
                );
                performance_changed |= perf_slider(
                    ui,
                    t("settings.performance.sustain"),
                    "",
                    "performance-sustain",
                    &mut performance.sustain_minutes,
                    PERFORMANCE_SUSTAIN_MINUTES_MIN..=PERFORMANCE_SUSTAIN_MINUTES_MAX,
                    1,
                    &format!(" {}", t("unit.minutes")),
                );
                performance_changed |= perf_slider(
                    ui,
                    t("settings.performance.disk_free"),
                    "",
                    "performance-disk",
                    &mut performance.disk_free_percent,
                    DISK_FREE_PERCENT_MIN..=DISK_FREE_PERCENT_MAX,
                    1,
                    t("unit.percent"),
                );
                performance_changed |= perf_slider(
                    ui,
                    t("settings.performance.battery_warn"),
                    "",
                    "performance-battery-warn",
                    &mut performance.battery_warn_percent,
                    BATTERY_WARN_PERCENT_MIN..=BATTERY_WARN_PERCENT_MAX,
                    1,
                    t("unit.percent"),
                );
                performance_changed |= perf_slider(
                    ui,
                    t("settings.performance.battery_urgent"),
                    "",
                    "performance-battery-urgent",
                    &mut performance.battery_urgent_percent,
                    BATTERY_URGENT_PERCENT_MIN..=BATTERY_URGENT_PERCENT_MAX,
                    1,
                    t("unit.percent"),
                );
                if performance_changed {
                    action = Some(SettingsAction::SetPerformance(performance));
                }
            });
            widgets::hint(ui, t("settings.close_hint"));
        });

    action
}

/// 性能阈值滑块：松手返回新值并写回字段，返回是否变化。
#[allow(clippy::too_many_arguments)]
fn perf_slider(
    ui: &mut egui::Ui,
    title: &str,
    description: &str,
    id: &str,
    value: &mut u8,
    range: std::ops::RangeInclusive<u8>,
    step: u8,
    suffix: &str,
) -> bool {
    match widgets::slider_row(
        ui,
        title,
        description,
        id,
        *value,
        range,
        step,
        suffix,
        280.0,
    ) {
        Some(updated) => {
            *value = updated;
            true
        }
        None => false,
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
        SettingsPage, UpdateView,
    };
    use std::collections::BTreeMap;

    /// 无头渲染性能页，可选模拟一次点击；返回可见文字、矩形与动作。
    fn run_performance_page(
        ctx: &egui::Context,
        settings: &Settings,
        click: Option<egui::Pos2>,
    ) -> (Vec<String>, Vec<egui::Rect>, Option<SettingsAction>) {
        let dir = TempDir::new("performance-page");
        let paths = AppPaths::from_data_dir(dir.path().to_path_buf());
        let (history, _) = HistoryStore::load(&paths.history_file);
        let (todos, _) = TodoStore::load(&paths.todos_file);
        let update = UpdateStatus::default();
        let mut forms = BTreeMap::new();
        let view = SettingsView {
            page: SettingsPage::Performance,
            settings,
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
                egui::pos2(0.0, 0.0),
                egui::vec2(1080.0, 720.0),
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
        let mut rects = Vec::new();
        for clipped in &output.shapes {
            match &clipped.shape {
                egui::epaint::Shape::Text(shape) => texts.push(shape.galley.text().to_owned()),
                egui::epaint::Shape::Rect(rect) => rects.push(rect.rect),
                _ => {}
            }
        }
        (texts, rects, action)
    }

    #[test]
    fn performance_page_shows_all_thresholds() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let (texts, _, _) = run_performance_page(&ctx, &Settings::default(), None);
        for key in [
            "settings.performance",
            "settings.performance.cpu_threshold",
            "settings.performance.memory_threshold",
            "settings.performance.sustain",
            "settings.performance.disk_free",
            "settings.performance.battery_warn",
            "settings.performance.battery_urgent",
        ] {
            assert!(
                texts.iter().any(|text| text.trim() == t(key)),
                "性能与电量页缺少：{key}"
            );
        }
    }

    #[test]
    fn performance_page_shows_console_switches() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let (texts, rects, _) = run_performance_page(&ctx, &Settings::default(), None);
        for key in [
            "settings.performance.console",
            "settings.performance.temperature_monitoring",
            "settings.performance.process_ranking",
        ] {
            assert!(
                texts.iter().any(|text| text.trim() == t(key)),
                "性能与电量页缺少：{key}"
            );
        }
        let switches = switch_rects(&rects);
        assert_eq!(switches.len(), 2, "应渲染两个控制台开关");
    }

    #[test]
    fn clicking_a_console_switch_toggles_only_that_flag() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let (_, rects, _) = run_performance_page(&ctx, &Settings::default(), None);
        let switches = switch_rects(&rects);
        let (_, _, action) =
            run_performance_page(&ctx, &Settings::default(), Some(switches[0].center()));
        match action {
            Some(SettingsAction::SetPerformance(performance)) => {
                assert!(
                    !performance.temperature_monitoring,
                    "点第一个开关应关闭温度监测"
                );
                assert!(performance.process_ranking, "不应影响程序排行开关");
            }
            other => panic!("应产生性能设置动作，实际：{other:?}"),
        }
        let (_, _, action) =
            run_performance_page(&ctx, &Settings::default(), Some(switches[1].center()));
        match action {
            Some(SettingsAction::SetPerformance(performance)) => {
                assert!(!performance.process_ranking, "点第二个开关应关闭程序排行");
                assert!(performance.temperature_monitoring, "不应影响温度监测开关");
            }
            other => panic!("应产生性能设置动作，实际：{other:?}"),
        }
    }

    /// 开关胶囊（34×20）按纵向位置排序，对应温度监测与程序排行两行。
    fn switch_rects(rects: &[egui::Rect]) -> Vec<egui::Rect> {
        let mut switches: Vec<egui::Rect> = rects
            .iter()
            .copied()
            .filter(|rect| {
                (33.0..=35.0).contains(&rect.width()) && (19.0..=21.0).contains(&rect.height())
            })
            .collect();
        switches.sort_by(|a, b| a.center().y.partial_cmp(&b.center().y).unwrap());
        switches
    }
}
