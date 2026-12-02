//! 悬浮迷你条：贴主屏底部、任务栏上方的紧凑监控条（plan.md §2.7、§5.8、#25）。
//!
//! 数据与预览面板同源：只读 [`StatusCardStore`](crate::core::sources::status_card::StatusCardStore)
//! 的共享快照（采样线程每秒写入），迷你条自己的 deferred viewport 每秒重绘，
//! 不依赖根窗口跑帧。点击整条打开预览面板；窗口置顶、无边框、不进任务栏、
//! 不抢焦点（`WS_EX_NOACTIVATE` 由平台层补丁保证）。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, RichText, Stroke, ViewportClass};

use crate::core::config::MiniBarItem;
use crate::core::sources::status_card::{shared_store, StatusCard, StatusSnapshot};
use crate::i18n::t;
use crate::platform::win::minibar::MiniBarWindow;
use crate::ui::bubble::layout::{RectPx, WorkAreaPx};
use crate::ui::theme;

/// 迷你条高度（逻辑点）。
pub const MINIBAR_HEIGHT_PTS: f32 = 30.0;
/// 单个显示项占用的宽度（逻辑点），宽度随显示项数量自适应。
pub const MINIBAR_ITEM_WIDTH_PTS: f32 = 108.0;
/// 左右内边距（逻辑点）。
pub const MINIBAR_PADDING_PTS: f32 = 20.0;
/// 空列表时的最小宽度（逻辑点），保证仍可点击打开预览。
pub const MINIBAR_MIN_WIDTH_PTS: f32 = 72.0;
/// 与工作区底边（任务栏上沿）的间距（逻辑点）。
pub const MINIBAR_MARGIN_PTS: f32 = 8.0;
/// 迷你条 viewport 的标题前缀：平台层按「前缀-序号」找到窗口补样式。
///
/// 每次重建 viewport 都用新序号，避免 `FindWindowW` 命中尚未销毁的旧窗口。
pub const MINIBAR_WINDOW_TITLE: &str = "BubbleTool-MiniBar";

/// 第 `serial` 个迷你条窗口的标题（无边框、不进任务栏，仅用于窗口查找）。
pub fn window_title(serial: u64) -> String {
    format!("{MINIBAR_WINDOW_TITLE}-{serial}")
}

/// 迷你条内触发的动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MiniBarAction {
    /// 点击整条：打开预览面板（与托盘左键一致）。
    OpenPreview,
}

/// 迷你条一帧的只读数据。
pub struct MiniBarView<'a> {
    pub snapshot: Option<&'a StatusSnapshot>,
    pub items: &'a [MiniBarItem],
}

/// 迷你条内的一项：指标名 + 当前值（或占位）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MiniBarEntry {
    pub item: MiniBarItem,
    pub label: String,
    pub value: String,
}

/// 按配置顺序生成显示项；快照缺失、卡片缺失或值为空时显示占位符。
pub fn minibar_entries(
    items: &[MiniBarItem],
    snapshot: Option<&StatusSnapshot>,
) -> Vec<MiniBarEntry> {
    items
        .iter()
        .map(|&item| MiniBarEntry {
            item,
            label: t(item.label_key()).to_owned(),
            value: snapshot
                .and_then(|snapshot| entry_value(snapshot, item))
                .unwrap_or_else(|| t("status.card.value.unavailable").to_owned()),
        })
        .collect()
}

/// 从共享快照取一项指标：内置性能/电量卡片的键值行复用预览文案。
fn entry_value(snapshot: &StatusSnapshot, item: MiniBarItem) -> Option<String> {
    let card: &StatusCard = snapshot
        .cards
        .iter()
        .find(|card| card.id == card_id(item))?;
    let label = t(item.label_key());
    let value = card
        .items
        .iter()
        .find(|row| row.label == label)?
        .value
        .trim();
    (!value.is_empty()).then(|| value.to_owned())
}

/// 显示项 → 共享卡片 id：CPU/内存/网络来自性能卡片，电量来自电量卡片。
fn card_id(item: MiniBarItem) -> &'static str {
    match item {
        MiniBarItem::Cpu | MiniBarItem::Memory | MiniBarItem::Network => "performance",
        MiniBarItem::Battery => "battery",
    }
}

/// 迷你条宽度按显示项数量自适应（逻辑点）。
pub fn minibar_width_pts(items: usize) -> f32 {
    if items == 0 {
        return MINIBAR_MIN_WIDTH_PTS;
    }
    (items as f32 * MINIBAR_ITEM_WIDTH_PTS + MINIBAR_PADDING_PTS).max(MINIBAR_MIN_WIDTH_PTS)
}

/// 计算迷你条落点（物理像素）：水平居中于工作区、贴底边上方，宽度不超过工作区。
pub fn minibar_rect(work: WorkAreaPx, scale: f32, width_pts: f32) -> RectPx {
    let scale = valid_scale(scale);
    let margin = (MINIBAR_MARGIN_PTS * scale).round() as i32;
    let work_width = (work.right - work.left).max(1);
    let max_width = (work_width - margin * 2).max(1);
    let width = ((width_pts * scale).round().max(1.0) as i32).clamp(1, max_width);
    let height = (MINIBAR_HEIGHT_PTS * scale).round().max(1.0) as i32;
    let x = work.left + (work_width - width) / 2;
    let y = (work.bottom - height - margin).max(work.top);
    RectPx {
        x,
        y,
        width,
        height,
    }
}

fn valid_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale >= 0.5 {
        scale
    } else {
        1.0
    }
}

/// 绘制迷你条；返回本帧需要执行的动作。
///
/// 无头测试直接在 `egui::Context` 里调用，不依赖真实窗口。
pub fn minibar_ui(ui: &mut egui::Ui, view: &MiniBarView<'_>) -> Option<MiniBarAction> {
    let palette = theme::bubble_palette(ui.visuals().dark_mode);
    let entries = minibar_entries(view.items, view.snapshot);
    let width = minibar_width_pts(entries.len()).min(ui.available_width());
    let response = egui::Frame::new()
        .fill(palette.card)
        .stroke(Stroke::new(1.0_f32, palette.border))
        .inner_margin(egui::Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.set_min_width((width - 16.0).max(1.0));
            ui.set_max_width((width - 16.0).max(1.0));
            ui.horizontal_centered(|ui| {
                if entries.is_empty() {
                    ui.add(
                        egui::Label::new(
                            RichText::new(t("minibar.no_items"))
                                .font(theme::body_font())
                                .color(palette.body),
                        )
                        .truncate(),
                    );
                }
                for (index, entry) in entries.iter().enumerate() {
                    if index > 0 {
                        ui.separator();
                    }
                    ui.add(
                        egui::Label::new(
                            RichText::new(&entry.label)
                                .font(theme::body_font())
                                .color(palette.body),
                        )
                        .truncate(),
                    );
                    ui.add(
                        egui::Label::new(
                            RichText::new(&entry.value)
                                .font(theme::body_font())
                                .strong()
                                .color(palette.title),
                        )
                        .truncate(),
                    );
                }
            });
        })
        .response;
    let response = response.interact(egui::Sense::click());
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let response = response.on_hover_text(t("minibar.tooltip"));
    response.clicked().then_some(MiniBarAction::OpenPreview)
}

/// viewport 回调与根窗口共享的状态。
struct MiniBarShared {
    /// 迷你条被点击：置位后由根窗口处理成一次预览切换。
    preview_requested: AtomicBool,
    /// 唤醒隐藏的根窗口（`UiWindow::poke` + egui 重绘请求）。
    wake_root: Arc<dyn Fn() + Send + Sync>,
    /// 平台层窗口补丁（置顶、无激活、物理像素定位）。
    window: MiniBarWindow,
    /// 当前期望的窗口矩形（物理像素）。
    rect: RectPx,
}

impl MiniBarShared {
    fn new(wake_root: Arc<dyn Fn() + Send + Sync>, rect: RectPx, title: &str) -> Self {
        Self {
            preview_requested: AtomicBool::new(false),
            wake_root,
            window: MiniBarWindow::new(title),
            rect,
        }
    }

    fn request_preview(&self) {
        self.preview_requested.store(true, Ordering::SeqCst);
        (self.wake_root)();
    }

    fn rect(&self) -> RectPx {
        self.rect
    }
}

/// 迷你条 viewport 的生命周期与点击唤醒。
pub struct MiniBar {
    wake_root: Arc<dyn Fn() + Send + Sync>,
    shared: Option<Arc<MiniBarShared>>,
    viewport: Option<egui::ViewportId>,
    /// 当前 viewport 对应的布局；显示项或落点变化时换新 viewport。
    layout: Option<(Vec<MiniBarItem>, RectPx)>,
    scale: f32,
    next_serial: u64,
}

impl MiniBar {
    /// `wake_root` 由应用提供：隐藏根窗口收不到重绘，点击后需要 poke 一帧。
    pub fn new(wake_root: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self {
            wake_root,
            shared: None,
            viewport: None,
            layout: None,
            scale: 1.0,
            next_serial: 0,
        }
    }

    /// 取出一次点击请求（edge-triggered）。
    pub fn take_preview_request(&self) -> bool {
        self.shared
            .as_ref()
            .is_some_and(|shared| shared.preview_requested.swap(false, Ordering::SeqCst))
    }

    /// 根 viewport 每帧调用：按设置显示/隐藏迷你条并登记 deferred viewport。
    ///
    /// 配置或显示器布局变化时换新 viewport（旧窗口先隐藏），与预览面板
    /// 「每次打开用新 id」的经验一致，避免复用已销毁的原生窗口。
    pub fn update(
        &mut self,
        ctx: &egui::Context,
        settings: &crate::core::config::MiniBarSettings,
        work: WorkAreaPx,
        scale: f32,
    ) {
        if !settings.enabled {
            self.close(ctx);
            return;
        }
        let scale = valid_scale(scale);
        let rect = minibar_rect(work, scale, minibar_width_pts(settings.items.len()));
        let layout = (settings.items.clone(), rect);
        if self.viewport.is_none() || self.layout.as_ref() != Some(&layout) {
            self.close(ctx);
            self.next_serial = self.next_serial.wrapping_add(1);
            self.viewport = Some(egui::ViewportId::from_hash_of((
                "bubble-tool-minibar",
                self.next_serial,
            )));
            self.layout = Some(layout);
            self.scale = scale;
            let title = window_title(self.next_serial);
            self.shared = Some(Arc::new(MiniBarShared::new(
                self.wake_root.clone(),
                rect,
                &title,
            )));
        }
        let Some(viewport) = self.viewport else {
            return;
        };
        let title = window_title(self.next_serial);
        let (Some(rect), scale) = (self.layout.as_ref().map(|(_, rect)| *rect), self.scale) else {
            return;
        };
        let builder = egui::ViewportBuilder::default()
            .with_title(title)
            .with_inner_size([rect.width as f32 / scale, rect.height as f32 / scale])
            .with_position(egui::pos2(rect.x as f32 / scale, rect.y as f32 / scale))
            .with_decorations(false)
            .with_resizable(false)
            .with_always_on_top()
            .with_taskbar(false)
            // 不抢焦点：创建时不激活；平台层再补 `WS_EX_NOACTIVATE`。
            .with_active(false);

        let shared = self.shared.clone();
        let items = settings.items.clone();
        ctx.request_repaint_of(viewport);
        ctx.show_viewport_deferred(viewport, builder, move |ctx, class| {
            if let Some(shared) = shared.as_ref() {
                minibar_window(ctx, class, shared, &items);
            }
        });
    }

    /// 隐藏并释放当前 viewport；下次启用重新分配 id。
    fn close(&mut self, ctx: &egui::Context) {
        if let Some(viewport) = self.viewport.take() {
            ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Visible(false));
        }
        self.layout = None;
        self.shared = None;
    }
}

/// deferred viewport 回调：绘制迷你条，并每秒重绘保持数据新鲜。
fn minibar_window(
    ctx: &egui::Context,
    class: ViewportClass,
    shared: &MiniBarShared,
    items: &[MiniBarItem],
) {
    if !matches!(class, ViewportClass::Deferred) {
        tracing::warn!("当前后端不支持 deferred viewport，迷你条无法独立显示");
        return;
    }
    let now = Instant::now();
    let snapshot = shared_store().snapshot(now);
    let palette = theme::bubble_palette(ctx.style().visuals.dark_mode);
    let mut action = None;
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE.fill(palette.card))
        .show(ctx, |ui| {
            action = minibar_ui(
                ui,
                &MiniBarView {
                    snapshot: snapshot.as_ref(),
                    items,
                },
            );
        });
    shared.window.attach(shared.rect());
    if action == Some(MiniBarAction::OpenPreview) {
        shared.request_preview();
    }
    // 迷你条可见时每秒重绘：共享快照由采样线程每秒刷新。
    ctx.request_repaint_after(Duration::from_secs(1));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::sources::status_card::{StatusItem, StatusTone};

    fn work() -> WorkAreaPx {
        WorkAreaPx {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        }
    }

    fn row(label_key: &'static str, value: &str) -> StatusItem {
        StatusItem {
            label: t(label_key).to_owned(),
            value: value.to_owned(),
        }
    }

    fn performance_card() -> StatusCard {
        StatusCard {
            id: "performance".to_owned(),
            title: t("status.card.performance.title").to_owned(),
            items: vec![
                row("status.card.cpu", "23%"),
                row("status.card.memory", "8.0 GB / 16.0 GB（50%）"),
                row("status.card.disk", "100.0 GB 可用（20%）"),
                row("status.card.network", "↓ 1.5 MB/s  ↑ 300.0 KB/s"),
            ],
            tone: StatusTone::Neutral,
        }
    }

    fn battery_card(level: &str) -> StatusCard {
        StatusCard {
            id: "battery".to_owned(),
            title: t("status.card.battery.title").to_owned(),
            items: vec![
                row("status.card.battery.level", level),
                row("status.card.battery.state", "使用电池"),
            ],
            tone: StatusTone::Neutral,
        }
    }

    fn snapshot(cards: Vec<StatusCard>) -> StatusSnapshot {
        StatusSnapshot {
            cards,
            captured_at: Instant::now(),
        }
    }

    #[test]
    fn entries_follow_the_configured_order_and_snapshot_values() {
        let cards = snapshot(vec![performance_card(), battery_card("85%")]);
        let items = [
            MiniBarItem::Battery,
            MiniBarItem::Cpu,
            MiniBarItem::Network,
            MiniBarItem::Memory,
        ];
        let entries = minibar_entries(&items, Some(&cards));
        let order: Vec<MiniBarItem> = entries.iter().map(|entry| entry.item).collect();
        assert_eq!(
            order,
            vec![
                MiniBarItem::Battery,
                MiniBarItem::Cpu,
                MiniBarItem::Network,
                MiniBarItem::Memory
            ],
            "显示项必须按配置顺序排布"
        );
        let value = |item: MiniBarItem| {
            entries
                .iter()
                .find(|entry| entry.item == item)
                .map(|entry| entry.value.clone())
                .unwrap()
        };
        assert_eq!(value(MiniBarItem::Battery), "85%");
        assert_eq!(value(MiniBarItem::Cpu), "23%");
        assert_eq!(value(MiniBarItem::Network), "↓ 1.5 MB/s  ↑ 300.0 KB/s");
        assert_eq!(value(MiniBarItem::Memory), "8.0 GB / 16.0 GB（50%）");
        assert_eq!(
            entries[1].label,
            t("status.card.cpu"),
            "标签复用状态卡片文案"
        );
    }

    #[test]
    fn entries_show_placeholders_without_a_fresh_snapshot() {
        let entries = minibar_entries(&MiniBarItem::ALL, None);
        assert_eq!(entries.len(), 4);
        for entry in &entries {
            assert_eq!(
                entry.value,
                t("status.card.value.unavailable"),
                "{:?} 在快照缺失时应显示占位",
                entry.item
            );
        }
    }

    #[test]
    fn entries_show_placeholders_when_cards_or_values_are_missing() {
        let cards = snapshot(vec![battery_card("42%")]);
        let entries = minibar_entries(&MiniBarItem::ALL, Some(&cards));
        let value = |item: MiniBarItem| {
            entries
                .iter()
                .find(|entry| entry.item == item)
                .map(|entry| entry.value.clone())
                .unwrap()
        };
        assert_eq!(value(MiniBarItem::Battery), "42%");
        for item in [MiniBarItem::Cpu, MiniBarItem::Memory, MiniBarItem::Network] {
            assert_eq!(value(item), t("status.card.value.unavailable"));
        }

        // 卡片存在但该行缺失或为空白时同样显示占位。
        let mut performance = performance_card();
        performance
            .items
            .retain(|row| row.label != t("status.card.network"));
        performance.items[0].value = "   ".to_owned();
        let cards = snapshot(vec![performance]);
        let entries = minibar_entries(&MiniBarItem::ALL, Some(&cards));
        let value = |item: MiniBarItem| {
            entries
                .iter()
                .find(|entry| entry.item == item)
                .map(|entry| entry.value.clone())
                .unwrap()
        };
        assert_eq!(value(MiniBarItem::Cpu), t("status.card.value.unavailable"));
        assert_eq!(
            value(MiniBarItem::Network),
            t("status.card.value.unavailable")
        );
    }

    #[test]
    fn empty_item_list_produces_no_entries() {
        let cards = snapshot(vec![performance_card()]);
        assert!(minibar_entries(&[], Some(&cards)).is_empty());
    }

    #[test]
    fn width_grows_with_items_and_the_bar_sits_above_the_work_area_bottom() {
        assert_eq!(minibar_width_pts(0), MINIBAR_MIN_WIDTH_PTS);
        assert!(
            minibar_width_pts(4) > minibar_width_pts(1),
            "显示项越多越宽"
        );

        let rect = minibar_rect(work(), 1.0, minibar_width_pts(4));
        assert_eq!(rect.height, MINIBAR_HEIGHT_PTS as i32);
        assert_eq!(
            rect.bottom(),
            work().bottom - 8,
            "贴工作区底边（任务栏上方）"
        );
        assert_eq!(
            rect.x + rect.width / 2,
            (work().left + work().right) / 2,
            "水平居中"
        );
    }

    #[test]
    fn rect_scales_with_dpi_and_clamps_to_the_work_area() {
        let scaled = minibar_rect(work(), 1.5, 200.0);
        assert_eq!(scaled.width, 300);
        assert_eq!(scaled.height, 45);
        assert_eq!(scaled.bottom(), work().bottom - 12, "间距同样按 DPI 缩放");

        let clamped = minibar_rect(work(), 1.0, 100_000.0);
        assert_eq!(clamped.width, 1920 - 16, "宽度不超过工作区（含两侧间距）");
        assert_eq!(clamped.x, work().left + 8);
    }

    #[test]
    fn minibar_ui_renders_headlessly_for_every_state() {
        let cards = snapshot(vec![performance_card(), battery_card("85%")]);
        let states: Vec<(Vec<MiniBarItem>, Option<&StatusSnapshot>)> = vec![
            (MiniBarItem::ALL.to_vec(), Some(&cards)),
            (MiniBarItem::ALL.to_vec(), None),
            (vec![MiniBarItem::Battery], Some(&cards)),
            (Vec::new(), Some(&cards)),
        ];
        for (items, snapshot) in states {
            let ctx = egui::Context::default();
            let view = MiniBarView {
                snapshot,
                items: &items,
            };
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let action = minibar_ui(ui, &view);
                    assert!(action.is_none(), "首帧不应触发动作");
                });
            });
        }
    }

    #[test]
    fn update_registers_reuses_and_closes_the_viewport_with_the_settings() {
        use crate::core::config::MiniBarSettings;

        let ctx = egui::Context::default();
        let mut minibar = MiniBar::new(Arc::new(|| {}));
        let enabled = MiniBarSettings {
            enabled: true,
            items: vec![MiniBarItem::Cpu, MiniBarItem::Battery],
        };

        minibar.update(&ctx, &enabled, work(), 1.0);
        let first = minibar.viewport.expect("启用后应登记 viewport");
        // 相同布局不重建窗口。
        minibar.update(&ctx, &enabled, work(), 1.0);
        assert_eq!(minibar.viewport, Some(first));

        minibar.update(&ctx, &MiniBarSettings::default(), work(), 1.0);
        assert!(minibar.viewport.is_none(), "关闭后应停止登记");
        assert!(!minibar.take_preview_request(), "没有点击时不产生请求");

        // 再次启用必须换新 id（与预览面板同一经验，避免复用已销毁窗口）。
        minibar.update(&ctx, &enabled, work(), 1.0);
        assert_ne!(minibar.viewport, Some(first));
    }

    #[test]
    fn minibar_ui_click_opens_the_preview() {
        let cards = snapshot(vec![performance_card(), battery_card("85%")]);
        let ctx = egui::Context::default();
        let view = MiniBarView {
            snapshot: Some(&cards),
            items: &MiniBarItem::ALL,
        };
        let mut clicks = 0;
        for pass in 0..2 {
            let mut input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(480.0, MINIBAR_HEIGHT_PTS),
                )),
                ..Default::default()
            };
            if pass == 1 {
                let pos = egui::pos2(60.0, MINIBAR_HEIGHT_PTS / 2.0);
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
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    if minibar_ui(ui, &view) == Some(MiniBarAction::OpenPreview) {
                        clicks += 1;
                    }
                });
            });
        }
        assert_eq!(clicks, 1, "点击整条应触发一次打开预览");
    }
}
