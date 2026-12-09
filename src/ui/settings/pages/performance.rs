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

    /// 无头渲染性能页并收集可见文字。
    fn performance_page_texts(settings: &Settings) -> Vec<String> {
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
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(1080.0, 720.0),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let _ = body(ui, &view);
                });
            },
        );
        output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Text(shape) => Some(shape.galley.text().to_owned()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn performance_page_shows_all_thresholds() {
        let texts = performance_page_texts(&Settings::default());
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
}
