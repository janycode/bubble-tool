//! 程序排行：按 CPU 降序双栏展示，进程图标缺失时回退首字符徽标。

use crate::ui::theme::{self, TextRole};
use eframe::egui::{self, vec2, Color32, Margin, RichText, Sense};

use crate::core::sources::device::ProcessSample;
use crate::i18n::t;
use crate::ui::performance::render::{self, RenderPalette};
use crate::ui::performance::{format_bytes, PerformanceView, PROCESS_ROWS};

/// 程序排行区：开关关闭或暂无数据时给出说明，不占过多纵向空间。
pub(crate) fn process_rank_ui(
    ui: &mut egui::Ui,
    palette: &RenderPalette,
    view: &PerformanceView<'_>,
) {
    ui.label(
        RichText::new(t("performance_console.processes"))
            .strong()
            .color(palette.text),
    );
    if !view.process_enabled {
        ui.label(
            theme::rich(
                TextRole::Secondary,
                t("performance_console.process_disabled"),
            )
            .color(palette.hint),
        );
        return;
    }
    let processes = view
        .latest
        .map(|sample| sample.processes.as_slice())
        .unwrap_or(&[]);
    if processes.is_empty() {
        ui.label(
            theme::rich(TextRole::Secondary, t("performance_console.process_empty"))
                .color(palette.hint),
        );
        return;
    }
    ui.columns(2, |columns| {
        for (index, process) in processes.iter().take(PROCESS_ROWS).enumerate() {
            process_row(&mut columns[index % 2], palette, process);
        }
    });
}

/// 一行程序：首字符徽标 + 名称 + CPU 与内存读数。
fn process_row(ui: &mut egui::Ui, palette: &RenderPalette, process: &ProcessSample) {
    let frame = egui::Frame::new()
        .fill(Color32::TRANSPARENT)
        .corner_radius(6.0)
        .inner_margin(Margin::symmetric(6, 2));
    frame.show(ui, |ui| {
        ui.horizontal(|ui| {
            // 首字符徽标：无图标资源时的统一回退，颜色按系列色轮转。
            let (badge, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
            render::rounded_fill(ui.painter(), badge, 6.0, palette.series[0]);
            let letter = process.name.chars().next().unwrap_or('?');
            ui.allocate_new_ui(egui::UiBuilder::new().max_rect(badge), |ui| {
                ui.centered_and_justified(|ui| {
                    ui.label(
                        RichText::new(letter.to_string())
                            .strong()
                            .color(palette.text),
                    );
                });
            });
            ui.add_space(6.0);
            ui.add(
                egui::Label::new(
                    theme::rich(TextRole::Secondary, &process.name).color(palette.text),
                )
                .truncate(),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    theme::rich(
                        TextRole::Secondary,
                        format!("{:.1}{}", process.cpu_percent, t("unit.percent")),
                    )
                    .color(palette.text_secondary),
                );
                ui.add_space(8.0);
                ui.label(
                    theme::rich(TextRole::Secondary, format_bytes(process.memory_bytes))
                        .color(palette.hint),
                );
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_bytes_matches_the_task_manager_scale() {
        assert_eq!(crate::ui::performance::format_bytes(0), "0 KB");
        assert_eq!(crate::ui::performance::format_bytes(1024), "1 KB");
        assert_eq!(crate::ui::performance::format_bytes(1024 * 1024), "1 MB");
        assert_eq!(
            crate::ui::performance::format_bytes(1024 * 1024 * 1024),
            "1.0 GB"
        );
    }

    #[test]
    fn process_rows_are_limited_to_the_configured_count() {
        let processes: Vec<ProcessSample> = (0..20)
            .map(|index| ProcessSample {
                name: format!("proc-{index}.exe"),
                pid: index as u32,
                cpu_percent: index as f32,
                memory_bytes: u64::from(index as u32) * 1024,
            })
            .collect();
        let sample = crate::core::sources::device::DeviceSample {
            processes,
            ..Default::default()
        };
        let history = vec![sample.clone()];
        let view = PerformanceView {
            latest: Some(&sample),
            history: &history,
            process_enabled: true,
            temperature_enabled: true,
        };
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(880.0, 640.0),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    process_rank_ui(
                        ui,
                        &RenderPalette::from_settings(&crate::ui::theme::settings_palette(true)),
                        &view,
                    );
                });
            },
        );
        let texts: Vec<String> = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Text(shape) => Some(shape.galley.text().to_owned()),
                _ => None,
            })
            .collect();
        // 只取前 10 条（两列各 5 条）。
        assert!(
            texts.iter().any(|text| text == "proc-0.exe"),
            "应展示排行第一：{texts:?}"
        );
        assert!(
            !texts.iter().any(|text| text == "proc-10.exe"),
            "超出上限不应展示：{texts:?}"
        );
    }
}
