//! 性能控制台自绘渲染原语。
//!
//! 只负责图形：圆角矩形、渐变、圆点圆环、折线与面积曲线、裁剪与辉光。
//! 文字一律走 egui 文本管线，保证主题一致与读屏可用。

use eframe::egui::{self, pos2, Color32, CornerRadius, Painter, Rect, Shape, Stroke};

use crate::ui::theme::SettingsPalette;

/// 控制台语义配色；由设置页主题色派生，跟随深浅色。
#[derive(Clone, Copy)]
pub struct RenderPalette {
    pub card: Color32,
    pub border: Color32,
    pub text: Color32,
    pub text_secondary: Color32,
    pub hint: Color32,
    pub accent: Color32,
    pub success: Color32,
    pub warning: Color32,
    pub danger: Color32,
    /// 曲线与系列配色，最多四条。
    pub series: [Color32; 4],
}

impl RenderPalette {
    pub fn from_settings(palette: &SettingsPalette) -> Self {
        // 浅色主题用更深的系列色，避免细线在白底上对比不足。
        let fourth = if is_light(palette.card) {
            Color32::from_rgb(122, 79, 192)
        } else {
            Color32::from_rgb(176, 124, 240)
        };
        Self {
            card: palette.card,
            border: palette.border,
            text: palette.text,
            text_secondary: palette.text_secondary,
            hint: palette.hint,
            accent: palette.accent,
            success: palette.success,
            warning: palette.warning,
            danger: palette.danger,
            series: [palette.accent, palette.success, palette.warning, fourth],
        }
    }
}

/// 卡片底色是否为浅色，用于选择系列色亮度。
fn is_light(card: Color32) -> bool {
    card.r() as u32 + card.g() as u32 + card.b() as u32 > 384
}

fn corner_radius(radius: f32) -> CornerRadius {
    CornerRadius::same(radius.round().max(0.0) as u8)
}

/// 圆角矩形填充。
pub fn rounded_fill(painter: &Painter, rect: Rect, radius: f32, color: Color32) {
    painter.rect_filled(rect, corner_radius(radius), color);
}

/// 实心圆点，用于状态与图例。
pub fn dot(painter: &Painter, center: egui::Pos2, radius: f32, color: Color32) {
    painter.circle_filled(center, radius.max(0.0), color);
}

/// 读数环：轨道圆 + 从 12 点方向顺时针的进度弧。
pub fn ring(
    painter: &Painter,
    center: egui::Pos2,
    radius: f32,
    width: f32,
    percent: f32,
    track: Color32,
    color: Color32,
) {
    painter.circle_stroke(center, radius, Stroke::new(width, track));
    arc(
        painter,
        center,
        radius,
        -std::f32::consts::FRAC_PI_2,
        percent,
        width,
        color,
    );
}

/// 圆弧：`start` 为起始角（弧度），`sweep` 为 0–1 的比例，顺时针。
pub fn arc(
    painter: &Painter,
    center: egui::Pos2,
    radius: f32,
    start: f32,
    sweep: f32,
    width: f32,
    color: Color32,
) {
    let sweep = sweep.clamp(0.0, 1.0) * std::f32::consts::TAU;
    if sweep <= 0.0 || radius <= 0.0 {
        return;
    }
    // 按弧长拆段，半径越大段数越多，保证大环也平滑。
    let steps = ((sweep.abs() * radius) / 2.0).ceil().max(8.0) as usize;
    let points: Vec<egui::Pos2> = (0..=steps)
        .map(|index| {
            let angle = start + sweep * index as f32 / steps as f32;
            pos2(
                center.x + radius * angle.cos(),
                center.y + radius * angle.sin(),
            )
        })
        .collect();
    painter.add(Shape::Path(egui::epaint::PathShape::line(
        points,
        egui::epaint::PathStroke::new(width, color),
    )));
}

/// 把 0–1 的序列映射到矩形坐标。
fn curve_points(rect: Rect, values: &[f32]) -> Vec<egui::Pos2> {
    let count = values.len();
    let step = if count > 1 {
        rect.width() / (count - 1) as f32
    } else {
        0.0
    };
    values
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let x = rect.left() + step * index as f32;
            let y = rect.bottom() - value.clamp(0.0, 1.0) * rect.height();
            pos2(x, y)
        })
        .collect()
}

/// 折线（曲线），裁剪在矩形内，样本不足或区域为空时静默跳过。
pub fn curve(painter: &Painter, rect: Rect, values: &[f32], width: f32, color: Color32) {
    if values.len() < 2 || rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    let points = curve_points(rect, values);
    painter
        .with_clip_rect(rect)
        .add(Shape::Path(egui::epaint::PathShape::line(
            points,
            egui::epaint::PathStroke::new(width, color),
        )));
}

/// 曲线下方的面积填充，用于历史区间的强弱表达。
pub fn area_curve(painter: &Painter, rect: Rect, values: &[f32], color: Color32) {
    if values.len() < 2 || rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    let mut points = curve_points(rect, values);
    points.push(pos2(rect.right(), rect.bottom()));
    points.push(pos2(rect.left(), rect.bottom()));
    painter
        .with_clip_rect(rect)
        .add(Shape::Path(egui::epaint::PathShape {
            points,
            closed: true,
            fill: color,
            stroke: egui::epaint::PathStroke::NONE,
        }));
}

/// 两个颜色按线性比例混合，用于数值过渡与阈值渐变。
pub fn lerp_color(from: Color32, to: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    Color32::from_rgb(
        egui::lerp(f32::from(from.r())..=f32::from(to.r()), t) as u8,
        egui::lerp(f32::from(from.g())..=f32::from(to.g()), t) as u8,
        egui::lerp(f32::from(from.b())..=f32::from(to.b()), t) as u8,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw(mut frame: impl FnMut(&Painter)) -> egui::FullOutput {
        let ctx = egui::Context::default();
        ctx.run(egui::RawInput::default(), |ctx| {
            let painter = ctx.layer_painter(egui::LayerId::background());
            frame(&painter);
        })
    }

    fn rect() -> Rect {
        Rect::from_min_size(pos2(10.0, 10.0), egui::vec2(100.0, 60.0))
    }

    #[test]
    fn rounded_fill_emits_a_rect() {
        let output = draw(|painter| {
            rounded_fill(painter, rect(), 8.0, Color32::RED);
        });
        let rects: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                Shape::Rect(shape) => Some(shape),
                _ => None,
            })
            .collect();
        assert_eq!(rects.len(), 1, "只绘制一个填充矩形：{:?}", output.shapes);
        assert_eq!(rects[0].fill, Color32::RED);
    }

    #[test]
    fn curve_and_area_emit_paths() {
        let output = draw(|painter| {
            curve(painter, rect(), &[0.2, 0.6, 0.4], 2.0, Color32::RED);
            area_curve(painter, rect(), &[0.2, 0.6, 0.4], Color32::BLUE);
        });
        let paths: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                Shape::Path(shape) => Some(shape),
                _ => None,
            })
            .collect();
        assert_eq!(paths.len(), 2, "折线与面积各一条路径：{:?}", output.shapes);
        assert!(!paths[0].closed, "折线不闭合");
        assert!(paths[1].closed, "面积闭合");
    }

    #[test]
    fn curve_needs_two_samples_and_a_non_empty_rect() {
        let output = draw(|painter| {
            curve(painter, rect(), &[0.5], 2.0, Color32::RED);
            curve(
                painter,
                Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(0.0, 10.0)),
                &[0.2, 0.5],
                2.0,
                Color32::RED,
            );
        });
        assert!(
            output
                .shapes
                .iter()
                .all(|clipped| !matches!(&clipped.shape, Shape::Path(_))),
            "样本不足或区域为空时不应绘制：{:?}",
            output.shapes
        );
    }

    #[test]
    fn ring_draws_track_and_progress() {
        let output = draw(|painter| {
            ring(
                painter,
                pos2(50.0, 50.0),
                20.0,
                4.0,
                0.5,
                Color32::GRAY,
                Color32::RED,
            );
        });
        assert!(
            output
                .shapes
                .iter()
                .any(|clipped| matches!(&clipped.shape, Shape::Circle(_))),
            "读数环应绘制轨道圆：{:?}",
            output.shapes
        );
        assert!(
            output
                .shapes
                .iter()
                .any(|clipped| matches!(&clipped.shape, Shape::Path(_))),
            "读数环应绘制进度弧：{:?}",
            output.shapes
        );
    }

    #[test]
    fn lerp_color_hits_both_ends() {
        let red = Color32::from_rgb(255, 0, 0);
        let blue = Color32::from_rgb(0, 0, 255);
        assert_eq!(lerp_color(red, blue, 0.0), red);
        assert_eq!(lerp_color(red, blue, 1.0), blue);
        let middle = lerp_color(red, blue, 0.5);
        assert!(
            middle.r() < 255 && middle.b() > 0,
            "中间色应同时含红蓝：{middle:?}"
        );
    }
}
