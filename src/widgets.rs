use windows::core::Interface;
use windows_numerics::Vector2 as D2D_POINT_2F;

use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Brush, ID2D1Factory, ID2D1RenderTarget, ID2D1StrokeStyle, D2D1_ELLIPSE, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING,
};

use crate::anim::{anim_id, Animator, SpringPreset};
use crate::icons::{draw_icon, Icon};
use crate::layout::TextEngine;
use crate::theme::{
    draw_lamp, lerp_color, LampState, NeuShadow, ShadowAtlas, COL_ACCENT, COL_ACCENT_GLOW,
    COL_ACCENT_RING, COL_BG, COL_DARK, COL_HAIRLINE, COL_TEXT, COL_TEXT_2, COL_WARN, R_BTN, R_SEG,
};

#[inline]
pub fn rect_contains(r: D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BtnShape {
    Square,
    Round,
    Wide,
    Quiet,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BtnTone {
    Default,
    Danger,
}

pub struct NeuButtonSpec<'a> {
    pub anim_key: u32,
    pub rect: D2D_RECT_F,
    pub shape: BtnShape,
    pub tone: BtnTone,
    pub on: bool,
    pub hovered: bool,
    pub pressed: bool,
    pub disabled: bool,
    pub icon: Option<(Icon, f32)>,
    pub label: Option<&'a str>,
    pub kbd: Option<&'a str>,
    pub font_size: f32,
}

/// 绘制新拟物按键：同色暖米白底、双向凸起/凹陷阴影、按压 scale(0.95) 弹簧回弹、钴蓝开启/按下强调色
#[allow(clippy::too_many_arguments)]
pub fn draw_neu_button(
    rt: &ID2D1RenderTarget,
    factory: &ID2D1Factory,
    stroke: Option<&ID2D1StrokeStyle>,
    engine: &TextEngine,
    atlas: &mut ShadowAtlas,
    anim: &mut Animator,
    dpi_scale: f32,
    spec: &NeuButtonSpec<'_>,
) {
    let id_scale = anim_id(10, spec.anim_key);
    let target_scale = if spec.pressed && !spec.disabled {
        0.95
    } else {
        1.0
    };
    let preset = if spec.pressed {
        SpringPreset::Fast
    } else {
        SpringPreset::Bounce
    };
    let scale = anim.animate(id_scale, 1.0, target_scale, preset);

    let cx = (spec.rect.left + spec.rect.right) * 0.5;
    let cy = (spec.rect.top + spec.rect.bottom) * 0.5;
    let w = (spec.rect.right - spec.rect.left) * scale;
    let h = (spec.rect.bottom - spec.rect.top) * scale;
    let draw_rect = D2D_RECT_F {
        left: cx - w * 0.5,
        top: cy - h * 0.5,
        right: cx + w * 0.5,
        bottom: cy + h * 0.5,
    };

    let shadow = if spec.disabled {
        NeuShadow::RaisedSm
    } else if spec.pressed || spec.on {
        NeuShadow::Inset
    } else if spec.hovered {
        NeuShadow::RaisedHover
    } else {
        NeuShadow::Raised
    };

    match spec.shape {
        BtnShape::Round => {
            atlas.draw_disc(rt, dpi_scale, cx, cy, w.min(h), shadow, 1.0);
        }
        BtnShape::Square | BtnShape::Wide => {
            atlas.draw_rounded(rt, dpi_scale, draw_rect, R_BTN, shadow, 1.0);
        }
        BtnShape::Quiet if !spec.disabled && (spec.on || spec.pressed || spec.hovered) => {
            let depth = if spec.on || spec.pressed {
                NeuShadow::InsetSm
            } else {
                NeuShadow::RaisedSm
            };
            atlas.draw_rounded(rt, dpi_scale, draw_rect, R_BTN, depth, 1.0);
        }
        BtnShape::Quiet => {}
    }

    let fg = if spec.disabled {
        COL_TEXT_2
    } else if spec.tone == BtnTone::Danger && (spec.hovered || spec.pressed) {
        COL_WARN
    } else if spec.pressed || spec.on {
        COL_ACCENT
    } else {
        COL_TEXT
    };

    if let (Some((icon, isize)), None) = (spec.icon, spec.label) {
        unsafe {
            if let Ok(br) = rt.CreateSolidColorBrush(&fg, None) {
                let base: ID2D1Brush = br.cast().unwrap();
                draw_icon(rt, factory, stroke, icon, cx, cy, isize * scale, &base);
            }
        }
        return;
    }

    // 宽按钮：支持 icon + label + 右侧 kbd 快捷键提示
    let pad_x = 14.0 * scale;
    let mut text_left = draw_rect.left + pad_x;
    if let Some((icon, isize)) = spec.icon {
        let icx = draw_rect.left + pad_x + isize * 0.5 * scale;
        unsafe {
            if let Ok(br) = rt.CreateSolidColorBrush(&fg, None) {
                let base: ID2D1Brush = br.cast().unwrap();
                draw_icon(rt, factory, stroke, icon, icx, cy, isize * scale, &base);
            }
        }
        text_left = icx + isize * 0.5 * scale + 8.0 * scale;
    }

    let mut text_right = draw_rect.right - pad_x;
    if let Some(kbd) = spec.kbd {
        let kw = engine.measure_single_line(kbd, 11.0 * scale, DWRITE_FONT_WEIGHT_MEDIUM, true);
        let krect = D2D_RECT_F {
            left: draw_rect.right - pad_x - kw - 2.0,
            top: draw_rect.top,
            right: draw_rect.right - pad_x,
            bottom: draw_rect.bottom,
        };
        engine.draw_ui_text(
            rt,
            kbd,
            krect,
            11.0 * scale,
            DWRITE_FONT_WEIGHT_MEDIUM,
            COL_TEXT_2,
            true,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            true,
            true,
        );
        text_right = krect.left - 8.0;
    }

    if let Some(label) = spec.label {
        let align = if spec.icon.is_some() && spec.kbd.is_some() {
            DWRITE_TEXT_ALIGNMENT_LEADING
        } else {
            DWRITE_TEXT_ALIGNMENT_CENTER
        };
        let trect = D2D_RECT_F {
            left: if align == DWRITE_TEXT_ALIGNMENT_CENTER && spec.icon.is_none() {
                draw_rect.left + 8.0
            } else {
                text_left
            },
            top: draw_rect.top,
            right: if align == DWRITE_TEXT_ALIGNMENT_CENTER && spec.kbd.is_none() {
                draw_rect.right - 8.0
            } else {
                text_right
            },
            bottom: draw_rect.bottom,
        };
        engine.draw_ui_text(
            rt,
            label,
            trect,
            spec.font_size * scale,
            DWRITE_FONT_WEIGHT_MEDIUM,
            fg,
            false,
            align,
            true,
            true,
        );
    }
}

/// 绘制新拟物开关（58×32 凹槽 + 24px 凸起圆珠弹簧滑行 + 中心 8px 指示灯）
#[allow(clippy::too_many_arguments)]
pub fn draw_toggle(
    rt: &ID2D1RenderTarget,
    atlas: &mut ShadowAtlas,
    anim: &mut Animator,
    dpi_scale: f32,
    anim_key: u32,
    rect: D2D_RECT_F,
    checked: bool,
    pressed: bool,
) {
    // 外凹槽 58x32，圆角 16
    atlas.draw_rounded(rt, dpi_scale, rect, 16.0, NeuShadow::Inset, 1.0);

    let t = anim.animate(
        anim_id(20, anim_key),
        if checked { 1.0 } else { 0.0 },
        if checked { 1.0 } else { 0.0 },
        SpringPreset::Bounce,
    );
    let stretch = anim.animate(
        anim_id(21, anim_key),
        0.0,
        if pressed { 1.0 } else { 0.0 },
        SpringPreset::Fast,
    );

    let knob_h = 24.0;
    let knob_w = 24.0 + 5.0 * stretch;
    let travel = (rect.right - rect.left - 8.0 - knob_w).max(0.0);
    let kx = rect.left + 4.0 + travel * t.clamp(-0.08, 1.08);
    let ky = rect.top + (rect.bottom - rect.top - knob_h) * 0.5;
    let krect = D2D_RECT_F {
        left: kx,
        top: ky,
        right: kx + knob_w,
        bottom: ky + knob_h,
    };
    atlas.draw_rounded(rt, dpi_scale, krect, knob_h * 0.5, NeuShadow::RaisedSm, 1.0);

    let dot_cx = (krect.left + krect.right) * 0.5;
    let dot_cy = (krect.top + krect.bottom) * 0.5;
    let dot_col = lerp_color(COL_DARK, COL_ACCENT, t.clamp(0.0, 1.0));
    unsafe {
        if t > 0.15 {
            if let Ok(glow_b) = rt.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    a: COL_ACCENT_GLOW.a * t.clamp(0.0, 1.0) * 0.45,
                    ..COL_ACCENT
                },
                None,
            ) {
                rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F {
                            X: dot_cx,
                            Y: dot_cy,
                        },
                        radiusX: 7.5,
                        radiusY: 7.5,
                    },
                    &glow_b,
                );
            }
        }
        if let Ok(b) = rt.CreateSolidColorBrush(&dot_col, None) {
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F {
                        X: dot_cx,
                        Y: dot_cy,
                    },
                    radiusX: 4.0,
                    radiusY: 4.0,
                },
                &b,
            );
        }
    }
}

/// 绘制新拟物分段选择器（凹槽 21px 圆角 + 弹簧滑动凸起滑块）
#[allow(clippy::too_many_arguments)]
pub fn draw_segmented(
    rt: &ID2D1RenderTarget,
    engine: &TextEngine,
    atlas: &mut ShadowAtlas,
    anim: &mut Animator,
    dpi_scale: f32,
    anim_key: u32,
    rect: D2D_RECT_F,
    labels: &[&str],
    selected_idx: usize,
    hovered_idx: Option<usize>,
) {
    if labels.is_empty() {
        return;
    }
    atlas.draw_rounded(rt, dpi_scale, rect, R_SEG, NeuShadow::Inset, 1.0);

    let pad = 5.0;
    let inner_w = (rect.right - rect.left - pad * 2.0).max(10.0);
    let seg_w = inner_w / labels.len() as f32;
    let anim_idx = anim.animate(
        anim_id(30, anim_key),
        selected_idx as f32,
        selected_idx as f32,
        SpringPreset::Soft,
    );

    let thumb = D2D_RECT_F {
        left: rect.left + pad + anim_idx * seg_w,
        top: rect.top + pad,
        right: rect.left + pad + (anim_idx + 1.0) * seg_w,
        bottom: rect.bottom - pad,
    };
    atlas.draw_rounded(rt, dpi_scale, thumb, R_BTN, NeuShadow::RaisedSm, 1.0);

    for (i, &label) in labels.iter().enumerate() {
        let cell = D2D_RECT_F {
            left: rect.left + pad + i as f32 * seg_w,
            top: rect.top + pad,
            right: rect.left + pad + (i as f32 + 1.0) * seg_w,
            bottom: rect.bottom - pad,
        };
        let is_active = i == selected_idx;
        let col = if is_active {
            COL_ACCENT
        } else if hovered_idx == Some(i) {
            COL_TEXT
        } else {
            COL_TEXT_2
        };
        let weight = if is_active {
            DWRITE_FONT_WEIGHT_SEMI_BOLD
        } else {
            DWRITE_FONT_WEIGHT_MEDIUM
        };
        engine.draw_ui_text(
            rt,
            label,
            cell,
            13.5,
            weight,
            col,
            false,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            true,
            true,
        );
    }
}

/// 计算旋钮（164×164）对应的目标值（270° 行程，-135° 到 +135°）
pub fn knob_value_from_point(
    cx: f32,
    cy: f32,
    px: f32,
    py: f32,
    min: i32,
    max: i32,
    step: i32,
) -> i32 {
    const SWEEP: f32 = 135.0;
    let dx = px - cx;
    let dy = py - cy;
    let mut deg = dx.atan2(-dy).to_degrees();
    deg = deg.clamp(-SWEEP, SWEEP);
    let t = (deg + SWEEP) / (SWEEP * 2.0);
    let raw = min as f32 + t * (max - min) as f32;
    let steps = ((raw - min as f32) / step as f32).round() as i32;
    (min + steps * step).clamp(min, max)
}

/// 绘制新拟物正圆旋钮（164×164：外圈刻度点 + 112px 凸起圆盘 + 80px 内凹圆环 + 钴蓝指针珠 + 等宽数值）
#[allow(clippy::too_many_arguments)]
pub fn draw_knob(
    rt: &ID2D1RenderTarget,
    engine: &TextEngine,
    atlas: &mut ShadowAtlas,
    anim: &mut Animator,
    dpi_scale: f32,
    anim_key: u32,
    cx: f32,
    cy: f32,
    value: i32,
    min: i32,
    max: i32,
    step: i32,
    major_every: i32,
    unit: &str,
    grabbing: bool,
) {
    const SWEEP_DEG: f32 = 135.0;
    let range = (max - min).max(1) as f32;
    let total_steps = ((max - min) / step.max(1)).max(1);
    let target_t = ((value - min) as f32 / range).clamp(0.0, 1.0);
    let cur_t = anim.animate(
        anim_id(40, anim_key),
        target_t,
        target_t,
        SpringPreset::Bounce,
    );
    let grab_s = anim.animate(
        anim_id(41, anim_key),
        1.0,
        if grabbing { 0.97 } else { 1.0 },
        SpringPreset::Fast,
    );

    // 1. 外圈刻度点（半径 68px）
    unsafe {
        let b_off = rt.CreateSolidColorBrush(&COL_DARK, None).ok();
        let b_on = rt.CreateSolidColorBrush(&COL_ACCENT, None).ok();
        let b_glow = rt
            .CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    a: COL_ACCENT_GLOW.a * 0.4,
                    ..COL_ACCENT
                },
                None,
            )
            .ok();
        for i in 0..=total_steps {
            let frac = i as f32 / total_steps as f32;
            let deg = -SWEEP_DEG + frac * SWEEP_DEG * 2.0;
            let rad = deg.to_radians();
            let tx = cx + rad.sin() * 68.0;
            let ty = cy - rad.cos() * 68.0;
            let lit = min + i * step <= value;
            let major = i % major_every.max(1) == 0;
            let r = if major { 3.0 } else { 2.0 };
            if lit {
                if let Some(ref bg) = b_glow {
                    rt.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F { X: tx, Y: ty },
                            radiusX: r + 2.5,
                            radiusY: r + 2.5,
                        },
                        bg,
                    );
                }
            }
            if let Some(ref br) = if lit { &b_on } else { &b_off } {
                rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { X: tx, Y: ty },
                        radiusX: r,
                        radiusY: r,
                    },
                    br,
                );
            }
        }
    }

    // 2. 正圆凸起旋钮本体（112px） + 内凹圆环（80px）
    let outer_d = 112.0 * grab_s;
    let inner_d = 80.0 * grab_s;
    atlas.draw_disc(rt, dpi_scale, cx, cy, outer_d, NeuShadow::Raised, 1.0);
    atlas.draw_disc(rt, dpi_scale, cx, cy, inner_d, NeuShadow::InsetSm, 1.0);

    // 3. 钴蓝发光指针圆点（沿圆盘内缘旋转）
    let angle_rad = (-SWEEP_DEG + cur_t * SWEEP_DEG * 2.0).to_radians();
    let ptr_r = (outer_d * 0.5 - 11.0 * grab_s).max(20.0);
    let px = cx + angle_rad.sin() * ptr_r;
    let py = cy - angle_rad.cos() * ptr_r;
    unsafe {
        if let Ok(bg) = rt.CreateSolidColorBrush(
            &D2D1_COLOR_F {
                a: COL_ACCENT_GLOW.a * 0.45,
                ..COL_ACCENT
            },
            None,
        ) {
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { X: px, Y: py },
                    radiusX: 7.0,
                    radiusY: 7.0,
                },
                &bg,
            );
        }
        if let Ok(br) = rt.CreateSolidColorBrush(&COL_ACCENT, None) {
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { X: px, Y: py },
                    radiusX: 4.0,
                    radiusY: 4.0,
                },
                &br,
            );
        }
    }

    // 4. 中心等宽数字 + 单位
    let val_str = value.to_string();
    let val_w =
        engine.measure_single_line(&val_str, 24.0 * grab_s, DWRITE_FONT_WEIGHT_SEMI_BOLD, true);
    let unit_w = if unit.is_empty() {
        0.0
    } else {
        engine.measure_single_line(unit, 11.0 * grab_s, DWRITE_FONT_WEIGHT_MEDIUM, true) + 2.0
    };
    let total_w = val_w + unit_w;
    let start_x = cx - total_w * 0.5;
    engine.draw_ui_text(
        rt,
        &val_str,
        D2D_RECT_F {
            left: start_x,
            top: cy - 16.0,
            right: start_x + val_w + 4.0,
            bottom: cy + 16.0,
        },
        24.0 * grab_s,
        DWRITE_FONT_WEIGHT_SEMI_BOLD,
        COL_ACCENT,
        true,
        DWRITE_TEXT_ALIGNMENT_LEADING,
        true,
        true,
    );
    if !unit.is_empty() {
        engine.draw_ui_text(
            rt,
            unit,
            D2D_RECT_F {
                left: start_x + val_w + 2.0,
                top: cy - 4.0,
                right: start_x + total_w + 6.0,
                bottom: cy + 14.0,
            },
            11.0 * grab_s,
            DWRITE_FONT_WEIGHT_MEDIUM,
            COL_TEXT_2,
            true,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            true,
            true,
        );
    }
}

/// 阅读底部进度条（180×14 凹槽 + 钴蓝发光填充）
pub fn draw_progress_bar(
    rt: &ID2D1RenderTarget,
    atlas: &mut ShadowAtlas,
    dpi_scale: f32,
    rect: D2D_RECT_F,
    progress: f32,
) {
    atlas.draw_rounded(rt, dpi_scale, rect, 7.0, NeuShadow::InsetSm, 1.0);
    let p = progress.clamp(0.0, 1.0);
    if p <= 0.001 {
        return;
    }
    let inner_w = (rect.right - rect.left - 6.0).max(0.0);
    let fill_w = (inner_w * p).max(6.0).min(inner_w);
    let fill = D2D_RECT_F {
        left: rect.left + 3.0,
        top: rect.top + 3.0,
        right: rect.left + 3.0 + fill_w,
        bottom: rect.bottom - 3.0,
    };
    unsafe {
        if let Ok(b) = rt.CreateSolidColorBrush(&COL_ACCENT, None) {
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: fill,
                    radiusX: 4.0,
                    radiusY: 4.0,
                },
                &b,
            );
        }
    }
}

/// 底部弹出 Toast（带发光指示灯与新拟物凸起卡片）
pub fn draw_toasts(
    rt: &ID2D1RenderTarget,
    engine: &TextEngine,
    atlas: &mut ShadowAtlas,
    dpi_scale: f32,
    win_w: f32,
    win_h: f32,
    toasts: &[(String, bool)], // (text, is_warn)
) {
    if toasts.is_empty() {
        return;
    }
    let mut y = win_h - 78.0;
    for (text, is_warn) in toasts.iter().rev() {
        let tw = engine
            .measure_single_line(text, 13.0, DWRITE_FONT_WEIGHT_MEDIUM, false)
            .min(win_w * 0.7 - 56.0);
        let box_w = tw + 56.0;
        let box_h = 38.0;
        let rect = D2D_RECT_F {
            left: (win_w - box_w) * 0.5,
            top: y - box_h,
            right: (win_w + box_w) * 0.5,
            bottom: y,
        };
        atlas.draw_rounded(rt, dpi_scale, rect, R_BTN, NeuShadow::Raised, 1.0);
        draw_lamp(
            atlas,
            rt,
            dpi_scale,
            rect.left + 20.0,
            (rect.top + rect.bottom) * 0.5,
            if *is_warn {
                LampState::Warn
            } else {
                LampState::On
            },
            1.0,
        );
        engine.draw_ui_text(
            rt,
            text,
            D2D_RECT_F {
                left: rect.left + 36.0,
                top: rect.top,
                right: rect.right - 16.0,
                bottom: rect.bottom,
            },
            13.0,
            DWRITE_FONT_WEIGHT_MEDIUM,
            COL_TEXT,
            false,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            true,
            false,
        );
        y -= box_h + 12.0;
    }
}

#[allow(dead_code)]
fn _keep_imports() {
    let _ = (COL_BG, COL_HAIRLINE, COL_ACCENT_RING);
}
