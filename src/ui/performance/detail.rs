//! 性能控制台详情页：CPU、显卡、内存、磁盘、网络。

use eframe::egui::{self, vec2, Color32, Margin, RichText, Sense, Stroke};

use crate::i18n::t;
use crate::ui::performance::render::{self, RenderPalette};
use crate::ui::performance::{
    format_bytes, format_frequency, format_link_speed, format_percent, format_rate,
    format_temperature, kv_rows, percent_fraction, spark_values, PerformanceTab, PerformanceView,
};
use crate::ui::theme;

/// CPU 详情：总占用、频率、温度、每核占用与历史曲线。
pub(crate) fn cpu_page(
    ui: &mut egui::Ui,
    palette: &RenderPalette,
    view: &PerformanceView<'_>,
    tab: &mut PerformanceTab,
) {
    detail_header(ui, palette, t("performance_console.tab.cpu"), tab);
    let sample = view.latest;
    let cpu = sample.and_then(|sample| sample.cpu_percent);
    metric_hero(
        ui,
        palette,
        &format_percent(cpu),
        percent_fraction(cpu),
        palette.series[0],
        &spark_values(view.history, |sample| sample.cpu_percent),
        t("performance_console.cpu_usage"),
    );
    ui.add_space(6.0);
    let frequency = sample
        .and_then(|sample| sample.cpu_frequency_mhz)
        .map(format_frequency)
        .unwrap_or_else(|| t("performance_console.unavailable").to_owned());
    let temperature = sample
        .and_then(|sample| sample.cpu_temperature)
        .map(format_temperature)
        .filter(|_| view.temperature_enabled)
        .unwrap_or_else(|| t("performance_console.unavailable").to_owned());
    let cores = sample.map(|sample| sample.cpu_cores.len()).unwrap_or(0);
    kv_rows(
        ui,
        palette,
        &[
            (t("performance_console.frequency").to_owned(), frequency),
            (t("performance_console.temperature").to_owned(), temperature),
            (
                t("performance_console.cores").to_owned(),
                if cores == 0 {
                    t("performance_console.unavailable").to_owned()
                } else {
                    cores.to_string()
                },
            ),
        ],
    );
    if let Some(per_core) = sample.map(|sample| sample.cpu_cores.clone()) {
        if !per_core.is_empty() {
            ui.add_space(6.0);
            ui.label(
                RichText::new(t("performance_console.per_core"))
                    .size(11.5)
                    .color(palette.text_secondary),
            );
            for (index, value) in per_core.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(index.to_string())
                            .size(10.5)
                            .color(palette.hint),
                    );
                    let fraction = percent_fraction(Some(*value));
                    crate::ui::performance::progress_bar(
                        ui,
                        palette,
                        fraction,
                        load_color(palette, *value),
                        6.0,
                    );
                });
            }
        }
    }
}

/// 显卡详情：逐卡展示占用、显存、温度与曲线；无卡时提示不可用。
pub(crate) fn gpu_page(
    ui: &mut egui::Ui,
    palette: &RenderPalette,
    view: &PerformanceView<'_>,
    tab: &mut PerformanceTab,
) {
    detail_header(ui, palette, t("performance_console.tab.gpu"), tab);
    let Some(sample) = view.latest else {
        unavailable(ui, palette);
        return;
    };
    if sample.gpus.is_empty() {
        ui.label(
            RichText::new(t("performance_console.no_gpu"))
                .size(12.0)
                .color(palette.hint),
        );
        return;
    }
    for (index, gpu) in sample.gpus.iter().enumerate() {
        // 历史曲线按显卡名称对齐，避免显卡数量或顺序变化时曲线错位；同名多卡按出现次序区分。
        let occurrence = sample.gpus[..index]
            .iter()
            .filter(|other| other.name == gpu.name)
            .count();
        let frame = egui::Frame::new()
            .fill(palette.card)
            .stroke(Stroke::new(1.0_f32, palette.border))
            .corner_radius(10.0)
            .inner_margin(Margin::symmetric(12, 8));
        frame.show(ui, |ui| {
            ui.label(RichText::new(&gpu.name).strong().color(palette.text));
            ui.add_space(4.0);
            metric_hero(
                ui,
                palette,
                &format_percent(gpu.load_percent),
                percent_fraction(gpu.load_percent),
                palette.series[3],
                &spark_values(view.history, |history_sample| {
                    history_sample
                        .gpus
                        .iter()
                        .filter(|other| other.name == gpu.name)
                        .nth(occurrence)
                        .and_then(|other| other.load_percent)
                }),
                t("performance_console.gpu_usage"),
            );
            ui.add_space(4.0);
            let vram = format!(
                "{} / {}",
                format_bytes(gpu.memory_used),
                format_bytes(gpu.memory_total)
            );
            let temperature = gpu
                .temperature
                .map(format_temperature)
                .filter(|_| view.temperature_enabled)
                .unwrap_or_else(|| t("performance_console.unavailable").to_owned());
            kv_rows(
                ui,
                palette,
                &[
                    (t("performance_console.vram").to_owned(), vram),
                    (t("performance_console.temperature").to_owned(), temperature),
                ],
            );
        });
        ui.add_space(8.0);
    }
}

/// 内存详情：已用/总量/可用与历史曲线。
pub(crate) fn memory_page(
    ui: &mut egui::Ui,
    palette: &RenderPalette,
    view: &PerformanceView<'_>,
    tab: &mut PerformanceTab,
) {
    detail_header(ui, palette, t("performance_console.tab.memory"), tab);
    let Some(sample) = view.latest else {
        unavailable(ui, palette);
        return;
    };
    let memory = sample.memory_percent();
    metric_hero(
        ui,
        palette,
        &format_percent(memory),
        percent_fraction(memory),
        palette.series[1],
        &spark_values(view.history, |sample| sample.memory_percent()),
        t("performance_console.memory_usage"),
    );
    ui.add_space(6.0);
    let available = if sample.memory_available > 0 {
        format_bytes(sample.memory_available)
    } else {
        t("performance_console.unavailable").to_owned()
    };
    kv_rows(
        ui,
        palette,
        &[
            (
                t("performance_console.used").to_owned(),
                format!(
                    "{} / {}",
                    format_bytes(sample.memory_used),
                    format_bytes(sample.memory_total)
                ),
            ),
            (
                t("performance_console.total").to_owned(),
                format_bytes(sample.memory_total),
            ),
            (t("performance_console.available").to_owned(), available),
        ],
    );
}

/// 磁盘详情：逐分区列出剩余、总量与占用条。
pub(crate) fn disk_page(
    ui: &mut egui::Ui,
    palette: &RenderPalette,
    view: &PerformanceView<'_>,
    tab: &mut PerformanceTab,
) {
    detail_header(ui, palette, t("performance_console.tab.disk"), tab);
    let Some(sample) = view.latest else {
        unavailable(ui, palette);
        return;
    };
    if sample.disks.is_empty() {
        unavailable(ui, palette);
        return;
    }
    for partition in &sample.disks {
        let free_percent = if partition.total > 0 {
            partition.free.min(partition.total) as f32 / partition.total as f32 * 100.0
        } else {
            0.0
        };
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(&partition.drive)
                    .font(theme::bold_font(13.0))
                    .color(palette.text),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(format!(
                        "{} / {}（{:.1}%）",
                        format_bytes(partition.free),
                        format_bytes(partition.total),
                        free_percent
                    ))
                    .size(11.5)
                    .color(palette.text_secondary),
                );
            });
        });
        let used_fraction = 1.0 - percent_fraction(Some(free_percent));
        crate::ui::performance::progress_bar(
            ui,
            palette,
            used_fraction,
            if free_percent < 10.0 {
                palette.danger
            } else {
                palette.success
            },
            8.0,
        );
        ui.add_space(4.0);
    }
}

/// 网络详情：下行/上行速率、链路速率与双曲线。
pub(crate) fn network_page(
    ui: &mut egui::Ui,
    palette: &RenderPalette,
    view: &PerformanceView<'_>,
    tab: &mut PerformanceTab,
) {
    detail_header(ui, palette, t("performance_console.tab.network"), tab);
    let sample = view.latest;
    let down = sample
        .and_then(|sample| sample.net_rx_bps)
        .map(format_rate)
        .unwrap_or_else(|| t("performance_console.unavailable").to_owned());
    let up = sample
        .and_then(|sample| sample.net_tx_bps)
        .map(format_rate)
        .unwrap_or_else(|| t("performance_console.unavailable").to_owned());
    let link = sample
        .and_then(|sample| sample.net_link_bps)
        .map(format_link_speed)
        .unwrap_or_else(|| t("performance_console.unavailable").to_owned());
    kv_rows(
        ui,
        palette,
        &[
            (t("performance_console.download").to_owned(), down),
            (t("performance_console.upload").to_owned(), up),
            (t("performance_console.link_speed").to_owned(), link),
        ],
    );
    ui.add_space(8.0);
    let down_values = spark_values(view.history, |sample| {
        sample.net_rx_bps.map(|value| value as f32)
    });
    let up_values = spark_values(view.history, |sample| {
        sample.net_tx_bps.map(|value| value as f32)
    });
    curve_block(
        ui,
        palette,
        t("performance_console.download"),
        palette.series[1],
        &down_values,
    );
    ui.add_space(6.0);
    curve_block(
        ui,
        palette,
        t("performance_console.upload"),
        palette.series[2],
        &up_values,
    );
}

/// 详情页头部：返回总览 + 页面标题。
fn detail_header(
    ui: &mut egui::Ui,
    palette: &RenderPalette,
    title: &str,
    tab: &mut PerformanceTab,
) {
    ui.horizontal(|ui| {
        if ui
            .small_button(RichText::new(t("performance_console.back")).small())
            .clicked()
        {
            *tab = PerformanceTab::Overview;
        }
        ui.add_space(4.0);
        ui.label(RichText::new(title).size(15.0).strong().color(palette.text));
    });
    ui.add_space(6.0);
}

/// 读数主视觉：左侧读数环，右侧大读数与历史曲线。
fn metric_hero(
    ui: &mut egui::Ui,
    palette: &RenderPalette,
    headline: &str,
    fraction: f32,
    color: Color32,
    values: &[f32],
    caption: &str,
) {
    ui.horizontal(|ui| {
        let (ring, _) = ui.allocate_exact_size(vec2(72.0, 72.0), Sense::hover());
        render::ring(
            ui.painter(),
            ring.center(),
            30.0,
            6.0,
            fraction,
            palette.border,
            color,
        );
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(ring), |ui| {
            ui.centered_and_justified(|ui| {
                ui.label(
                    RichText::new(headline)
                        .font(theme::bold_font(14.0))
                        .color(palette.text),
                );
            });
        });
        ui.add_space(12.0);
        ui.vertical(|ui| {
            ui.label(
                RichText::new(caption)
                    .size(11.5)
                    .color(palette.text_secondary),
            );
            ui.add_space(4.0);
            let (chart, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::hover());
            render::area_curve(
                ui.painter(),
                chart,
                values,
                render::lerp_color(color, Color32::TRANSPARENT, 0.72),
            );
            render::curve(ui.painter(), chart, values, 1.8, color);
        });
    });
}

/// 带标题的曲线块。
fn curve_block(
    ui: &mut egui::Ui,
    palette: &RenderPalette,
    caption: &str,
    color: Color32,
    values: &[f32],
) {
    ui.label(
        RichText::new(caption)
            .size(11.5)
            .color(palette.text_secondary),
    );
    let (chart, _) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::hover());
    render::area_curve(
        ui.painter(),
        chart,
        values,
        render::lerp_color(color, Color32::TRANSPARENT, 0.72),
    );
    render::curve(ui.painter(), chart, values, 1.8, color);
}

/// 无数据占位。
fn unavailable(ui: &mut egui::Ui, palette: &RenderPalette) {
    ui.add_space(24.0);
    ui.label(
        RichText::new(t("performance_console.unavailable"))
            .size(12.0)
            .color(palette.hint),
    );
}

/// 按占用档位选择颜色：低负载绿、中负载黄、高负载红。
fn load_color(palette: &RenderPalette, percent: f32) -> Color32 {
    if percent >= 85.0 {
        palette.danger
    } else if percent >= 60.0 {
        palette.warning
    } else {
        palette.success
    }
}
