//! 气泡几何布局：工作区 → 卡片矩形与窗口矩形（纯逻辑，不依赖 egui）。
//!
//! M1-02 只实现默认的右下锚点；九宫格在 #3 扩展，但这里已经按
//! 「工作区 + 逻辑尺寸 + scale」的形式建模，扩展时只需增加锚点分支。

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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkAreaPx {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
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
        }
    }
}

/// 一次布局的结果：窗口矩形与卡片矩形都是物理像素、屏幕坐标。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub window: RectPx,
    pub card: RectPx,
}

/// 计算默认右下锚点：卡片距工作区右侧/底部各 `work_margin`，
/// 窗口在卡片四周外扩 `shadow_padding` 以容纳柔和阴影。
///
/// 屏幕小于卡片时卡片贴住工作区左上角（窗口阴影可能被裁掉，属预期）。
pub fn place_bottom_right(work: WorkAreaPx, scale: f32, metrics: &BubbleMetrics) -> Placement {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let card_w = (metrics.card.width * scale).round().max(0.0) as i32;
    let card_h = (metrics.card.height * scale).round().max(0.0) as i32;
    let margin = (metrics.work_margin * scale).round().max(0.0) as i32;
    let shadow = (metrics.shadow_padding * scale).round().max(0.0) as i32;

    let card_x = (work.right - margin - card_w).max(work.left);
    let card_y = (work.bottom - margin - card_h).max(work.top);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn metric() -> BubbleMetrics {
        BubbleMetrics::default()
    }

    #[test]
    fn places_card_sixteen_points_from_primary_work_area_corner() {
        let work = WorkAreaPx {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040, // 1080 高、任务栏 40
        };
        let placement = place_bottom_right(work, 1.0, &metric());
        assert_eq!(
            placement.card,
            RectPx {
                x: 1524,
                y: 928,
                width: 380,
                height: 96
            }
        );
        assert_eq!(
            placement.window,
            RectPx {
                x: 1500,
                y: 904,
                width: 428,
                height: 144
            }
        );
    }

    #[test]
    fn card_offset_within_window_equals_shadow_padding() {
        let work = WorkAreaPx {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        for scale in [1.0f32, 1.25, 1.5, 2.0] {
            let placement = place_bottom_right(work, scale, &metric());
            assert_eq!(
                placement.card.x - placement.window.x,
                placement.card.y - placement.window.y,
                "scale {scale}"
            );
        }
    }

    #[test]
    fn scales_card_margin_and_shadow_by_dpi() {
        let work = WorkAreaPx {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        let placement = place_bottom_right(work, 1.5, &metric());
        // 卡片 570×144，边距 24，阴影 36。
        assert_eq!(
            placement.card,
            RectPx {
                x: 1326,
                y: 872,
                width: 570,
                height: 144
            }
        );
        assert_eq!(
            placement.window,
            RectPx {
                x: 1290,
                y: 836,
                width: 642,
                height: 216
            }
        );
    }

    #[test]
    fn supports_work_area_with_non_zero_origin() {
        let work = WorkAreaPx {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1040,
        };
        let placement = place_bottom_right(work, 1.0, &metric());
        assert_eq!(placement.card.x, -396);
        assert_eq!(placement.card.y, 928);
    }

    #[test]
    fn clamps_card_into_work_area_on_small_screens() {
        let work = WorkAreaPx {
            left: 0,
            top: 0,
            right: 320,
            bottom: 200,
        };
        let placement = place_bottom_right(work, 1.0, &metric());
        assert_eq!(placement.card.x, 0);
        assert_eq!(placement.card.y, 88);
    }

    #[test]
    fn invalid_scale_falls_back_to_one() {
        let work = WorkAreaPx {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        let reference = place_bottom_right(work, 1.0, &metric());
        for invalid in [0.0f32, -2.0, f32::NAN, f32::INFINITY] {
            assert_eq!(place_bottom_right(work, invalid, &metric()), reference);
        }
    }

    #[test]
    fn rounded_card_is_fully_inside_window() {
        let work = WorkAreaPx {
            left: 0,
            top: 0,
            right: 1366,
            bottom: 728,
        };
        let placement = place_bottom_right(work, 1.25, &metric());
        assert!(placement.window.x <= placement.card.x);
        assert!(placement.window.y <= placement.card.y);
        assert!(placement.window.right() >= placement.card.right());
        assert!(placement.window.bottom() >= placement.card.bottom());
    }
}
