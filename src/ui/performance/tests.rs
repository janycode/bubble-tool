//! 性能控制台无头测试：用文字断言覆盖总览、详情页签与空数据降级。

use super::*;
use crate::core::sources::device::{DeviceSample, DiskPartition, GpuSample};
use crate::ui::theme;

/// 构造一条带 CPU/显卡/内存/磁盘/网络的完整样本。
fn rich_sample() -> DeviceSample {
    DeviceSample {
        cpu_percent: Some(32.5),
        cpu_cores: vec![20.0, 40.0],
        cpu_frequency_mhz: Some(3_600.0),
        memory_used: 8 * 1024 * 1024 * 1024,
        memory_total: 16 * 1024 * 1024 * 1024,
        memory_available: 8 * 1024 * 1024 * 1024,
        disks: vec![DiskPartition {
            drive: "C:".to_owned(),
            free: 200,
            total: 500,
        }],
        net_rx_bps: Some(1024),
        net_tx_bps: Some(512),
        net_link_bps: Some(1_000_000_000),
        gpus: vec![GpuSample {
            name: "NVIDIA GeForce RTX 3060".to_owned(),
            load_percent: Some(45.0),
            memory_used: 1,
            memory_total: 2,
            temperature: Some(55.0),
        }],
        cpu_temperature: Some(48.0),
        ..DeviceSample::default()
    }
}

/// 渲染一帧，返回文本及其位置；`events` 用于注入指针事件。
fn render_frame(
    ctx: &egui::Context,
    view: &PerformanceView<'_>,
    events: Vec<egui::Event>,
) -> Vec<(String, egui::Pos2)> {
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(880.0, 640.0),
        )),
        events,
        ..Default::default()
    };
    let output = ctx.run(raw, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let _ = console_ui(
                ui,
                view,
                &RenderPalette::from_settings(&theme::settings_palette(true)),
            );
        });
    });
    output
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::epaint::Shape::Text(text) => Some((text.galley.text().to_owned(), text.pos)),
            _ => None,
        })
        .collect()
}

/// 渲染一帧控制台，返回全部文本（含页签、读数与提示）。
fn render_texts(tab: PerformanceTab, view: &PerformanceView<'_>) -> Vec<String> {
    let ctx = egui::Context::default();
    theme::install_fonts(&ctx);
    store_tab(&ctx, tab);
    render_frame(&ctx, view, Vec::new())
        .into_iter()
        .map(|(text, _)| text)
        .collect()
}

#[test]
fn overview_shows_cpu_gpu_and_memory_cards() {
    let sample = rich_sample();
    let history = vec![sample.clone()];
    let view = PerformanceView {
        latest: Some(&sample),
        history: &history,
        process_enabled: true,
        temperature_enabled: true,
    };
    let texts = render_texts(PerformanceTab::Overview, &view);
    assert!(
        texts.iter().any(|text| text == "CPU"),
        "总览应有 CPU 卡：{texts:?}"
    );
    assert!(
        texts.iter().any(|text| text == "显卡"),
        "总览应有显卡卡：{texts:?}"
    );
    assert!(
        texts.iter().any(|text| text == "内存"),
        "总览应有内存卡：{texts:?}"
    );
    assert!(
        texts.iter().any(|text| text == "程序排行"),
        "总览应有程序排行：{texts:?}"
    );
}

#[test]
fn detail_tab_renders_the_matching_page() {
    let sample = rich_sample();
    let history = vec![sample.clone()];
    let view = PerformanceView {
        latest: Some(&sample),
        history: &history,
        process_enabled: true,
        temperature_enabled: true,
    };
    let cpu = render_texts(PerformanceTab::Cpu, &view);
    assert!(
        cpu.iter().any(|text| text == "CPU 使用率"),
        "CPU 详情应有读数标题：{cpu:?}"
    );
    assert!(
        cpu.iter().any(|text| text == "每核占用"),
        "CPU 详情应有每核占用：{cpu:?}"
    );

    let gpu = render_texts(PerformanceTab::Gpu, &view);
    assert!(
        gpu.iter().any(|text| text == "NVIDIA GeForce RTX 3060"),
        "显卡详情应列出显卡：{gpu:?}"
    );

    let network = render_texts(PerformanceTab::Network, &view);
    assert!(
        network.iter().any(|text| text == "链路速率"),
        "网络详情应有链路速率：{network:?}"
    );
}

#[test]
fn empty_sample_falls_back_to_unavailable() {
    let history: Vec<DeviceSample> = Vec::new();
    let view = PerformanceView {
        latest: None,
        history: &history,
        process_enabled: true,
        temperature_enabled: true,
    };
    let texts = render_texts(PerformanceTab::Overview, &view);
    assert!(
        texts.iter().any(|text| text == "不可用"),
        "无数据时应显示不可用：{texts:?}"
    );
}

#[test]
fn gpu_page_reports_missing_discrete_gpu() {
    let mut sample = rich_sample();
    sample.gpus.clear();
    let history = vec![sample.clone()];
    let view = PerformanceView {
        latest: Some(&sample),
        history: &history,
        process_enabled: true,
        temperature_enabled: true,
    };
    let texts = render_texts(PerformanceTab::Gpu, &view);
    assert!(
        texts.iter().any(|text| text == "未检测到独立显卡"),
        "无显卡时应给出提示：{texts:?}"
    );
}

#[test]
fn clicking_a_tab_switches_the_detail_page() {
    let sample = rich_sample();
    let history = vec![sample.clone()];
    let view = PerformanceView {
        latest: Some(&sample),
        history: &history,
        process_enabled: true,
        temperature_enabled: true,
    };
    let ctx = egui::Context::default();
    theme::install_fonts(&ctx);
    store_tab(&ctx, PerformanceTab::Overview);

    // 首帧渲染总览并定位「网络」页签文字；页签行在顶部，取最靠上的命中。
    let positions = render_frame(&ctx, &view, Vec::new());
    let tab_pos = positions
        .iter()
        .filter(|(text, _)| text == "网络")
        .map(|(_, pos)| *pos)
        .min_by_key(|pos| pos.y as i32)
        .expect("页签应有「网络」");

    // 注入指针事件：先移动到位，再按下、松开，触发点击。
    let pointer_events = |pressed: bool| {
        vec![
            egui::Event::PointerMoved(tab_pos),
            egui::Event::PointerButton {
                pos: tab_pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            },
        ]
    };
    let _ = render_frame(&ctx, &view, pointer_events(true));
    let _ = render_frame(&ctx, &view, pointer_events(false));

    let texts = render_frame(&ctx, &view, Vec::new());
    assert!(
        texts.iter().any(|(text, _)| text == "链路速率"),
        "点击网络页签后应显示链路速率：{texts:?}"
    );
}
