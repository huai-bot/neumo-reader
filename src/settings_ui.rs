use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Factory, ID2D1RenderTarget, ID2D1StrokeStyle, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
};
use windows_numerics::Vector2 as D2D_POINT_2F;

use crate::anim::Animator;
use crate::icons::Icon;
use crate::layout::TextEngine;
use crate::state::{
    format_hotkey, AppPaths, CardSplit, CloseAction, ContentWidth, HotkeyAction, PeekView,
    Settings, FONT_MAX, FONT_MIN, OVERLAY_ACTIONS,
};
use crate::theme::{
    draw_flat_scrollbar, draw_lamp, rgba, LampState, NeuShadow, ShadowAtlas, COL_ACCENT,
    COL_ACCENT_RING, COL_HAIRLINE, COL_TEXT, COL_TEXT_2, COL_WARN, R_BTN, R_CARD,
};
use crate::widgets::{
    draw_knob, draw_neu_button, draw_segmented, draw_toggle, BtnShape, BtnTone, NeuButtonSpec,
};

use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
pub enum SettingsHit {
    Backdrop,
    Close,
    CloseAction(CloseAction),
    ToggleRestore,
    ToggleRemember,
    ResetFont,
    KnobFont { cx: f32, cy: f32 },
    ContentWidth(ContentWidth),
    ToggleRenderHtml,
    OverlayToggle,
    ToggleOverlayBlur,
    KnobOpacity { cx: f32, cy: f32 },
    OverlayFont(f32),
    OverlayView(PeekView),
    CardSplit(CardSplit),
    ToggleAutoAdvance,
    HotkeyRecord(HotkeyAction),
    HotkeyToggle(HotkeyAction),
    ResetOverlayHotkeys,
    ToggleAutoReload,
    OpenDataDir,
}

pub struct SettingsRenderOutput {
    pub card_rect: D2D_RECT_F,
    pub content_height: f32,
    pub viewport_height: f32,
    pub hits: Vec<(D2D_RECT_F, SettingsHit)>,
}

#[allow(clippy::too_many_arguments)]
pub fn render_settings_modal(
    rt: &ID2D1RenderTarget,
    factory: &ID2D1Factory,
    stroke: Option<&ID2D1StrokeStyle>,
    engine: &TextEngine,
    atlas: &mut ShadowAtlas,
    anim: &mut Animator,
    dpi_scale: f32,
    win_w: f32,
    win_h: f32,
    scroll_top: f32,
    settings: &Settings,
    paths: &AppPaths,
    hotkey_errors: &HashMap<HotkeyAction, String>,
    recording: Option<(HotkeyAction, String)>,
    local_hk_err: Option<(HotkeyAction, String)>,
    hovered: Option<&SettingsHit>,
    pressed: Option<&SettingsHit>,
    grabbing_knob: Option<u8>, // 1=font, 2=opacity
) -> SettingsRenderOutput {
    let mut hits = Vec::new();

    // 1. 暖米白半透明遮罩
    unsafe {
        if let Ok(b) = rt.CreateSolidColorBrush(&rgba(0xF2, 0xE8, 0xE0, 0.78), None) {
            rt.FillRectangle(
                &D2D_RECT_F {
                    left: 0.0,
                    top: 0.0,
                    right: win_w,
                    bottom: win_h,
                },
                &b,
            );
        }
    }
    hits.push((
        D2D_RECT_F {
            left: 0.0,
            top: 0.0,
            right: win_w,
            bottom: win_h,
        },
        SettingsHit::Backdrop,
    ));

    // 2. 弹窗卡片（min(660, 92vw), max 88vh, 24px 圆角凸起）
    let card_w = (win_w * 0.92).min(660.0).max(460.0);
    let card_h = (win_h * 0.88).min(780.0).max(380.0);
    let card_rect = D2D_RECT_F {
        left: (win_w - card_w) * 0.5,
        top: (win_h - card_h) * 0.5,
        right: (win_w + card_w) * 0.5,
        bottom: (win_h + card_h) * 0.5,
    };
    atlas.draw_rounded(rt, dpi_scale, card_rect, R_CARD, NeuShadow::Raised, 1.0);

    // 卡片头部固定不随列表滚动
    let pad_x = 32.0;
    let head_h = 66.0;
    engine.draw_ui_text(
        rt,
        "设置",
        D2D_RECT_F {
            left: card_rect.left + pad_x,
            top: card_rect.top + 18.0,
            right: card_rect.right - 80.0,
            bottom: card_rect.top + head_h,
        },
        20.0,
        DWRITE_FONT_WEIGHT_SEMI_BOLD,
        COL_TEXT,
        false,
        DWRITE_TEXT_ALIGNMENT_LEADING,
        true,
        false,
    );
    let close_rect = D2D_RECT_F {
        left: card_rect.right - pad_x - 36.0,
        top: card_rect.top + 22.0,
        right: card_rect.right - pad_x,
        bottom: card_rect.top + 58.0,
    };
    draw_neu_button(
        rt,
        factory,
        stroke,
        engine,
        atlas,
        anim,
        dpi_scale,
        &NeuButtonSpec {
            anim_key: 500,
            rect: close_rect,
            shape: BtnShape::Square,
            tone: BtnTone::Default,
            on: false,
            hovered: hovered == Some(&SettingsHit::Close),
            pressed: pressed == Some(&SettingsHit::Close),
            disabled: false,
            icon: Some((Icon::Close, 18.0)),
            label: None,
            kbd: None,
            font_size: 13.0,
        },
    );
    hits.push((close_rect, SettingsHit::Close));

    // 3. 滚动画布区
    let vp_rect = D2D_RECT_F {
        left: card_rect.left + 8.0,
        top: card_rect.top + head_h,
        right: card_rect.right - 8.0,
        bottom: card_rect.bottom - 14.0,
    };
    let vp_h = (vp_rect.bottom - vp_rect.top).max(100.0);
    let inner_l = card_rect.left + pad_x;
    let inner_r = card_rect.right - pad_x;
    let mut y = vp_rect.top + 4.0 - scroll_top;
    let y0 = y;

    unsafe {
        rt.PushAxisAlignedClip(
            &vp_rect,
            windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        );
    }

    let push_hit = |hits: &mut Vec<(D2D_RECT_F, SettingsHit)>, r: D2D_RECT_F, h: SettingsHit| {
        if r.bottom >= vp_rect.top && r.top <= vp_rect.bottom {
            hits.push((r, h));
        }
    };

    let draw_group = |title: &str, y: &mut f32| {
        *y += 14.0;
        engine.draw_ui_text(
            rt,
            title,
            D2D_RECT_F {
                left: inner_l,
                top: *y,
                right: inner_r,
                bottom: *y + 22.0,
            },
            12.0,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            COL_TEXT_2,
            false,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            true,
            false,
        );
        *y += 26.0;
    };

    let draw_divider = |y: f32| unsafe {
        if let Ok(b) = rt.CreateSolidColorBrush(&COL_HAIRLINE, None) {
            rt.DrawLine(
                D2D_POINT_2F { X: inner_l, Y: y },
                D2D_POINT_2F { X: inner_r, Y: y },
                &b,
                1.0,
                None,
            );
        }
    };

    let draw_row_label = |title: &str, desc: Option<&str>, top: f32, h: f32| {
        if let Some(d) = desc {
            engine.draw_ui_text(
                rt,
                title,
                D2D_RECT_F {
                    left: inner_l,
                    top: top + 6.0,
                    right: inner_r - 240.0,
                    bottom: top + 28.0,
                },
                14.5,
                DWRITE_FONT_WEIGHT_MEDIUM,
                COL_TEXT,
                false,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                true,
                false,
            );
            engine.draw_ui_text(
                rt,
                d,
                D2D_RECT_F {
                    left: inner_l,
                    top: top + 28.0,
                    right: inner_r - 240.0,
                    bottom: top + h - 4.0,
                },
                12.0,
                DWRITE_FONT_WEIGHT_MEDIUM,
                COL_TEXT_2,
                false,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                false,
                false,
            );
        } else {
            engine.draw_ui_text(
                rt,
                title,
                D2D_RECT_F {
                    left: inner_l,
                    top,
                    right: inner_r - 240.0,
                    bottom: top + h,
                },
                14.5,
                DWRITE_FONT_WEIGHT_MEDIUM,
                COL_TEXT,
                false,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                true,
                false,
            );
        }
    };

    let mut draw_hotkey_row =
        |action: HotkeyAction,
         title: &str,
         desc: Option<&str>,
         anim_idx: u32,
         y: &mut f32,
         has_top_div: bool,
         atlas: &mut ShadowAtlas,
         anim: &mut Animator,
         hits: &mut Vec<(D2D_RECT_F, SettingsHit)>| {
            if has_top_div {
                draw_divider(*y);
            }
            let val = settings.hotkeys.get(action);
            let enabled = *settings.hotkey_enabled.get(action);
            let is_rec = recording.as_ref().is_some_and(|(a, _)| *a == action);
            let err_msg = if is_rec {
                None
            } else if let Some((a, ref m)) = local_hk_err {
                if a == action {
                    Some(m.as_str())
                } else if enabled {
                    hotkey_errors.get(&action).map(|s| s.as_str())
                } else {
                    None
                }
            } else if enabled {
                hotkey_errors.get(&action).map(|s| s.as_str())
            } else {
                None
            };

            let row_h = if err_msg.is_some() {
                76.0
            } else if desc.is_some() {
                62.0
            } else {
                58.0
            };
            draw_row_label(title, desc, *y, 56.0);

            // 右侧：热键框(168×36) + 间距 14 + 开关(58×32)
            let toggle_r = D2D_RECT_F {
                left: inner_r - 58.0,
                top: *y + 13.0,
                right: inner_r,
                bottom: *y + 45.0,
            };
            let field_r = D2D_RECT_F {
                left: toggle_r.left - 14.0 - 168.0,
                top: *y + 11.0,
                right: toggle_r.left - 14.0,
                bottom: *y + 47.0,
            };
            let f_hit = SettingsHit::HotkeyRecord(action);
            let f_shadow = if hovered == Some(&f_hit) || is_rec {
                NeuShadow::Inset
            } else {
                NeuShadow::InsetSm
            };
            atlas.draw_rounded(rt, dpi_scale, field_r, R_BTN, f_shadow, 1.0);
            if is_rec {
                unsafe {
                    if let Ok(b) = rt.CreateSolidColorBrush(&COL_ACCENT_RING, None) {
                        rt.DrawRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: field_r,
                                radiusX: R_BTN,
                                radiusY: R_BTN,
                            },
                            &b,
                            2.5,
                            None,
                        );
                    }
                }
            }
            let field_text = if is_rec {
                let prev = recording.as_ref().map(|(_, p)| p.as_str()).unwrap_or("");
                if prev.is_empty() {
                    "请按下组合键…".to_string()
                } else {
                    prev.to_string()
                }
            } else {
                format_hotkey(val)
            };
            let field_col = if is_rec {
                COL_ACCENT
            } else if err_msg.is_some() {
                COL_WARN
            } else if enabled && !val.is_empty() {
                COL_TEXT
            } else {
                COL_TEXT_2
            };
            engine.draw_ui_text(
                rt,
                &field_text,
                field_r,
                13.0,
                DWRITE_FONT_WEIGHT_MEDIUM,
                field_col,
                true,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                true,
                true,
            );
            push_hit(hits, field_r, f_hit);

            let t_hit = SettingsHit::HotkeyToggle(action);
            draw_toggle(
                rt,
                atlas,
                anim,
                dpi_scale,
                anim_idx,
                toggle_r,
                enabled,
                pressed == Some(&t_hit),
            );
            push_hit(hits, toggle_r, t_hit);

            if let Some(msg) = err_msg {
                engine.draw_ui_text(
                    rt,
                    msg,
                    D2D_RECT_F {
                        left: inner_r - 290.0,
                        top: *y + 50.0,
                        right: inner_r,
                        bottom: *y + row_h - 4.0,
                    },
                    11.5,
                    DWRITE_FONT_WEIGHT_MEDIUM,
                    COL_WARN,
                    false,
                    DWRITE_TEXT_ALIGNMENT_TRAILING,
                    true,
                    false,
                );
            }
            *y += row_h;
        };

    /* ---- 分组：常规 ---- */
    draw_group("常规", &mut y);
    draw_hotkey_row(
        HotkeyAction::ShowMain,
        "显示主窗口",
        Some("全局热键"),
        510,
        &mut y,
        false,
        atlas,
        anim,
        &mut hits,
    );
    draw_divider(y);
    draw_row_label("关闭窗口时", None, y, 64.0);
    let seg_close = D2D_RECT_F {
        left: inner_r - 246.0,
        top: y + 10.0,
        right: inner_r,
        bottom: y + 54.0,
    };
    let close_idx = match settings.close_action {
        CloseAction::Ask => 0,
        CloseAction::Tray => 1,
        CloseAction::Exit => 2,
    };
    let close_hov = match hovered {
        Some(SettingsHit::CloseAction(CloseAction::Ask)) => Some(0),
        Some(SettingsHit::CloseAction(CloseAction::Tray)) => Some(1),
        Some(SettingsHit::CloseAction(CloseAction::Exit)) => Some(2),
        _ => None,
    };
    draw_segmented(
        rt,
        engine,
        atlas,
        anim,
        dpi_scale,
        501,
        seg_close,
        &["询问", "收到托盘", "退出"],
        close_idx,
        close_hov,
    );
    let sw3 = (seg_close.right - seg_close.left - 10.0) / 3.0;
    for (i, v) in [CloseAction::Ask, CloseAction::Tray, CloseAction::Exit]
        .into_iter()
        .enumerate()
    {
        push_hit(
            &mut hits,
            D2D_RECT_F {
                left: seg_close.left + 5.0 + i as f32 * sw3,
                top: seg_close.top + 5.0,
                right: seg_close.left + 5.0 + (i as f32 + 1.0) * sw3,
                bottom: seg_close.bottom - 5.0,
            },
            SettingsHit::CloseAction(v),
        );
    }
    y += 64.0;

    /* ---- 分组：阅读恢复 ---- */
    draw_group("阅读恢复", &mut y);
    draw_row_label("启动时恢复上次阅读", None, y, 56.0);
    let tr1 = D2D_RECT_F {
        left: inner_r - 58.0,
        top: y + 12.0,
        right: inner_r,
        bottom: y + 44.0,
    };
    draw_toggle(
        rt,
        atlas,
        anim,
        dpi_scale,
        520,
        tr1,
        settings.restore_last_session,
        pressed == Some(&SettingsHit::ToggleRestore),
    );
    push_hit(&mut hits, tr1, SettingsHit::ToggleRestore);
    y += 56.0;

    draw_divider(y);
    draw_row_label("记住每个文件的阅读位置", None, y, 56.0);
    let tr2 = D2D_RECT_F {
        left: inner_r - 58.0,
        top: y + 12.0,
        right: inner_r,
        bottom: y + 44.0,
    };
    draw_toggle(
        rt,
        atlas,
        anim,
        dpi_scale,
        521,
        tr2,
        settings.remember_positions,
        pressed == Some(&SettingsHit::ToggleRemember),
    );
    push_hit(&mut hits, tr2, SettingsHit::ToggleRemember);
    y += 56.0;

    /* ---- 分组：显示 ---- */
    draw_group("显示", &mut y);
    // 正文字号旋钮行（176px 高）
    engine.draw_ui_text(
        rt,
        "正文字号",
        D2D_RECT_F {
            left: inner_l,
            top: y + 44.0,
            right: inner_r - 190.0,
            bottom: y + 68.0,
        },
        14.5,
        DWRITE_FONT_WEIGHT_MEDIUM,
        COL_TEXT,
        false,
        DWRITE_TEXT_ALIGNMENT_LEADING,
        true,
        false,
    );
    let reset_font_r = D2D_RECT_F {
        left: inner_l,
        top: y + 80.0,
        right: inner_l + 114.0,
        bottom: y + 114.0,
    };
    draw_neu_button(
        rt,
        factory,
        stroke,
        engine,
        atlas,
        anim,
        dpi_scale,
        &NeuButtonSpec {
            anim_key: 530,
            rect: reset_font_r,
            shape: BtnShape::Wide,
            tone: BtnTone::Default,
            on: false,
            hovered: hovered == Some(&SettingsHit::ResetFont),
            pressed: pressed == Some(&SettingsHit::ResetFont),
            disabled: false,
            icon: None,
            label: Some("恢复默认 16"),
            kbd: None,
            font_size: 13.0,
        },
    );
    push_hit(&mut hits, reset_font_r, SettingsHit::ResetFont);
    let f_cx = inner_r - 82.0;
    let f_cy = y + 88.0;
    draw_knob(
        rt,
        engine,
        atlas,
        anim,
        dpi_scale,
        531,
        f_cx,
        f_cy,
        settings.font_size.round() as i32,
        FONT_MIN as i32,
        FONT_MAX as i32,
        1,
        4,
        "px",
        grabbing_knob == Some(1),
    );
    push_hit(
        &mut hits,
        D2D_RECT_F {
            left: f_cx - 82.0,
            top: f_cy - 82.0,
            right: f_cx + 82.0,
            bottom: f_cy + 82.0,
        },
        SettingsHit::KnobFont { cx: f_cx, cy: f_cy },
    );
    y += 176.0;

    draw_divider(y);
    draw_row_label("正文宽度", None, y, 64.0);
    let seg_w = D2D_RECT_F {
        left: inner_r - 260.0,
        top: y + 10.0,
        right: inner_r,
        bottom: y + 54.0,
    };
    let w_idx = match settings.content_width {
        ContentWidth::Narrow => 0,
        ContentWidth::Medium => 1,
        ContentWidth::Wide => 2,
        ContentWidth::Full => 3,
    };
    let w_hov = match hovered {
        Some(SettingsHit::ContentWidth(ContentWidth::Narrow)) => Some(0),
        Some(SettingsHit::ContentWidth(ContentWidth::Medium)) => Some(1),
        Some(SettingsHit::ContentWidth(ContentWidth::Wide)) => Some(2),
        Some(SettingsHit::ContentWidth(ContentWidth::Full)) => Some(3),
        _ => None,
    };
    draw_segmented(
        rt,
        engine,
        atlas,
        anim,
        dpi_scale,
        532,
        seg_w,
        &["窄", "适中", "宽", "铺满"],
        w_idx,
        w_hov,
    );
    let sw4 = (seg_w.right - seg_w.left - 10.0) / 4.0;
    for (i, v) in [
        ContentWidth::Narrow,
        ContentWidth::Medium,
        ContentWidth::Wide,
        ContentWidth::Full,
    ]
    .into_iter()
    .enumerate()
    {
        push_hit(
            &mut hits,
            D2D_RECT_F {
                left: seg_w.left + 5.0 + i as f32 * sw4,
                top: seg_w.top + 5.0,
                right: seg_w.left + 5.0 + (i as f32 + 1.0) * sw4,
                bottom: seg_w.bottom - 5.0,
            },
            SettingsHit::ContentWidth(v),
        );
    }
    y += 64.0;

    draw_divider(y);
    draw_row_label("渲染 Markdown 中的 HTML", None, y, 56.0);
    let tr_html = D2D_RECT_F {
        left: inner_r - 58.0,
        top: y + 12.0,
        right: inner_r,
        bottom: y + 44.0,
    };
    draw_toggle(
        rt,
        atlas,
        anim,
        dpi_scale,
        533,
        tr_html,
        settings.render_html,
        pressed == Some(&SettingsHit::ToggleRenderHtml),
    );
    push_hit(&mut hits, tr_html, SettingsHit::ToggleRenderHtml);
    y += 56.0;

    /* ---- 分组：悬浮层 ---- */
    draw_group("悬浮层", &mut y);
    draw_row_label("预览", None, y, 56.0);
    let ov_btn = D2D_RECT_F {
        left: inner_r - 110.0,
        top: y + 11.0,
        right: inner_r,
        bottom: y + 45.0,
    };
    draw_neu_button(
        rt,
        factory,
        stroke,
        engine,
        atlas,
        anim,
        dpi_scale,
        &NeuButtonSpec {
            anim_key: 540,
            rect: ov_btn,
            shape: BtnShape::Wide,
            tone: BtnTone::Default,
            on: false,
            hovered: hovered == Some(&SettingsHit::OverlayToggle),
            pressed: pressed == Some(&SettingsHit::OverlayToggle),
            disabled: false,
            icon: None,
            label: Some("显示 / 隐藏"),
            kbd: None,
            font_size: 13.0,
        },
    );
    push_hit(&mut hits, ov_btn, SettingsHit::OverlayToggle);
    y += 56.0;

    draw_divider(y);
    // 背景不透明度旋钮 + 背景模糊开关
    engine.draw_ui_text(
        rt,
        "背景不透明度",
        D2D_RECT_F {
            left: inner_l,
            top: y + 44.0,
            right: inner_r - 190.0,
            bottom: y + 68.0,
        },
        14.5,
        DWRITE_FONT_WEIGHT_MEDIUM,
        COL_TEXT,
        false,
        DWRITE_TEXT_ALIGNMENT_LEADING,
        true,
        false,
    );
    let blur_r = D2D_RECT_F {
        left: inner_l,
        top: y + 82.0,
        right: inner_l + 58.0,
        bottom: y + 114.0,
    };
    draw_toggle(
        rt,
        atlas,
        anim,
        dpi_scale,
        541,
        blur_r,
        settings.overlay_blur,
        pressed == Some(&SettingsHit::ToggleOverlayBlur),
    );
    push_hit(&mut hits, blur_r, SettingsHit::ToggleOverlayBlur);
    engine.draw_ui_text(
        rt,
        "背景模糊",
        D2D_RECT_F {
            left: inner_l + 68.0,
            top: y + 82.0,
            right: inner_r - 180.0,
            bottom: y + 114.0,
        },
        12.5,
        DWRITE_FONT_WEIGHT_MEDIUM,
        COL_TEXT_2,
        false,
        DWRITE_TEXT_ALIGNMENT_LEADING,
        true,
        false,
    );
    let o_cx = inner_r - 82.0;
    let o_cy = y + 88.0;
    draw_knob(
        rt,
        engine,
        atlas,
        anim,
        dpi_scale,
        542,
        o_cx,
        o_cy,
        (settings.overlay_opacity * 100.0).round() as i32,
        0,
        100,
        5,
        2,
        "%",
        grabbing_knob == Some(2),
    );
    push_hit(
        &mut hits,
        D2D_RECT_F {
            left: o_cx - 82.0,
            top: o_cy - 82.0,
            right: o_cx + 82.0,
            bottom: o_cy + 82.0,
        },
        SettingsHit::KnobOpacity { cx: o_cx, cy: o_cy },
    );
    y += 176.0;

    draw_divider(y);
    draw_row_label("悬浮层字号", None, y, 64.0);
    let seg_of = D2D_RECT_F {
        left: inner_r - 220.0,
        top: y + 10.0,
        right: inner_r,
        bottom: y + 54.0,
    };
    let of_vals = [14.0f32, 16.0, 18.0, 20.0];
    let of_idx = of_vals
        .iter()
        .position(|&v| (v - settings.overlay_font_size).abs() < 1.0)
        .unwrap_or(1);
    draw_segmented(
        rt,
        engine,
        atlas,
        anim,
        dpi_scale,
        543,
        seg_of,
        &["14", "16", "18", "20"],
        of_idx,
        None,
    );
    let swof = (seg_of.right - seg_of.left - 10.0) / 4.0;
    for (i, v) in of_vals.into_iter().enumerate() {
        push_hit(
            &mut hits,
            D2D_RECT_F {
                left: seg_of.left + 5.0 + i as f32 * swof,
                top: seg_of.top + 5.0,
                right: seg_of.left + 5.0 + (i as f32 + 1.0) * swof,
                bottom: seg_of.bottom - 5.0,
            },
            SettingsHit::OverlayFont(v),
        );
    }
    y += 64.0;

    draw_divider(y);
    draw_row_label("显示方式", None, y, 64.0);
    let seg_ov = D2D_RECT_F {
        left: inner_r - 200.0,
        top: y + 10.0,
        right: inner_r,
        bottom: y + 54.0,
    };
    draw_segmented(
        rt,
        engine,
        atlas,
        anim,
        dpi_scale,
        544,
        seg_ov,
        &["步骤卡片", "全文"],
        if settings.overlay_view == PeekView::Card {
            0
        } else {
            1
        },
        None,
    );
    let sw2 = (seg_ov.right - seg_ov.left - 10.0) / 2.0;
    push_hit(
        &mut hits,
        D2D_RECT_F {
            left: seg_ov.left + 5.0,
            top: seg_ov.top + 5.0,
            right: seg_ov.left + 5.0 + sw2,
            bottom: seg_ov.bottom - 5.0,
        },
        SettingsHit::OverlayView(PeekView::Card),
    );
    push_hit(
        &mut hits,
        D2D_RECT_F {
            left: seg_ov.left + 5.0 + sw2,
            top: seg_ov.top + 5.0,
            right: seg_ov.right - 5.0,
            bottom: seg_ov.bottom - 5.0,
        },
        SettingsHit::OverlayView(PeekView::Scroll),
    );
    y += 64.0;

    draw_divider(y);
    draw_row_label("卡片拆分", None, y, 64.0);
    let seg_cs = D2D_RECT_F {
        left: inner_r - 200.0,
        top: y + 10.0,
        right: inner_r,
        bottom: y + 54.0,
    };
    draw_segmented(
        rt,
        engine,
        atlas,
        anim,
        dpi_scale,
        545,
        seg_cs,
        &["按步骤", "按章节"],
        if settings.overlay_card_split == CardSplit::Step {
            0
        } else {
            1
        },
        None,
    );
    push_hit(
        &mut hits,
        D2D_RECT_F {
            left: seg_cs.left + 5.0,
            top: seg_cs.top + 5.0,
            right: seg_cs.left + 5.0 + sw2,
            bottom: seg_cs.bottom - 5.0,
        },
        SettingsHit::CardSplit(CardSplit::Step),
    );
    push_hit(
        &mut hits,
        D2D_RECT_F {
            left: seg_cs.left + 5.0 + sw2,
            top: seg_cs.top + 5.0,
            right: seg_cs.right - 5.0,
            bottom: seg_cs.bottom - 5.0,
        },
        SettingsHit::CardSplit(CardSplit::Section),
    );
    y += 64.0;

    draw_divider(y);
    draw_row_label(
        "看完自动翻到下一步",
        Some("按住偷看超过 1 秒且未手动翻页，下次从下一步开始。"),
        y,
        64.0,
    );
    let tr_adv = D2D_RECT_F {
        left: inner_r - 58.0,
        top: y + 16.0,
        right: inner_r,
        bottom: y + 48.0,
    };
    draw_toggle(
        rt,
        atlas,
        anim,
        dpi_scale,
        546,
        tr_adv,
        settings.overlay_auto_advance,
        pressed == Some(&SettingsHit::ToggleAutoAdvance),
    );
    push_hit(&mut hits, tr_adv, SettingsHit::ToggleAutoAdvance);
    y += 64.0;

    /* ---- 分组：悬浮层热键 ---- */
    draw_group("悬浮层热键", &mut y);
    for (idx, action) in OVERLAY_ACTIONS.into_iter().enumerate() {
        draw_hotkey_row(
            action,
            action.label(),
            action.desc(),
            560 + idx as u32,
            &mut y,
            idx > 0,
            atlas,
            anim,
            &mut hits,
        );
    }
    draw_divider(y);
    let all_default = OVERLAY_ACTIONS
        .into_iter()
        .all(|a| *settings.hotkey_enabled.get(a) && settings.hotkeys.get(a) == a.default_binding());
    let reset_hk_r = D2D_RECT_F {
        left: inner_r - 156.0,
        top: y + 12.0,
        right: inner_r,
        bottom: y + 46.0,
    };
    draw_neu_button(
        rt,
        factory,
        stroke,
        engine,
        atlas,
        anim,
        dpi_scale,
        &NeuButtonSpec {
            anim_key: 575,
            rect: reset_hk_r,
            shape: BtnShape::Wide,
            tone: BtnTone::Default,
            on: false,
            hovered: hovered == Some(&SettingsHit::ResetOverlayHotkeys),
            pressed: pressed == Some(&SettingsHit::ResetOverlayHotkeys),
            disabled: all_default,
            icon: None,
            label: Some("恢复悬浮层默认热键"),
            kbd: None,
            font_size: 13.0,
        },
    );
    if !all_default {
        push_hit(&mut hits, reset_hk_r, SettingsHit::ResetOverlayHotkeys);
    }
    y += 58.0;

    /* ---- 分组：文件 ---- */
    draw_group("文件", &mut y);
    draw_row_label("文件变化时自动刷新", None, y, 56.0);
    let tr_rel = D2D_RECT_F {
        left: inner_r - 58.0,
        top: y + 12.0,
        right: inner_r,
        bottom: y + 44.0,
    };
    draw_toggle(
        rt,
        atlas,
        anim,
        dpi_scale,
        580,
        tr_rel,
        settings.auto_reload,
        pressed == Some(&SettingsHit::ToggleAutoReload),
    );
    push_hit(&mut hits, tr_rel, SettingsHit::ToggleAutoReload);
    y += 56.0;

    /* ---- 分组：数据 ---- */
    draw_group("数据", &mut y);
    let lamp_state = if paths.portable_failed {
        LampState::Warn
    } else if paths.portable {
        LampState::On
    } else {
        LampState::Off
    };
    draw_lamp(
        atlas,
        rt,
        dpi_scale,
        inner_l + 6.0,
        y + 20.0,
        lamp_state,
        1.0,
    );
    let mode_text = if paths.portable {
        "便携模式"
    } else {
        "安装模式"
    };
    engine.draw_ui_text(
        rt,
        mode_text,
        D2D_RECT_F {
            left: inner_l + 20.0,
            top: y + 8.0,
            right: inner_r - 130.0,
            bottom: y + 32.0,
        },
        14.5,
        DWRITE_FONT_WEIGHT_MEDIUM,
        COL_TEXT,
        false,
        DWRITE_TEXT_ALIGNMENT_LEADING,
        true,
        false,
    );
    let mut dy = y + 34.0;
    if paths.portable_failed {
        engine.draw_ui_text(
            rt,
            "软件目录不可写，数据已保存到用户目录。",
            D2D_RECT_F {
                left: inner_l,
                top: dy,
                right: inner_r - 130.0,
                bottom: dy + 20.0,
            },
            12.0,
            DWRITE_FONT_WEIGHT_MEDIUM,
            COL_WARN,
            false,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            true,
            false,
        );
        dy += 20.0;
    }
    let dir_str = paths.data_dir.to_string_lossy().into_owned();
    engine.draw_ui_text(
        rt,
        &dir_str,
        D2D_RECT_F {
            left: inner_l,
            top: dy,
            right: inner_r - 130.0,
            bottom: dy + 22.0,
        },
        11.5,
        DWRITE_FONT_WEIGHT_MEDIUM,
        COL_TEXT_2,
        true,
        DWRITE_TEXT_ALIGNMENT_LEADING,
        true,
        true,
    );
    let open_dir_r = D2D_RECT_F {
        left: inner_r - 108.0,
        top: y + 14.0,
        right: inner_r,
        bottom: y + 48.0,
    };
    draw_neu_button(
        rt,
        factory,
        stroke,
        engine,
        atlas,
        anim,
        dpi_scale,
        &NeuButtonSpec {
            anim_key: 585,
            rect: open_dir_r,
            shape: BtnShape::Wide,
            tone: BtnTone::Default,
            on: false,
            hovered: hovered == Some(&SettingsHit::OpenDataDir),
            pressed: pressed == Some(&SettingsHit::OpenDataDir),
            disabled: false,
            icon: None,
            label: Some("打开文件夹"),
            kbd: None,
            font_size: 13.0,
        },
    );
    push_hit(&mut hits, open_dir_r, SettingsHit::OpenDataDir);
    y = dy + 34.0;

    /* ---- 页脚 ---- */
    draw_divider(y);
    y += 14.0;
    let ver_str = format!("拟物阅读 v{} · 纯原生版 · MIT", env!("CARGO_PKG_VERSION"));
    engine.draw_ui_text(
        rt,
        &ver_str,
        D2D_RECT_F {
            left: inner_l,
            top: y,
            right: inner_l + 300.0,
            bottom: y + 24.0,
        },
        12.0,
        DWRITE_FONT_WEIGHT_MEDIUM,
        COL_TEXT_2,
        false,
        DWRITE_TEXT_ALIGNMENT_LEADING,
        true,
        true,
    );
    y += 34.0;

    unsafe {
        rt.PopAxisAlignedClip();
    }

    let content_height = (y - y0).max(vp_h);
    let _ = draw_flat_scrollbar(
        rt,
        D2D_RECT_F {
            left: card_rect.right - 14.0,
            top: vp_rect.top + 4.0,
            right: card_rect.right - 4.0,
            bottom: vp_rect.bottom - 4.0,
        },
        scroll_top,
        content_height,
        vp_h,
        false,
        None,
    );

    let _ = D2D1_COLOR_F::default();
    SettingsRenderOutput {
        card_rect,
        content_height,
        viewport_height: vp_h,
        hits,
    }
}
