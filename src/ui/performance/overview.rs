//! 性能控制台总览页：三张大卡 + 磁盘网络窄条 + 程序双栏排行。

use eframe::egui::{self, vec2, Color32, Margin, RichText, Sense, Stroke};

use crate::core::sources::device::DeviceSample;
use crate::i18n::t;
use crate::ui::performance::process;
use crate::ui::performance::render::{self, RenderPalette};
use crate::ui::performance::{
    format_bytes, format_link_speed, format_percent, format_rate, kv_rows, percent_fraction,
    spark_values, PerformanceTab, PerformanceView,
};
use crate::ui::theme::{self, TextRole};

/// 总览页整体布局。
pub(crate) fn overview_ui(
    ui: &mut egui::Ui,
    palette: &RenderPalette,
    view: &PerformanceView<'_>,
    tab: &mut PerformanceTab,
) {
    let sample = view.latest;
    let cpu = sample.and_then(|sample| sample.cpu_percent);
    let memory = sample.and_then(|sample| sample.memory_percent());
    let gpu = sample
        .and_then(|sample| sample.gpus.first())
        .and_then(|gpu| gpu.load_percent);

    // 三张大卡等宽同行；点击卡片进入对应详情页。
    ui.columns(3, |columns| {
        big_card(
            &mut columns[0],
            palette,
            t("performance_console.cpu"),
            palette.series[0],
            &format_percent(cpu),
            &cpu_rows(view),
            &spark_values(view.history, |sample| sample.cpu_percent),
            PerformanceTab::Cpu,
            tab,
        );
        big_card(
            &mut columns[1],
            palette,
            t("performance_console.gpu"),
            palette.series[3],
            &format_percent(gpu),
            &gpu_rows(view),
            &spark_values(view.history, |sample| {
                sample.gpus.first().and_then(|gpu| gpu.load_percent)
            }),
            PerformanceTab::Gpu,
            tab,
        );
        big_card(
            &mut columns[2],
            palette,
            t("performance_console.memory"),
            palette.series[1],
            &format_percent(memory),
            &memory_rows(view),
            &spark_values(view.history, |sample| sample.memory_percent()),
            PerformanceTab::Memory,
            tab,
        );
    });
    ui.add_space(8.0);
    disk_network_strip(ui, palette, view);
    ui.add_space(8.0);
    process::process_rank_ui(ui, palette, view);
}

/// 一张指标大卡：标题、读数、明细行与历史曲线；整卡点击进入详情。
#[allow(clippy::too_many_arguments)]
fn big_card(
    ui: &mut egui::Ui,
    palette: &RenderPalette,
    title: &str,
    accent: Color32,
    headline: &str,
    rows: &[(String, String)],
    values: &[f32],
    detail_tab: PerformanceTab,
    tab: &mut PerformanceTab,
) {
    let frame = egui::Frame::new()
        .fill(palette.card)
        .stroke(Stroke::new(1.0_f32, palette.border))
        .corner_radius(10.0)
        .inner_margin(Margin::symmetric(12, 10));
    let response = frame
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                render::dot(ui.painter(), dot.center(), 4.0, accent);
                ui.label(RichText::new(title).strong().color(palette.text));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        theme::rich(TextRole::Caption, t("performance_console.detail"))
                            .color(palette.hint),
                    );
                });
            });
            ui.add_space(2.0);
            ui.label(
                RichText::new(headline)
                    .font(theme::bold_font(24.0))
                    .color(accent),
            );
            ui.add_space(2.0);
            kv_rows(ui, palette, rows);
            ui.add_space(4.0);
            let (chart, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
            render::area_curve(
                ui.painter(),
                chart,
                values,
                render::lerp_color(accent, Color32::TRANSPARENT, 0.72),
            );
            render::curve(ui.painter(), chart, values, 1.6, accent);
        })
        .response;
    let response = response.interact(Sense::click());
    if response.clicked() {
        *tab = detail_tab;
    }
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
}

/// CPU 卡明细行。
fn cpu_rows(view: &PerformanceView<'_>) -> Vec<(String, String)> {
    let sample = view.latest;
    let frequency = sample
        .and_then(|sample| sample.cpu_frequency_mhz)
        .map(crate::ui::performance::format_frequency)
        .unwrap_or_else(|| t("performance_console.unavailable").to_owned());
    let temperature = sample
        .and_then(|sample| sample.cpu_temperature)
        .map(crate::ui::performance::format_temperature)
        .filter(|_| view.temperature_enabled)
        .unwrap_or_else(|| t("performance_console.unavailable").to_owned());
    let cores = sample.map(|sample| sample.cpu_cores.len()).unwrap_or(0);
    vec![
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
    ]
}

/// 显卡卡明细行；无显卡时给出不可用提示。
fn gpu_rows(view: &PerformanceView<'_>) -> Vec<(String, String)> {
    let Some(gpu) = view.latest.and_then(|sample| sample.gpus.first()) else {
        return vec![(
            t("performance_console.vram").to_owned(),
            t("performance_console.unavailable").to_owned(),
        )];
    };
    let temperature = gpu
        .temperature
        .map(crate::ui::performance::format_temperature)
        .filter(|_| view.temperature_enabled)
        .unwrap_or_else(|| t("performance_console.unavailable").to_owned());
    let vram = format!(
        "{} / {}",
        format_bytes(gpu.memory_used),
        format_bytes(gpu.memory_total)
    );
    vec![
        (t("performance_console.vram").to_owned(), vram),
        (t("performance_console.temperature").to_owned(), temperature),
    ]
}

/// 内存卡明细行。
fn memory_rows(view: &PerformanceView<'_>) -> Vec<(String, String)> {
    let Some(sample) = view.latest else {
        return vec![(
            t("performance_console.used").to_owned(),
            t("performance_console.unavailable").to_owned(),
        )];
    };
    let used = format!(
        "{} / {}",
        format_bytes(sample.memory_used),
        format_bytes(sample.memory_total)
    );
    let available = if sample.memory_available > 0 {
        format_bytes(sample.memory_available)
    } else {
        t("performance_console.unavailable").to_owned()
    };
    vec![
        (t("performance_console.used").to_owned(), used),
        (t("performance_console.available").to_owned(), available),
    ]
}

/// 磁盘与网络窄条：左磁盘、右网络。
fn disk_network_strip(ui: &mut egui::Ui, palette: &RenderPalette, view: &PerformanceView<'_>) {
    let frame = egui::Frame::new()
        .fill(palette.card)
        .stroke(Stroke::new(1.0_f32, palette.border))
        .corner_radius(10.0)
        .inner_margin(Margin::symmetric(12, 8));
    frame.show(ui, |ui| {
        ui.columns(2, |columns| {
            disk_summary(&mut columns[0], palette, view.latest);
            network_summary(&mut columns[1], palette, view.latest);
        });
    });
}

/// 磁盘摘要：系统盘（首个固定分区）剩余与占用条。
fn disk_summary(ui: &mut egui::Ui, palette: &RenderPalette, sample: Option<&DeviceSample>) {
    ui.label(
        RichText::new(t("performance_console.disk"))
            .strong()
            .color(palette.text),
    );
    let Some(partition) = sample.and_then(|sample| sample.disks.first()) else {
        ui.label(
            theme::rich(TextRole::Secondary, t("performance_console.unavailable"))
                .color(palette.hint),
        );
        return;
    };
    let free_percent = if partition.total > 0 {
        partition.free.min(partition.total) as f32 / partition.total as f32 * 100.0
    } else {
        0.0
    };
    ui.label(
        theme::rich(
            TextRole::Secondary,
            format!(
                "{} {} / {}",
                partition.drive,
                format_bytes(partition.free),
                format_bytes(partition.total)
            ),
        )
        .color(palette.text_secondary),
    );
    ui.add_space(4.0);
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
        6.0,
    );
}

/// 网络摘要：下行/上行速率与链路速率。
fn network_summary(ui: &mut egui::Ui, palette: &RenderPalette, sample: Option<&DeviceSample>) {
    ui.label(
        RichText::new(t("performance_console.network"))
            .strong()
            .color(palette.text),
    );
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
    ui.label(
        theme::rich(
            TextRole::Secondary,
            format!(
                "{} {down}   {} {up}",
                t("performance_console.download"),
                t("performance_console.upload")
            ),
        )
        .color(palette.text_secondary),
    );
    ui.label(
        theme::rich(
            TextRole::Secondary,
            format!("{} {link}", t("performance_console.link_speed")),
        )
        .color(palette.hint),
    );
}
