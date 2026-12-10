//! 气泡几何布局：工作区 + 锚点 → 卡片矩形与窗口矩形（纯逻辑，不依赖 egui）。
//!
//! 度量沿用 plan.md §2.2：卡片距被锚定的工作区边缘 16 逻辑点，窗口在卡片四周
//! 外扩 24 逻辑点容纳柔和阴影。所有输出都是物理像素、屏幕坐标，由调用方直接
//! 交给 `SetWindowPos`；逻辑点尺寸只在绘制与命中换算时除以 DPI 比例。

use serde::{Deserialize, Serialize};

/// 九宫格锚点：气泡组停靠的屏幕位置（plan.md §2.2），默认右下。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Anchor {
    TopLeft,
    TopCenter,
    TopRight,
    LeftCenter,
    Center,
    RightCenter,
    BottomLeft,
    BottomCenter,
    #[default]
    BottomRight,
}

/// 锚点在工作区内的水平/垂直对齐方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edge {
    /// 左侧或顶部。
    Start,
    Center,
    /// 右侧或底部。
    End,
}

impl Anchor {
    /// 行优先顺序（上→下、左→右），供设置界面的 3×3 选择器与测试遍历。
    pub const ALL: [Anchor; 9] = [
        Anchor::TopLeft,
        Anchor::TopCenter,
        Anchor::TopRight,
        Anchor::LeftCenter,
        Anchor::Center,
        Anchor::RightCenter,
        Anchor::BottomLeft,
        Anchor::BottomCenter,
        Anchor::BottomRight,
    ];

    /// 在 3×3 网格中的 (行, 列)，均从 0 开始，0 为顶部/左侧。
    pub fn grid_position(self) -> (usize, usize) {
        let index = Self::ALL
            .iter()
            .position(|candidate| *candidate == self)
            .unwrap_or(8);
        (index / 3, index % 3)
    }

    /// 设置界面按钮文案的 i18n key。
    pub fn label_key(self) -> &'static str {
        match self {
            Anchor::TopLeft => "anchor.top_left",
            Anchor::TopCenter => "anchor.top_center",
            Anchor::TopRight => "anchor.top_right",
            Anchor::LeftCenter => "anchor.left_center",
            Anchor::Center => "anchor.center",
            Anchor::RightCenter => "anchor.right_center",
            Anchor::BottomLeft => "anchor.bottom_left",
            Anchor::BottomCenter => "anchor.bottom_center",
            Anchor::BottomRight => "anchor.bottom_right",
        }
    }

    fn edge_x(self) -> Edge {
        match self {
            Anchor::TopLeft | Anchor::LeftCenter | Anchor::BottomLeft => Edge::Start,
            Anchor::TopCenter | Anchor::Center | Anchor::BottomCenter => Edge::Center,
            Anchor::TopRight | Anchor::RightCenter | Anchor::BottomRight => Edge::End,
        }
    }

    fn edge_y(self) -> Edge {
        match self {
            Anchor::TopLeft | Anchor::TopCenter | Anchor::TopRight => Edge::Start,
            Anchor::LeftCenter | Anchor::Center | Anchor::RightCenter => Edge::Center,
            Anchor::BottomLeft | Anchor::BottomCenter | Anchor::BottomRight => Edge::End,
        }
    }
}

/// 逻辑尺寸（egui 点）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SizePts {
    pub width: f32,
    pub height: f32,
}

/// 物理像素矩形（Win32 屏幕坐标）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RectPx {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl RectPx {
    pub fn right(&self) -> i32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.height
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
}

/// 显示器工作区（物理像素，已排除任务栏）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorkAreaPx {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    /// 任务栏占用屏幕边缘的尺寸（物理像素）；靠边锚点与屏幕边缘保留该距离。
    pub taskbar: i32,
}

/// 气泡窗口的尺寸参数。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BubbleMetrics {
    /// 卡片逻辑尺寸（不含阴影留白）。
    pub card: SizePts,
    /// 卡片距工作区边缘的逻辑距离。
    pub work_margin: f32,
    /// 窗口内四周为阴影预留的逻辑留白。
    pub shadow_padding: f32,
    /// 堆叠组内相邻气泡之间的逻辑间距。
    pub stack_gap: f32,
    /// 用户设置的气泡大小比例（1.0 = 标准）；只放大卡片与内容，不动边距/阴影/间距。
    pub user_scale: f32,
}

impl Default for BubbleMetrics {
    fn default() -> Self {
        Self {
            // 参照 plan.md §2.2：宽 380，正文最多两行。
            card: SizePts {
                width: 380.0,
                height: 96.0,
            },
            work_margin: 16.0,
            shadow_padding: 24.0,
            stack_gap: 8.0,
            user_scale: 1.0,
        }
    }
}

/// 一次布局的结果：窗口矩形与卡片矩形都是物理像素、屏幕坐标。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub window: RectPx,
    pub card: RectPx,
}

/// 按锚点计算单条气泡的布局：卡片距被锚定的工作区边缘 `work_margin`，
/// 窗口在卡片四周外扩 `shadow_padding` 以容纳柔和阴影。
///
/// 等价于 `place_stack(..., 1, 0)`；保留为单条布局的语义基准与测试参照。
/// 屏幕小于卡片时卡片贴住工作区左上角（窗口阴影可能被裁掉，属预期）。
#[allow(dead_code)]
pub fn place(work: WorkAreaPx, anchor: Anchor, scale: f32, metrics: &BubbleMetrics) -> Placement {
    place_stack(work, anchor, scale, metrics, 1, 0)
}

/// 靠边方向的边距（物理像素）：优先任务栏高度，未探测到时回退 `work_margin`。
///
/// 任务栏高度本身是物理像素（系统已按 DPI 缩放），不再乘缩放比例。
fn edge_margin_px(edge: Edge, work_margin: f32, taskbar: i32, scale: f32) -> i32 {
    match edge {
        Edge::Start | Edge::End if taskbar > 0 => taskbar,
        _ => (work_margin * scale).round().max(0.0) as i32,
    }
}

/// 当前工作区高度最多能容纳的堆叠条数（至少 1）。
///
/// 用于把用户配置的同屏上限收敛到屏幕可容纳的条数，避免堆叠超出工作区。
pub fn max_stack_fit(work: WorkAreaPx, scale: f32, metrics: &BubbleMetrics) -> usize {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let user_scale = if metrics.user_scale.is_finite() && metrics.user_scale > 0.0 {
        metrics.user_scale
    } else {
        1.0
    };
    let px = |points: f32| (points * scale).round().max(0.0);
    let card_h = px(metrics.card.height * user_scale).max(1.0);
    let margin = if work.taskbar > 0 {
        work.taskbar as f32
    } else {
        px(metrics.work_margin)
    };
    let gap = px(metrics.stack_gap);
    let work_h = (work.bottom - work.top) as f32;
    let avail = work_h - 2.0 * margin + gap;
    if avail <= 0.0 {
        return 1;
    }
    (avail / (card_h + gap)).floor().max(1.0) as usize
}

/// 按锚点计算堆叠组里第 `index` 条气泡的布局（`index` 从 0 开始）。
///
/// 约定：
/// - 底部锚点：组最下面一条是槽位 0（最新通知），组向上生长；
/// - 顶部与中部锚点：组最上面一条是槽位 0，组向下生长；
/// - 中部锚点整组围绕工作区垂直中心居中；
/// - 组内相邻气泡间隔 `metrics.stack_gap`，其余边距与单条布局一致。
///
/// `count` 至少按 1 处理，`index` 超出范围时收敛到最后一个槽位；整组放不下
/// 时沿用单条的裁剪策略——每条卡片各自夹在工作区内（可能重叠，但都可见）。
pub fn place_stack(
    work: WorkAreaPx,
    anchor: Anchor,
    scale: f32,
    metrics: &BubbleMetrics,
    count: usize,
    index: usize,
) -> Placement {
    // 上限 64 只防恶意/误用参数导致整数运算越界；真实堆叠不超过 3 条。
    let count = count.clamp(1, 64) as i32;
    let index = (index.min(count as usize - 1)) as i32;
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let px = |points: f32| (points * scale).round().max(0.0) as i32;
    let user_scale = if metrics.user_scale.is_finite() && metrics.user_scale > 0.0 {
        metrics.user_scale
    } else {
        1.0
    };
    let card_w = px(metrics.card.width * user_scale);
    let card_h = px(metrics.card.height * user_scale);
    let margin_x = edge_margin_px(anchor.edge_x(), metrics.work_margin, work.taskbar, scale);
    let margin_y = edge_margin_px(anchor.edge_y(), metrics.work_margin, work.taskbar, scale);
    let shadow = px(metrics.shadow_padding);
    let gap = px(metrics.stack_gap);
    let stride = card_h.saturating_add(gap);

    let card_x = axis_position(work.left, work.right, card_w, margin_x, anchor.edge_x());
    let card_y = match anchor.edge_y() {
        // 顶部：最新一条贴住顶边，向下生长。
        Edge::Start => work
            .top
            .saturating_add(margin_y)
            .saturating_add(index.saturating_mul(stride)),
        // 底部：最新一条贴住底边，向上生长。
        Edge::End => work
            .bottom
            .saturating_sub(margin_y)
            .saturating_sub(card_h)
            .saturating_sub(index.saturating_mul(stride)),
        // 中部：整组垂直居中，最新一条在组顶部、向下生长。
        Edge::Center => {
            let group_h = card_h
                .saturating_mul(count)
                .saturating_add(gap.saturating_mul(count - 1));
            let group_top = work.top + (work.bottom - work.top - group_h) / 2;
            group_top.saturating_add(index.saturating_mul(stride))
        }
    };
    let card_y = card_y.clamp(work.top, (work.bottom - card_h).max(work.top));
    let card = RectPx {
        x: card_x,
        y: card_y,
        width: card_w,
        height: card_h,
    };
    let window = RectPx {
        x: card_x - shadow,
        y: card_y - shadow,
        width: card_w + 2 * shadow,
        height: card_h + 2 * shadow,
    };
    Placement { window, card }
}

/// 以卡片中心为基准把布局放大 `factor` 倍，并夹回工作区。
///
/// 用于鬼畜模式的同步强调：9 条气泡按同一倍率放大，视觉上从各自锚点向外膨胀。
/// 卡片中心保持不变；放大后超出工作区时贴回边缘（与单条布局的夹回策略一致）。
/// 窗口阴影随倍率同步放大。`factor` 非法（NaN/≤0）时按 1.0 处理。
pub fn scale_placement_centered(base: Placement, work: WorkAreaPx, factor: f32) -> Placement {
    let factor = if factor.is_finite() && factor > 0.0 {
        factor
    } else {
        1.0
    };
    if (factor - 1.0).abs() < f32::EPSILON {
        return base;
    }

    let card = base.card;
    let center_x = card.x as f32 + card.width as f32 / 2.0;
    let center_y = card.y as f32 + card.height as f32 / 2.0;
    let new_w = (card.width as f32 * factor).round().max(1.0) as i32;
    let new_h = (card.height as f32 * factor).round().max(1.0) as i32;
    let new_x = (center_x - new_w as f32 / 2.0).round() as i32;
    let new_y = (center_y - new_h as f32 / 2.0).round() as i32;
    let new_x = new_x.clamp(work.left, (work.right - new_w).max(work.left));
    let new_y = new_y.clamp(work.top, (work.bottom - new_h).max(work.top));

    let card = RectPx {
        x: new_x,
        y: new_y,
        width: new_w,
        height: new_h,
    };
    let base_shadow = (base.card.x - base.window.x).max(base.card.y - base.window.y);
    let shadow = (base_shadow as f32 * factor).round().max(0.0) as i32;
    let window = RectPx {
        x: card.x - shadow,
        y: card.y - shadow,
        width: card.width + 2 * shadow,
        height: card.height + 2 * shadow,
    };
    Placement { window, card }
}

/// 单轴定位：`Start`/`End` 各距工作区边 `margin`，`Center` 居中；
/// 放不下时贴住工作区起点（左上），保证卡片尽量可见。
fn axis_position(start: i32, end: i32, size: i32, margin: i32, edge: Edge) -> i32 {
    let desired = match edge {
        Edge::Start => start.saturating_add(margin),
        Edge::End => end.saturating_sub(margin).saturating_sub(size),
        Edge::Center => {
            let offset = ((end - start - size) as f32 / 2.0).round() as i32;
            start.saturating_add(offset)
        }
    };
    desired.clamp(start, (end - size).max(start))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metric() -> BubbleMetrics {
        BubbleMetrics::default()
    }

    /// 1920×1080、任务栏 40 的主屏工作区。
    fn work_1920() -> WorkAreaPx {
        WorkAreaPx {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
            taskbar: 40,
        }
    }

    #[test]
    fn nine_anchors_place_card_at_scale_one() {
        // 卡片 380×96、靠边边距 40（任务栏高度）：列 x = 40 / 770 / 1500，行 y = 40 / 472 / 904。
        let expected = [
            (Anchor::TopLeft, (40, 40)),
            (Anchor::TopCenter, (770, 40)),
            (Anchor::TopRight, (1500, 40)),
            (Anchor::LeftCenter, (40, 472)),
            (Anchor::Center, (770, 472)),
            (Anchor::RightCenter, (1500, 472)),
            (Anchor::BottomLeft, (40, 904)),
            (Anchor::BottomCenter, (770, 904)),
            (Anchor::BottomRight, (1500, 904)),
        ];
        for (anchor, (x, y)) in expected {
            let placement = place(work_1920(), anchor, 1.0, &metric());
            assert_eq!(
                placement.card,
                RectPx {
                    x,
                    y,
                    width: 380,
                    height: 96
                },
                "{anchor:?}"
            );
        }
    }

    #[test]
    fn max_stack_fit_is_bounded_by_work_height_and_scale() {
        let work = work_1920();
        // 卡片 96 + 间距 8 = 104；靠边边距 40（任务栏）；可用 1040-80+8=968；968/104=9.3 → 9。
        assert_eq!(max_stack_fit(work, 1.0, &metric()), 9);
        // 200% DPI：卡片 192、间距 16、边距仍 40（物理像素不缩放）；可用 976；976/208=4.69 → 4。
        assert_eq!(max_stack_fit(work, 2.0, &metric()), 4);
        // 超小工作区至少 1。
        let tiny = WorkAreaPx {
            left: 0,
            top: 0,
            right: 100,
            bottom: 50,
            taskbar: 0,
        };
        assert_eq!(max_stack_fit(tiny, 1.0, &metric()), 1);
    }

    #[test]
    fn nine_anchors_scale_by_dpi() {
        // 150%：卡片 570×144、阴影 36；靠边边距仍 40（任务栏物理像素不随 DPI 缩放）。
        // 列 x = 40 / 675 / 1310，行 y = 40 / 448 / 856。
        let expected = [
            (Anchor::TopLeft, (40, 40)),
            (Anchor::TopCenter, (675, 40)),
            (Anchor::TopRight, (1310, 40)),
            (Anchor::LeftCenter, (40, 448)),
            (Anchor::Center, (675, 448)),
            (Anchor::RightCenter, (1310, 448)),
            (Anchor::BottomLeft, (40, 856)),
            (Anchor::BottomCenter, (675, 856)),
            (Anchor::BottomRight, (1310, 856)),
        ];
        for (anchor, (x, y)) in expected {
            let placement = place(work_1920(), anchor, 1.5, &metric());
            assert_eq!(
                placement.card,
                RectPx {
                    x,
                    y,
                    width: 570,
                    height: 144
                },
                "{anchor:?}"
            );
            assert_eq!(
                placement.window,
                RectPx {
                    x: x - 36,
                    y: y - 36,
                    width: 642,
                    height: 216
                },
                "{anchor:?}"
            );
        }
    }

    #[test]
    fn nine_anchors_respect_non_zero_work_area_origin() {
        // 副屏在主屏左侧：x ∈ [-1920, 0]，y 不变。
        let work = WorkAreaPx {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1040,
            taskbar: 0,
        };
        let expected = [
            (Anchor::TopLeft, (-1904, 16)),
            (Anchor::TopCenter, (-1150, 16)),
            (Anchor::TopRight, (-396, 16)),
            (Anchor::LeftCenter, (-1904, 472)),
            (Anchor::Center, (-1150, 472)),
            (Anchor::RightCenter, (-396, 472)),
            (Anchor::BottomLeft, (-1904, 928)),
            (Anchor::BottomCenter, (-1150, 928)),
            (Anchor::BottomRight, (-396, 928)),
        ];
        for (anchor, (x, y)) in expected {
            let placement = place(work, anchor, 1.0, &metric());
            assert_eq!((placement.card.x, placement.card.y), (x, y), "{anchor:?}");
        }
    }

    #[test]
    fn anchors_clamp_to_work_area_on_small_screens() {
        // 宽度放不下 380 的卡片：所有锚点都贴住工作区左边，不留 16 点边距。
        let narrow = WorkAreaPx {
            left: 0,
            top: 0,
            right: 320,
            bottom: 200,
            taskbar: 0,
        };
        for anchor in Anchor::ALL {
            let placement = place(narrow, anchor, 1.0, &metric());
            assert_eq!(placement.card.x, 0, "{anchor:?}");
        }
        assert_eq!(
            place(narrow, Anchor::BottomRight, 1.0, &metric()).card.y,
            88
        );
        assert_eq!(place(narrow, Anchor::Center, 1.0, &metric()).card.y, 52);

        // 高度也放不下 96 的卡片：所有锚点贴住工作区顶边。
        let short = WorkAreaPx {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 80,
            taskbar: 0,
        };
        for anchor in Anchor::ALL {
            let placement = place(short, anchor, 1.0, &metric());
            assert_eq!(placement.card.y, 0, "{anchor:?}");
        }
    }

    #[test]
    fn window_wraps_card_with_shadow_padding_for_every_anchor() {
        for anchor in Anchor::ALL {
            for scale in [1.0f32, 1.25, 1.5, 2.0] {
                let placement = place(work_1920(), anchor, scale, &metric());
                let shadow = (24.0 * scale).round() as i32;
                assert_eq!(placement.window.x, placement.card.x - shadow, "{anchor:?}");
                assert_eq!(placement.window.y, placement.card.y - shadow, "{anchor:?}");
                assert_eq!(
                    placement.window.width,
                    placement.card.width + 2 * shadow,
                    "{anchor:?}"
                );
                assert_eq!(
                    placement.window.height,
                    placement.card.height + 2 * shadow,
                    "{anchor:?}"
                );
            }
        }
    }

    #[test]
    fn invalid_scale_falls_back_to_one() {
        for anchor in Anchor::ALL {
            let reference = place(work_1920(), anchor, 1.0, &metric());
            for invalid in [0.0f32, -2.0, f32::NAN, f32::INFINITY] {
                assert_eq!(
                    place(work_1920(), anchor, invalid, &metric()),
                    reference,
                    "{anchor:?} @ {invalid}"
                );
            }
        }
    }

    #[test]
    fn user_scale_enlarges_card_without_touching_margins_or_shadow() {
        let metrics = BubbleMetrics {
            user_scale: 1.25,
            ..BubbleMetrics::default()
        };
        let placement = place(work_1920(), Anchor::BottomRight, 1.0, &metrics);
        assert_eq!(placement.card.width, 475, "380 × 1.25");
        assert_eq!(placement.card.height, 120, "96 × 1.25");
        assert_eq!(placement.card.x, 1920 - 40 - 475, "靠边边距取任务栏高度 40");
        assert_eq!(placement.card.y, 1040 - 40 - 120, "靠边边距取任务栏高度 40");
        assert_eq!(placement.window.x, placement.card.x - 24, "阴影留白仍 24");
        assert_eq!(
            placement.window.width,
            placement.card.width + 48,
            "窗口随卡片变大"
        );
    }

    #[test]
    fn default_anchor_is_bottom_right() {
        assert_eq!(Anchor::default(), Anchor::BottomRight);
    }

    #[test]
    fn centered_scale_keeps_card_center_and_grows_window() {
        // 居中锚点周围有足够空间，放大后不被夹回，中心保持不变。
        let base = place(work_1920(), Anchor::Center, 1.0, &metric());
        let scaled = scale_placement_centered(base, work_1920(), 1.331);
        let base_center = (
            base.card.x + base.card.width / 2,
            base.card.y + base.card.height / 2,
        );
        let scaled_center = (
            scaled.card.x + scaled.card.width / 2,
            scaled.card.y + scaled.card.height / 2,
        );
        assert_eq!(base_center, scaled_center, "放大应保持卡片中心");
        assert!((scaled.card.width as f32 - 380.0 * 1.331).abs() < 1.5);
        assert!((scaled.card.height as f32 - 96.0 * 1.331).abs() < 1.5);
        let shadow = (24.0f32 * 1.331).round() as i32;
        assert_eq!(scaled.window.width, scaled.card.width + 2 * shadow);
        assert_eq!(scaled.window.height, scaled.card.height + 2 * shadow);
    }

    #[test]
    fn centered_scale_is_identity_at_one_and_clamps_to_work_area() {
        for anchor in Anchor::ALL {
            let base = place(work_1920(), anchor, 1.0, &metric());
            assert_eq!(scale_placement_centered(base, work_1920(), 1.0), base);
            for invalid in [0.0f32, -2.0, f32::NAN, f32::INFINITY] {
                assert_eq!(
                    scale_placement_centered(base, work_1920(), invalid),
                    base,
                    "{anchor:?} @ {invalid}"
                );
            }
        }

        // 放大后仍放得下时，越界方向被夹回工作区（此处恰好贴右/下边缘）。
        let narrow = WorkAreaPx {
            left: 0,
            top: 0,
            right: 700,
            bottom: 300,
            taskbar: 0,
        };
        let base = place(narrow, Anchor::BottomRight, 1.0, &metric());
        let scaled = scale_placement_centered(base, narrow, 1.331);
        assert!(scaled.card.x >= narrow.left);
        assert!(scaled.card.right() <= narrow.right);
        assert!(scaled.card.y >= narrow.top);
        assert!(scaled.card.bottom() <= narrow.bottom);
    }

    #[test]
    fn single_bubble_stack_matches_place() {
        for anchor in Anchor::ALL {
            for scale in [1.0f32, 1.25, 1.5, 2.0] {
                assert_eq!(
                    place_stack(work_1920(), anchor, scale, &metric(), 1, 0),
                    place(work_1920(), anchor, scale, &metric()),
                    "{anchor:?} @ {scale}"
                );
            }
        }
    }

    #[test]
    fn bottom_anchor_stacks_upwards_with_newest_at_the_bottom_edge() {
        for anchor in [
            Anchor::BottomLeft,
            Anchor::BottomCenter,
            Anchor::BottomRight,
        ] {
            let single = place(work_1920(), anchor, 1.0, &metric());
            let cards: Vec<_> = (0..3)
                .map(|index| place_stack(work_1920(), anchor, 1.0, &metric(), 3, index))
                .map(|placement| placement.card)
                .collect();
            assert_eq!(cards[0].y, single.card.y, "{anchor:?} 最新一条贴底边");
            assert_eq!(cards[0].x, single.card.x, "{anchor:?}");
            // 卡片 96 + 间距 8：每向上一层抬高 104。
            assert_eq!(
                (cards[0].y, cards[1].y, cards[2].y),
                (904, 904 - 104, 904 - 208),
                "{anchor:?}"
            );
            for index in 1..3 {
                assert_eq!(cards[index].x, cards[0].x, "{anchor:?} 竖列对齐");
            }
        }
    }

    #[test]
    fn top_anchor_stacks_downwards_with_newest_at_the_top_edge() {
        for anchor in [Anchor::TopLeft, Anchor::TopCenter, Anchor::TopRight] {
            let single = place(work_1920(), anchor, 1.0, &metric());
            let cards: Vec<_> = (0..3)
                .map(|index| place_stack(work_1920(), anchor, 1.0, &metric(), 3, index))
                .map(|placement| placement.card)
                .collect();
            assert_eq!(cards[0].y, single.card.y, "{anchor:?} 最新一条贴顶边");
            assert_eq!(
                (cards[0].y, cards[1].y, cards[2].y),
                (40, 40 + 104, 40 + 208),
                "{anchor:?}"
            );
        }
    }

    #[test]
    fn middle_anchors_center_the_whole_group_vertically() {
        for anchor in [Anchor::LeftCenter, Anchor::Center, Anchor::RightCenter] {
            for count in 1..=3usize {
                let cards: Vec<_> = (0..count)
                    .map(|index| {
                        place_stack(work_1920(), anchor, 1.0, &metric(), count, index).card
                    })
                    .collect();
                let top = cards.first().expect("至少一条").y;
                let bottom = cards.last().expect("至少一条").bottom();
                let group_center = (top + bottom) as f32 / 2.0;
                assert!(
                    (group_center - 520.0).abs() <= 1.0,
                    "{anchor:?} count {count} 整组应对齐工作区垂直中心，center {group_center}"
                );
                // 最新一条在组顶部，向下生长。
                for pair in cards.windows(2) {
                    assert_eq!(pair[1].y - pair[0].y, 104, "{anchor:?}");
                }
            }
        }
        assert_eq!(
            place_stack(work_1920(), Anchor::Center, 1.0, &metric(), 2, 0)
                .card
                .y,
            420
        );
        assert_eq!(
            place_stack(work_1920(), Anchor::Center, 1.0, &metric(), 3, 0)
                .card
                .y,
            368
        );
    }

    #[test]
    fn stack_grows_by_dpi_scaled_stride() {
        // 150%：卡片 570×144，间距 12，步长 156。
        let bottom: Vec<_> = (0..2)
            .map(|index| place_stack(work_1920(), Anchor::BottomRight, 1.5, &metric(), 2, index))
            .collect();
        assert_eq!((bottom[0].card.y, bottom[1].card.y), (856, 700));
        assert_eq!(bottom[0].card.x, 1310);
        assert_eq!(
            bottom[0].window,
            RectPx {
                x: 1310 - 36,
                y: 856 - 36,
                width: 570 + 72,
                height: 144 + 72,
            }
        );

        let centered: Vec<_> = (0..3)
            .map(|index| place_stack(work_1920(), Anchor::Center, 1.5, &metric(), 3, index))
            .map(|placement| placement.card)
            .collect();
        assert_eq!(
            centered.iter().map(|card| card.y).collect::<Vec<_>>(),
            vec![292, 448, 604]
        );
        assert_eq!(centered.last().map(|card| card.bottom()), Some(748));
    }

    #[test]
    fn stack_clamps_every_card_into_small_work_areas() {
        let short = WorkAreaPx {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 80,
            taskbar: 0,
        };
        for anchor in Anchor::ALL {
            for index in 0..3 {
                assert_eq!(
                    place_stack(short, anchor, 1.0, &metric(), 3, index).card.y,
                    0,
                    "{anchor:?} #{index}"
                );
            }
        }

        let narrow = WorkAreaPx {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 200,
            taskbar: 0,
        };
        let ys: Vec<_> = (0..3)
            .map(|index| {
                place_stack(narrow, Anchor::Center, 1.0, &metric(), 3, index)
                    .card
                    .y
            })
            .collect();
        assert_eq!(ys, vec![0, 52, 104], "整组放不下时每条卡片各自夹回工作区");
    }

    #[test]
    fn stack_sanitizes_zero_count_and_out_of_range_index() {
        for anchor in Anchor::ALL {
            assert_eq!(
                place_stack(work_1920(), anchor, 1.0, &metric(), 0, 5),
                place(work_1920(), anchor, 1.0, &metric()),
                "{anchor:?}"
            );
            assert_eq!(
                place_stack(work_1920(), anchor, 1.0, &metric(), 2, 99),
                place_stack(work_1920(), anchor, 1.0, &metric(), 2, 1),
                "{anchor:?} 超出范围的槽位应收敛到最后一个"
            );
        }
    }

    #[test]
    fn anchor_grid_positions_match_row_major_order() {
        for (index, anchor) in Anchor::ALL.iter().enumerate() {
            assert_eq!(anchor.grid_position(), (index / 3, index % 3), "{anchor:?}");
        }
        // 九宫格必须两两不同，否则选择器会出现重复项。
        let unique: std::collections::HashSet<_> = Anchor::ALL.iter().collect();
        assert_eq!(unique.len(), 9);
    }

    #[test]
    fn edge_anchors_keep_taskbar_height_from_screen_edge() {
        let work = work_1920();
        let card = place(work, Anchor::BottomRight, 1.0, &metric()).card;
        assert_eq!(work.right - card.right(), 40, "右缘应留任务栏高度");
        assert_eq!(work.bottom - card.bottom(), 40, "下缘应留任务栏高度");
        let card = place(work, Anchor::TopLeft, 1.0, &metric()).card;
        assert_eq!(card.x - work.left, 40, "左缘应留任务栏高度");
        assert_eq!(card.y - work.top, 40, "上缘应留任务栏高度");
    }

    #[test]
    fn taskbar_height_zero_falls_back_to_work_margin() {
        let work = WorkAreaPx {
            taskbar: 0,
            ..work_1920()
        };
        let card = place(work, Anchor::BottomRight, 1.0, &metric()).card;
        assert_eq!(work.right - card.right(), 16, "未探测到任务栏时回退 16");
        assert_eq!(work.bottom - card.bottom(), 16);
    }

    #[test]
    fn centered_anchor_is_unaffected_by_taskbar_height() {
        // 中心锚点靠居中定位，边距不参与。
        let with_taskbar = place(work_1920(), Anchor::Center, 1.0, &metric());
        let without = place(
            WorkAreaPx {
                taskbar: 0,
                ..work_1920()
            },
            Anchor::Center,
            1.0,
            &metric(),
        );
        assert_eq!(with_taskbar, without);
    }
}
