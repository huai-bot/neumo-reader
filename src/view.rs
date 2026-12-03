//! Main-window presentation. All rectangles are logical pixels; document coordinates
//! are relative to `Geometry::reader.top` and `Geometry::content_x`.
use crate::anim::Animator;
use crate::icons::{draw_icon, Icon};
use crate::layout::{render_laid_out_doc, DocPalette, DocRenderExtras, LaidOutDoc, TextEngine};
use crate::markdown::ParsedDoc;
use crate::settings_ui::{render_settings_modal, SettingsHit};
use crate::state::{
    basename, dirname, path_key, AppPaths, DocKind, HotkeyAction, OpenDoc, Settings, SidebarTab,
    FONT_MAX, FONT_MIN,
};
use crate::theme::{
    draw_flat_scrollbar, draw_lamp, LampState, NeuShadow, ShadowAtlas, COL_ACCENT, COL_BG,
    COL_FLAT, COL_HAIRLINE, COL_TEXT, COL_TEXT_2, COL_WARN, R_BTN, R_CARD,
};
use crate::widgets::{
    draw_neu_button, draw_progress_bar, draw_segmented, draw_toasts, BtnShape, BtnTone,
    NeuButtonSpec,
};
use std::collections::HashMap;
use windows::core::Interface;
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Brush, ID2D1Factory, ID2D1RenderTarget, ID2D1StrokeStyle,
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_ELLIPSE, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING,
};
use windows_numerics::Vector2 as D2D_POINT_2F;

#[derive(Clone, Debug, PartialEq)]
pub enum Hit {
    Sidebar,
    Open,
    Edit,
    Save,
    Find,
    FontMinus,
    FontReset,
    FontPlus,
    Settings,
    Overlay,
    Minimize,
    Maximize,
    Close,
    Files,
    Outline,
    Doc(usize),
    CloseDoc(usize),
    Recent(usize),
    RemoveRecent(usize),
    ClearRecent,
    Heading(usize),
    Progress,
    FindPrev,
    FindNext,
    FindClose,
    AnnotationCopy,
    AnnotationLine,
    AnnotationHighlight,
    AnnotationNote,
    AnnotationDelete,
    SettingsItem(SettingsHit),
}

pub struct Scene<'a> {
    pub settings: &'a Settings,
    pub paths: &'a AppPaths,
    pub docs: &'a [OpenDoc],
    pub active: Option<usize>,
    pub recent: &'a [String],
    pub parsed: Option<&'a ParsedDoc>,
    pub laid: &'a LaidOutDoc,
    pub extras: Option<&'a DocRenderExtras<'a>>,
    pub main_scroll: f32,
    pub sidebar_scroll: f32,
    pub settings_scroll: f32,
    pub settings_open: bool,
    pub editing: bool,
    pub dirty: bool,
    pub find_open: bool,
    pub find_status: &'a str,
    pub toasts: &'a [(String, bool)],
    pub hotkey_errors: &'a HashMap<HotkeyAction, String>,
    pub recording: Option<(HotkeyAction, String)>,
    pub local_hk_err: Option<(HotkeyAction, String)>,
    pub hovered: Option<&'a Hit>,
    pub pressed: Option<&'a Hit>,
    pub grabbing_knob: Option<u8>,
    pub annotation_at: Option<(f32, f32)>,
    pub annotation_existing: bool,
    pub maximized: bool,
    pub overlay_visible: bool,
}

pub struct Geometry {
    pub reader: D2D_RECT_F,
    pub find_input: D2D_RECT_F,
    pub editor: D2D_RECT_F,
    pub content_x: f32,
    pub content_width: f32,
    pub progress: D2D_RECT_F,
    pub sidebar: D2D_RECT_F,
}

fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left,
        top,
        right: right.max(left),
        bottom: bottom.max(top),
    }
}

/// Keep navigation compact and let the reading pane consume the remaining width.
pub fn geometry(w: f32, h: f32, settings: &Settings, find_open: bool) -> Geometry {
    let edge = 22.0;
    let right = (w - edge).max(edge + 1.0);
    let bottom = (h - edge).max(79.0);
    let sidebar_width = if settings.sidebar_collapsed {
        0.0
    } else {
        (w * 0.235).clamp(192.0, 268.0)
    };
    let sidebar = rect(edge, 78.0, edge + sidebar_width, bottom);
    let left = (edge
        + if sidebar_width > 0.0 {
            sidebar_width + 20.0
        } else {
            0.0
        })
    .min(right - 1.0);
    let pad = if w <= 860.0 { 18.0 } else { 32.0 };
    let stage_w = right - left;
    let outer_width = settings
        .content_width
        .max_px()
        .unwrap_or(stage_w)
        .min(stage_w);
    let content_width = (outer_width - pad * 2.0).max(1.0);
    let content_x = left + (stage_w - content_width) * 0.5;
    let reader = rect(
        left,
        78.0 + if find_open { 50.0 } else { 0.0 },
        right,
        bottom - 48.0,
    );
    let bar_left = (right - 384.0).max(left);
    // The native input occupies only the text portion of the inset search field.
    let find_input = rect(
        bar_left + 37.0,
        85.0,
        (right - 188.0).max(bar_left + 38.0),
        113.0,
    );
    let editor = rect(
        content_x,
        reader.top + 18.0,
        content_x + content_width,
        reader.bottom - 12.0,
    );
    let progress_w = if w <= 860.0 { 96.0 } else { 148.0 };
    let progress = rect(
        (right - progress_w - 62.0).max(left),
        bottom - 26.0,
        right - 62.0,
        bottom - 12.0,
    );
    Geometry {
        reader,
        find_input,
        editor,
        content_x,
        content_width,
        progress,
        sidebar,
    }
}

pub struct Output {
    pub hits: Vec<(D2D_RECT_F, Hit)>,
    pub sidebar_max: f32,
    pub settings_max: f32,
}

struct Painter<'r, 's, 'a> {
    rt: &'r ID2D1RenderTarget,
    factory: &'r ID2D1Factory,
    stroke: Option<&'r ID2D1StrokeStyle>,
    engine: &'r TextEngine,
    atlas: &'r mut ShadowAtlas,
    anim: &'r mut Animator,
    dpi: f32,
    scene: &'s Scene<'a>,
    hits: Vec<(D2D_RECT_F, Hit)>,
}

impl Painter<'_, '_, '_> {
    fn text(
        &self,
        text: &str,
        r: D2D_RECT_F,
        size: f32,
        strong: bool,
        color: D2D1_COLOR_F,
        center: bool,
        mono: bool,
    ) {
        self.engine.draw_ui_text(
            self.rt,
            text,
            r,
            size,
            if strong {
                DWRITE_FONT_WEIGHT_SEMI_BOLD
            } else {
                DWRITE_FONT_WEIGHT_MEDIUM
            },
            color,
            mono,
            if center {
                DWRITE_TEXT_ALIGNMENT_CENTER
            } else {
                DWRITE_TEXT_ALIGNMENT_LEADING
            },
            true,
            mono,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn button(
        &mut self,
        r: D2D_RECT_F,
        hit: Hit,
        key: u32,
        icon: Option<(Icon, f32)>,
        label: Option<&str>,
        shape: BtnShape,
        on: bool,
        disabled: bool,
        danger: bool,
        kbd: Option<&str>,
    ) {
        draw_neu_button(
            self.rt,
            self.factory,
            self.stroke,
            self.engine,
            self.atlas,
            self.anim,
            self.dpi,
            &NeuButtonSpec {
                anim_key: key,
                rect: r,
                shape,
                tone: if danger {
                    BtnTone::Danger
                } else {
                    BtnTone::Default
                },
                on,
                hovered: self.scene.hovered == Some(&hit),
                pressed: self.scene.pressed == Some(&hit),
                disabled,
                icon,
                label,
                kbd,
                font_size: 13.0,
            },
        );
        if !disabled {
            self.hits.push((r, hit));
        }
    }

    fn icon(&self, icon: Icon, cx: f32, cy: f32, size: f32, color: D2D1_COLOR_F) {
        unsafe {
            if let Ok(b) = self.rt.CreateSolidColorBrush(&color, None) {
                if let Ok(b) = b.cast::<ID2D1Brush>() {
                    draw_icon(self.rt, self.factory, self.stroke, icon, cx, cy, size, &b);
                }
            }
        }
    }

    fn divider(&self, x: f32, y: f32, right: f32) {
        unsafe {
            if let Ok(b) = self.rt.CreateSolidColorBrush(&COL_HAIRLINE, None) {
                self.rt.DrawLine(
                    D2D_POINT_2F { X: x, Y: y },
                    D2D_POINT_2F { X: right, Y: y },
                    &b,
                    1.0,
                    None,
                );
            }
        }
    }

    fn small_dot(&self, x: f32, y: f32, color: D2D1_COLOR_F) {
        unsafe {
            if let Ok(b) = self.rt.CreateSolidColorBrush(&color, None) {
                self.rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { X: x, Y: y },
                        radiusX: 3.0,
                        radiusY: 3.0,
                    },
                    &b,
                );
            }
        }
    }

    fn chrome(&mut self, w: f32) {
        let compact = w <= 860.0;
        let doc = self.scene.active.and_then(|i| self.scene.docs.get(i));
        let slot = |x: f32, width: f32| rect(x, 19.0, x + width, 55.0);
        self.button(
            slot(22.0, 36.0),
            Hit::Sidebar,
            1,
            Some((Icon::Sidebar, 20.0)),
            None,
            BtnShape::Quiet,
            !self.scene.settings.sidebar_collapsed,
            false,
            false,
            None,
        );
        self.button(
            slot(68.0, 36.0),
            Hit::Open,
            2,
            Some((Icon::Open, 20.0)),
            None,
            BtnShape::Square,
            false,
            false,
            false,
            None,
        );

        // Window controls use their own quiet group; they shouldn't compete with reading actions.
        let win_left = w - 22.0 - 112.0;
        for (i, hit, icon) in [
            (0, Hit::Minimize, Icon::WinMin),
            (
                1,
                Hit::Maximize,
                if self.scene.maximized {
                    Icon::WinRestore
                } else {
                    Icon::WinMax
                },
            ),
            (2, Hit::Close, Icon::Close),
        ] {
            self.button(
                slot(win_left + i as f32 * 40.0, 32.0),
                hit,
                20 + i,
                Some((icon, 17.0)),
                None,
                BtnShape::Quiet,
                false,
                false,
                i == 2,
                None,
            );
        }
        let settings_x = win_left - 20.0 - 36.0;
        self.button(
            slot(settings_x, 36.0),
            Hit::Settings,
            8,
            Some((Icon::Settings, 20.0)),
            None,
            BtnShape::Quiet,
            self.scene.settings_open,
            false,
            false,
            None,
        );

        let font_left = settings_x - 12.0 - 108.0;
        self.atlas.draw_rounded(
            self.rt,
            self.dpi,
            slot(font_left, 108.0),
            R_BTN,
            NeuShadow::InsetSm,
            1.0,
        );
        self.button(
            rect(font_left + 3.0, 22.0, font_left + 36.0, 52.0),
            Hit::FontMinus,
            5,
            Some((Icon::Minus, 17.0)),
            None,
            BtnShape::Quiet,
            false,
            self.scene.settings.font_size <= FONT_MIN,
            false,
            None,
        );
        let reset = rect(font_left + 36.0, 22.0, font_left + 72.0, 52.0);
        self.text(
            &format!("{:.0}", self.scene.settings.font_size),
            reset,
            14.0,
            true,
            if self.scene.hovered == Some(&Hit::FontReset)
                || self.scene.pressed == Some(&Hit::FontReset)
            {
                COL_ACCENT
            } else {
                COL_TEXT
            },
            true,
            true,
        );
        self.hits.push((reset, Hit::FontReset));
        self.button(
            rect(font_left + 72.0, 22.0, font_left + 105.0, 52.0),
            Hit::FontPlus,
            7,
            Some((Icon::Plus, 17.0)),
            None,
            BtnShape::Quiet,
            false,
            self.scene.settings.font_size >= FONT_MAX,
            false,
            None,
        );

        let find_x = font_left - 16.0 - 36.0;
        let edit_x = find_x - 44.0;
        self.button(
            slot(edit_x, 36.0),
            Hit::Edit,
            3,
            Some((Icon::Edit, 20.0)),
            None,
            BtnShape::Quiet,
            self.scene.editing,
            doc.is_none(),
            false,
            None,
        );
        let (find_hit, find_icon) = if self.scene.editing {
            (Hit::Save, Icon::Save)
        } else {
            (Hit::Find, Icon::Search)
        };
        self.button(
            slot(find_x, 36.0),
            find_hit,
            4,
            Some((find_icon, 20.0)),
            None,
            BtnShape::Quiet,
            !self.scene.editing && self.scene.find_open,
            doc.is_none() || (self.scene.editing && !self.scene.dirty),
            false,
            None,
        );

        let title_left = 124.0;
        let title_right = edit_x - 20.0;
        let label_right = title_right - if self.scene.dirty { 14.0 } else { 0.0 };
        let title = doc.map(|d| d.name.as_str()).unwrap_or("拟物阅读");
        let title = elide_filename(self.engine, title, label_right - title_left, 15.0, true);
        let title_y = if compact || doc.is_none() {
            (18.0, 56.0)
        } else {
            (16.0, 39.0)
        };
        self.text(
            &title,
            rect(title_left, title_y.0, label_right, title_y.1),
            15.0,
            true,
            COL_TEXT,
            false,
            false,
        );
        if !compact {
            if let Some(doc) = doc {
                self.text(
                    &elide_start(
                        self.engine,
                        &dirname(&doc.path),
                        title_right - title_left,
                        12.0,
                    ),
                    rect(title_left, 39.0, title_right, 59.0),
                    12.0,
                    false,
                    COL_TEXT_2,
                    false,
                    false,
                );
            }
        }
        if self.scene.dirty && doc.is_some() {
            let tw =
                self.engine
                    .measure_single_line(&title, 15.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, false);
            self.small_dot(
                (title_left + tw + 10.0).min(title_right - 5.0),
                (title_y.0 + title_y.1) * 0.5,
                COL_ACCENT,
            );
        }
    }

    fn clipped_hit(&mut self, r: D2D_RECT_F, clip: D2D_RECT_F, hit: Hit) {
        let clipped = rect(
            r.left.max(clip.left),
            r.top.max(clip.top),
            r.right.min(clip.right),
            r.bottom.min(clip.bottom),
        );
        if r.bottom > clip.top
            && r.top < clip.bottom
            && clipped.right > clipped.left
            && clipped.bottom > clipped.top
        {
            self.hits.push((clipped, hit));
        }
    }

    fn sidebar(&mut self, g: &Geometry) -> f32 {
        if self.scene.settings.sidebar_collapsed {
            return 0.0;
        }
        let card = g.sidebar;
        self.atlas
            .draw_rounded(self.rt, self.dpi, card, R_CARD, NeuShadow::Raised, 1.0);
        let tabs = rect(
            card.left + 18.0,
            card.top + 18.0,
            card.right - 18.0,
            card.top + 62.0,
        );
        let selected = usize::from(self.scene.settings.sidebar_tab == SidebarTab::Outline);
        let hovered = match self.scene.hovered {
            Some(Hit::Files) => Some(0),
            Some(Hit::Outline) => Some(1),
            _ => None,
        };
        draw_segmented(
            self.rt,
            self.engine,
            self.atlas,
            self.anim,
            self.dpi,
            90,
            tabs,
            &["文件", "大纲"],
            selected,
            hovered,
        );
        let half = (tabs.right - tabs.left - 10.0) * 0.5;
        self.hits.push((
            rect(
                tabs.left + 5.0,
                tabs.top + 5.0,
                tabs.left + 5.0 + half,
                tabs.bottom - 5.0,
            ),
            Hit::Files,
        ));
        self.hits.push((
            rect(
                tabs.left + 5.0 + half,
                tabs.top + 5.0,
                tabs.right - 5.0,
                tabs.bottom - 5.0,
            ),
            Hit::Outline,
        ));
        let files = self.scene.settings.sidebar_tab == SidebarTab::Files;
        if files {
            self.button(
                rect(
                    card.left + 18.0,
                    card.top + 78.0,
                    card.right - 18.0,
                    card.top + 116.0,
                ),
                Hit::Open,
                91,
                Some((Icon::Open, 19.0)),
                Some("打开文件"),
                BtnShape::Wide,
                false,
                false,
                false,
                Some("Ctrl+O"),
            );
        }
        let vp = rect(
            card.left + 8.0,
            card.top + if files { 128.0 } else { 78.0 },
            card.right - 8.0,
            card.bottom - 12.0,
        );
        let inner_l = card.left + 18.0;
        let inner_r = card.right - 18.0;
        let mut y = vp.top + 2.0 - self.scene.sidebar_scroll;
        let start = y;
        unsafe {
            self.rt
                .PushAxisAlignedClip(&vp, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
        if files {
            self.text(
                "已打开",
                rect(inner_l + 6.0, y, inner_r - 40.0, y + 24.0),
                12.0,
                true,
                COL_TEXT_2,
                false,
                false,
            );
            self.text(
                &self.scene.docs.len().to_string(),
                rect(inner_r - 35.0, y, inner_r - 4.0, y + 24.0),
                12.0,
                true,
                COL_ACCENT,
                true,
                true,
            );
            y += 30.0;
            if self.scene.docs.is_empty() {
                self.text(
                    "暂无打开的文件",
                    rect(inner_l + 6.0, y, inner_r, y + 34.0),
                    12.5,
                    false,
                    COL_TEXT_2,
                    false,
                    false,
                );
                y += 40.0;
            }
            for (i, doc) in self.scene.docs.iter().enumerate() {
                let r = rect(inner_l, y, inner_r, y + 55.0);
                let hit = Hit::Doc(i);
                let close = Hit::CloseDoc(i);
                let active = self.scene.active == Some(i);
                let hover = self.scene.hovered == Some(&hit) || self.scene.hovered == Some(&close);
                if r.bottom > vp.top && r.top < vp.bottom {
                    if active || hover || self.scene.pressed == Some(&hit) {
                        self.atlas.draw_rounded(
                            self.rt,
                            self.dpi,
                            r,
                            R_BTN,
                            if active || self.scene.pressed == Some(&hit) {
                                NeuShadow::Inset
                            } else {
                                NeuShadow::RaisedSm
                            },
                            1.0,
                        );
                    }
                    draw_lamp(
                        self.atlas,
                        self.rt,
                        self.dpi,
                        r.left + 16.0,
                        y + 27.5,
                        if doc.missing {
                            LampState::Warn
                        } else if active {
                            LampState::On
                        } else {
                            LampState::Off
                        },
                        1.0,
                    );
                    self.text(
                        &elide_filename(
                            self.engine,
                            &doc.name,
                            r.right - r.left - 60.0,
                            13.5,
                            false,
                        ),
                        rect(r.left + 30.0, y + 6.0, r.right - 30.0, y + 29.0),
                        13.5,
                        false,
                        COL_TEXT,
                        false,
                        false,
                    );
                    self.text(
                        &elide_start(
                            self.engine,
                            &dirname(&doc.path),
                            (r.right - r.left - 67.0).max(1.0),
                            11.5,
                        ),
                        rect(r.left + 30.0, y + 29.0, r.right - 35.0, y + 49.0),
                        11.5,
                        false,
                        COL_TEXT_2,
                        false,
                        false,
                    );
                    if active && self.scene.dirty {
                        self.small_dot(r.right - 39.0, y + 18.0, COL_ACCENT);
                    }
                    self.clipped_hit(r, vp, hit);
                    if hover || self.scene.pressed == Some(&close) {
                        let cr = rect(r.right - 32.0, y + 14.5, r.right - 6.0, y + 40.5);
                        self.button(
                            cr,
                            close.clone(),
                            1000 + i as u32,
                            Some((Icon::Close, 14.0)),
                            None,
                            BtnShape::Round,
                            false,
                            false,
                            true,
                            None,
                        );
                        self.hits.pop();
                        self.clipped_hit(cr, vp, close);
                    }
                }
                y += 61.0;
            }
            let recents: Vec<_> = self
                .scene
                .recent
                .iter()
                .enumerate()
                .filter(|(_, p)| !self.scene.docs.iter().any(|d| d.key == path_key(p)))
                .collect();
            if !recents.is_empty() {
                y += 18.0;
                self.text(
                    "最近",
                    rect(inner_l + 6.0, y, inner_r - 52.0, y + 24.0),
                    12.0,
                    true,
                    COL_TEXT_2,
                    false,
                    false,
                );
                let clear = rect(inner_r - 46.0, y, inner_r, y + 24.0);
                self.text(
                    "清空",
                    clear,
                    11.5,
                    false,
                    if self.scene.hovered == Some(&Hit::ClearRecent) {
                        COL_WARN
                    } else {
                        COL_TEXT_2
                    },
                    true,
                    false,
                );
                self.clipped_hit(clear, vp, Hit::ClearRecent);
                y += 30.0;
                for (i, path) in recents {
                    let r = rect(inner_l, y, inner_r, y + 55.0);
                    let hit = Hit::Recent(i);
                    let remove = Hit::RemoveRecent(i);
                    let hover =
                        self.scene.hovered == Some(&hit) || self.scene.hovered == Some(&remove);
                    if r.bottom > vp.top && r.top < vp.bottom {
                        if hover {
                            self.atlas.draw_rounded(
                                self.rt,
                                self.dpi,
                                r,
                                R_BTN,
                                NeuShadow::RaisedSm,
                                1.0,
                            );
                        }
                        self.text(
                            &elide_filename(
                                self.engine,
                                &basename(path),
                                r.right - r.left - 46.0,
                                13.5,
                                false,
                            ),
                            rect(r.left + 12.0, y + 6.0, r.right - 34.0, y + 29.0),
                            13.5,
                            false,
                            COL_TEXT,
                            false,
                            false,
                        );
                        self.text(
                            &elide_start(
                                self.engine,
                                &dirname(path),
                                (r.right - r.left - 47.0).max(1.0),
                                11.5,
                            ),
                            rect(r.left + 12.0, y + 29.0, r.right - 34.0, y + 49.0),
                            11.5,
                            false,
                            COL_TEXT_2,
                            false,
                            false,
                        );
                        self.clipped_hit(r, vp, hit);
                        if hover {
                            let cr = rect(r.right - 32.0, y + 14.5, r.right - 6.0, y + 40.5);
                            self.button(
                                cr,
                                remove.clone(),
                                2000 + i as u32,
                                Some((Icon::Close, 14.0)),
                                None,
                                BtnShape::Round,
                                false,
                                false,
                                true,
                                None,
                            );
                            self.hits.pop();
                            self.clipped_hit(cr, vp, remove);
                        }
                    }
                    y += 61.0;
                }
            }
        } else {
            let doc = self.scene.active.and_then(|i| self.scene.docs.get(i));
            let outline = self
                .scene
                .parsed
                .map(|p| p.outline.as_slice())
                .unwrap_or(&[]);
            if self.scene.editing || outline.is_empty() {
                let text = if self.scene.editing {
                    "返回阅读后可跳转大纲"
                } else if doc.is_none() {
                    "打开文件后显示大纲"
                } else if doc.is_some_and(|d| d.kind == DocKind::Text) {
                    "纯文本文件没有大纲"
                } else {
                    "此文档没有标题"
                };
                self.text(
                    text,
                    rect(inner_l + 6.0, y, inner_r, y + 42.0),
                    12.5,
                    false,
                    COL_TEXT_2,
                    false,
                    false,
                );
                y += 48.0;
            } else {
                let base = outline.iter().map(|h| h.level).min().unwrap_or(1);
                let active_id = self
                    .scene
                    .laid
                    .headings
                    .iter()
                    .rev()
                    .find(|h| h.y <= self.scene.main_scroll + 96.0)
                    .map(|h| h.id.as_str());
                for (i, item) in outline.iter().enumerate() {
                    let indent = item.level.saturating_sub(base) as f32 * 14.0;
                    let r = rect(inner_l, y, inner_r, y + 38.0);
                    let hit = Hit::Heading(i);
                    let active = active_id == Some(item.id.as_str());
                    if r.bottom > vp.top && r.top < vp.bottom {
                        if active
                            || self.scene.pressed == Some(&hit)
                            || self.scene.hovered == Some(&hit)
                        {
                            self.atlas.draw_rounded(
                                self.rt,
                                self.dpi,
                                r,
                                R_BTN,
                                if active || self.scene.pressed == Some(&hit) {
                                    NeuShadow::InsetSm
                                } else {
                                    NeuShadow::RaisedSm
                                },
                                1.0,
                            );
                        }
                        let color = if active {
                            COL_ACCENT
                        } else if item.level == base {
                            COL_TEXT
                        } else {
                            COL_TEXT_2
                        };
                        self.small_dot(r.left + 14.0 + indent, y + 19.0, color);
                        self.text(
                            if item.text.is_empty() {
                                "（无标题）"
                            } else {
                                &item.text
                            },
                            rect(r.left + 26.0 + indent, y, r.right - 10.0, y + 38.0),
                            13.0,
                            item.level == base,
                            color,
                            false,
                            false,
                        );
                        self.clipped_hit(r, vp, hit);
                    }
                    y += 40.0;
                }
            }
        }
        unsafe {
            self.rt.PopAxisAlignedClip();
        }
        let height = y - start + 8.0;
        let viewport_h = vp.bottom - vp.top;
        draw_flat_scrollbar(
            self.rt,
            rect(card.right - 10.0, vp.top, card.right, vp.bottom),
            self.scene.sidebar_scroll,
            height,
            viewport_h,
            false,
            None,
        );
        (height - viewport_h).max(0.0)
    }

    fn find(&mut self, g: &Geometry) {
        let right = g.reader.right;
        let left = (right - 384.0).max(g.reader.left);
        let field = rect(left + 4.0, 81.0, right - 108.0, 117.0);
        self.atlas
            .draw_rounded(self.rt, self.dpi, field, R_BTN, NeuShadow::InsetSm, 1.0);
        self.icon(Icon::Search, left + 22.0, 99.0, 16.0, COL_TEXT_2);
        self.text(
            self.scene.find_status,
            rect(g.find_input.right + 4.0, 83.0, field.right - 10.0, 115.0),
            11.5,
            false,
            COL_TEXT_2,
            true,
            true,
        );
        for (i, hit, icon) in [
            (0, Hit::FindPrev, Icon::ChevronUp),
            (1, Hit::FindNext, Icon::ChevronDown),
            (2, Hit::FindClose, Icon::Close),
        ] {
            let x = right - 104.0 + i as f32 * 36.0;
            let disabled =
                i < 2 && (self.scene.find_status.is_empty() || self.scene.find_status == "无匹配");
            self.button(
                rect(x, 83.0, x + 32.0, 115.0),
                hit,
                60 + i,
                Some((icon, 16.0)),
                None,
                BtnShape::Square,
                false,
                disabled,
                false,
                None,
            );
        }
    }

    fn reader(&mut self, g: &Geometry) {
        unsafe {
            self.rt
                .PushAxisAlignedClip(&g.reader, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
        render_laid_out_doc(
            self.scene.laid,
            self.engine,
            self.rt,
            self.factory,
            self.stroke,
            self.atlas,
            self.dpi,
            g.content_x,
            g.reader.top,
            self.scene.main_scroll,
            g.reader.bottom - g.reader.top,
            DocPalette::main_reader(),
            self.scene.extras,
        );
        unsafe {
            self.rt.PopAxisAlignedClip();
        }
        draw_flat_scrollbar(
            self.rt,
            rect(
                g.reader.right - 10.0,
                g.reader.top,
                g.reader.right,
                g.reader.bottom,
            ),
            self.scene.main_scroll,
            self.scene.laid.total_height,
            g.reader.bottom - g.reader.top,
            false,
            None,
        );
    }

    fn status(&mut self, g: &Geometry, w: f32, doc: &OpenDoc) {
        let top = g.reader.bottom;
        let bottom = g.sidebar.bottom;
        self.divider(g.reader.left, top, g.reader.right);
        let center = top + 28.0;
        let max_scroll = (self.scene.laid.total_height - (g.reader.bottom - g.reader.top)).max(0.0);
        let ratio = if max_scroll <= 0.5 {
            1.0
        } else {
            (self.scene.main_scroll / max_scroll).clamp(0.0, 1.0)
        };
        let count = self.scene.parsed.map(|p| p.char_count_no_ws).unwrap_or(0);
        let x = g.reader.left + 10.0;
        draw_lamp(
            self.atlas,
            self.rt,
            self.dpi,
            x + 4.5,
            center,
            if doc.missing {
                LampState::Warn
            } else if self.scene.settings.auto_reload {
                LampState::On
            } else {
                LampState::Off
            },
            1.0,
        );
        let state = if doc.missing {
            "文件已移除"
        } else if self.scene.editing {
            if self.scene.dirty {
                "未保存"
            } else {
                "编辑中"
            }
        } else if self.scene.settings.auto_reload {
            "同步中"
        } else {
            "手动刷新"
        };
        let available = g.progress.left - x - 28.0;
        self.text(
            state,
            rect(
                x + 17.0,
                top + 10.0,
                (x + 90.0).min(g.progress.left - 10.0),
                bottom,
            ),
            12.0,
            false,
            if doc.missing { COL_WARN } else { COL_TEXT_2 },
            false,
            false,
        );
        if available > 300.0 {
            self.text(
                &format!("{} 字", count),
                rect(x + 99.0, top + 10.0, x + 190.0, bottom),
                12.0,
                false,
                COL_TEXT_2,
                false,
                true,
            );
        }
        if available >= 340.0 && w > 860.0 {
            self.text(
                &doc.encoding,
                rect(x + 195.0, top + 10.0, x + 265.0, bottom),
                11.5,
                false,
                COL_TEXT_2,
                false,
                true,
            );
        }
        // The additional preview action stays in the status area, leaving the old titlebar intact.
        if available > 165.0 {
            let overlay_right = g.progress.left - 16.0;
            let overlay = rect(
                overlay_right - 66.0,
                top + 12.0,
                overlay_right,
                bottom - 5.0,
            );
            self.text(
                "悬浮层",
                overlay,
                11.5,
                false,
                if self.scene.overlay_visible || self.scene.hovered == Some(&Hit::Overlay) {
                    COL_ACCENT
                } else {
                    COL_TEXT_2
                },
                true,
                false,
            );
            self.hits.push((overlay, Hit::Overlay));
        }
        if !self.scene.editing {
            draw_progress_bar(self.rt, self.atlas, self.dpi, g.progress, ratio);
            self.hits.push((
                rect(
                    g.progress.left,
                    g.progress.top - 8.0,
                    g.progress.right,
                    g.progress.bottom + 8.0,
                ),
                Hit::Progress,
            ));
            self.text(
                &format!("{:.0}%", ratio * 100.0),
                rect(g.progress.right + 10.0, top + 10.0, g.reader.right, bottom),
                13.0,
                true,
                COL_ACCENT,
                true,
                true,
            );
        }
    }

    fn empty(&mut self, g: &Geometry) {
        let stage = rect(g.reader.left, 78.0, g.reader.right, g.sidebar.bottom);
        let width = (stage.right - stage.left).mul_add(0.92, 0.0).min(540.0);
        let recent_count = self.scene.recent.len().min(5);
        let height: f32 = if recent_count == 0 { 250.0 } else { 350.0 };
        let height = height.min(stage.bottom - stage.top - 30.0).max(180.0);
        let cx = (stage.left + stage.right) * 0.5;
        let cy = (stage.top + stage.bottom) * 0.5;
        let card = rect(
            cx - width * 0.5,
            cy - height * 0.5,
            cx + width * 0.5,
            cy + height * 0.5,
        );
        self.atlas
            .draw_rounded(self.rt, self.dpi, card, R_CARD, NeuShadow::Raised, 1.0);
        let open_top = card.top + 38.0;
        self.button(
            rect(cx - 46.0, open_top, cx + 46.0, open_top + 92.0),
            Hit::Open,
            80,
            Some((Icon::Open, 30.0)),
            None,
            BtnShape::Round,
            false,
            false,
            false,
            None,
        );
        self.text(
            "打开或拖入文件",
            rect(
                card.left + 15.0,
                open_top + 116.0,
                card.right - 15.0,
                open_top + 151.0,
            ),
            21.0,
            true,
            COL_TEXT,
            true,
            false,
        );
        if recent_count > 0 {
            let mut row_width = 0.0;
            let max = (width - 60.0).max(100.0);
            let mut rows: Vec<Vec<(usize, String, f32)>> = vec![Vec::new()];
            for (i, path) in self.scene.recent.iter().take(5).enumerate() {
                let name = elide_end(
                    self.engine,
                    &basename(path),
                    202.0_f32.min(max - 28.0),
                    13.0,
                );
                let chip_w = (self.engine.measure_single_line(
                    &name,
                    13.0,
                    DWRITE_FONT_WEIGHT_MEDIUM,
                    false,
                ) + 28.0)
                    .min(max);
                if row_width + chip_w + if row_width > 0.0 { 10.0 } else { 0.0 } > max
                    && !rows.last().unwrap().is_empty()
                {
                    rows.push(Vec::new());
                    row_width = 0.0;
                }
                row_width += chip_w + if row_width > 0.0 { 10.0 } else { 0.0 };
                rows.last_mut().unwrap().push((i, name, chip_w));
            }
            let mut y = open_top + 169.0;
            for row in rows {
                if y + 36.0 > card.bottom - 15.0 {
                    break;
                }
                let rw = row.iter().map(|(_, _, w)| *w).sum::<f32>()
                    + row.len().saturating_sub(1) as f32 * 10.0;
                let mut x = cx - rw * 0.5;
                for (i, name, width) in row {
                    let r = rect(x, y, x + width, y + 36.0);
                    let hit = Hit::Recent(i);
                    self.atlas.draw_rounded(
                        self.rt,
                        self.dpi,
                        r,
                        R_BTN,
                        if self.scene.pressed == Some(&hit) {
                            NeuShadow::InsetSm
                        } else if self.scene.hovered == Some(&hit) {
                            NeuShadow::Raised
                        } else {
                            NeuShadow::RaisedSm
                        },
                        1.0,
                    );
                    self.text(
                        &name,
                        rect(x + 10.0, y, x + width - 10.0, y + 36.0),
                        13.0,
                        false,
                        if self.scene.pressed == Some(&hit) {
                            COL_ACCENT
                        } else {
                            COL_TEXT
                        },
                        true,
                        false,
                    );
                    self.hits.push((r, hit));
                    x += width + 10.0;
                }
                y += 46.0;
            }
        }
    }

    fn annotation(&mut self, g: &Geometry) {
        let Some((x, y)) = self.scene.annotation_at else {
            return;
        };
        let count = if self.scene.annotation_existing { 5 } else { 4 };
        let width = 10.0 + count as f32 * 35.0;
        let left = (x - width * 0.5).clamp(
            g.reader.left + 4.0,
            (g.reader.right - width - 6.0).max(g.reader.left + 4.0),
        );
        let top = if y - 55.0 >= g.reader.top + 4.0 {
            y - 55.0
        } else {
            y + 16.0
        };
        let top = top.min(g.reader.bottom - 43.0).max(g.reader.top + 4.0);
        let toolbar = rect(left, top, left + width, top + 41.0);
        self.atlas
            .draw_rounded(self.rt, self.dpi, toolbar, R_BTN, NeuShadow::RaisedSm, 1.0);
        let existing = self
            .scene
            .extras
            .and_then(|e| e.marks.iter().find(|(_, s)| s.as_slice() == e.selection));
        for (i, hit, icon) in [
            (0, Hit::AnnotationCopy, Icon::Copy),
            (1, Hit::AnnotationLine, Icon::Underline),
            (2, Hit::AnnotationHighlight, Icon::Highlight),
            (3, Hit::AnnotationNote, Icon::Note),
            (4, Hit::AnnotationDelete, Icon::Trash),
        ] {
            if i >= count {
                break;
            }
            let r = rect(
                left + 5.0 + i as f32 * 35.0,
                top + 5.0,
                left + 37.0 + i as f32 * 35.0,
                top + 36.0,
            );
            let on = existing.is_some_and(|(m, _)| match i {
                1 => m.line,
                2 => m.highlight,
                3 => !m.note.is_empty(),
                _ => false,
            });
            let hover = self.scene.hovered == Some(&hit);
            let pressed = self.scene.pressed == Some(&hit);
            if on || pressed {
                self.atlas
                    .draw_rounded(self.rt, self.dpi, r, 10.0, NeuShadow::InsetSm, 1.0);
            } else if hover {
                unsafe {
                    if let Ok(b) = self.rt.CreateSolidColorBrush(&COL_FLAT, None) {
                        self.rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: r,
                                radiusX: 10.0,
                                radiusY: 10.0,
                            },
                            &b,
                        );
                    }
                }
            }
            self.icon(
                icon,
                (r.left + r.right) * 0.5,
                (r.top + r.bottom) * 0.5,
                18.0,
                if i == 4 && hover {
                    COL_WARN
                } else if on || hover || pressed {
                    COL_ACCENT
                } else {
                    COL_TEXT_2
                },
            );
            self.hits.push((r, hit));
        }
    }
}

/// Prefer the stem prefix plus the extension; avoid showing a sliced final glyph.
fn elide_filename(engine: &TextEngine, name: &str, width: f32, size: f32, strong: bool) -> String {
    let weight = if strong {
        DWRITE_FONT_WEIGHT_SEMI_BOLD
    } else {
        DWRITE_FONT_WEIGHT_MEDIUM
    };
    let fits = |text: &str| engine.measure_single_line(text, size, weight, false) <= width;
    if fits(name) {
        return name.to_owned();
    }
    let chars: Vec<_> = name.chars().collect();
    let extension = name
        .rsplit_once('.')
        .filter(|(stem, ext)| !stem.is_empty() && (1..=8).contains(&ext.chars().count()));
    let suffix = extension.map_or_else(|| "…".to_owned(), |(_, ext)| format!("….{ext}"));
    let suffix = if fits(&suffix) {
        suffix
    } else {
        "…".to_owned()
    };
    let end = extension.map_or(chars.len(), |(stem, _)| stem.chars().count());
    let mut low = 0;
    let mut high = end;
    while low < high {
        let mid = (low + high + 1) / 2;
        if fits(&format!(
            "{}{suffix}",
            chars[..mid].iter().collect::<String>()
        )) {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    format!("{}{suffix}", chars[..low].iter().collect::<String>())
}

fn elide_end(engine: &TextEngine, text: &str, width: f32, size: f32) -> String {
    if engine.measure_single_line(text, size, DWRITE_FONT_WEIGHT_MEDIUM, false) <= width {
        return text.to_owned();
    }
    let mut chars: Vec<_> = text.chars().collect();
    while !chars.is_empty() {
        chars.pop();
        let result = format!("{}…", chars.iter().collect::<String>());
        if engine.measure_single_line(&result, size, DWRITE_FONT_WEIGHT_MEDIUM, false) <= width {
            return result;
        }
    }
    "…".to_owned()
}

fn elide_start(engine: &TextEngine, text: &str, width: f32, size: f32) -> String {
    if engine.measure_single_line(text, size, DWRITE_FONT_WEIGHT_MEDIUM, false) <= width {
        return text.to_owned();
    }
    let chars: Vec<_> = text.chars().collect();
    for skip in 1..chars.len() {
        let result = format!("…{}", chars[skip..].iter().collect::<String>());
        if engine.measure_single_line(&result, size, DWRITE_FONT_WEIGHT_MEDIUM, false) <= width {
            return result;
        }
    }
    "…".to_owned()
}

fn modal_hits(
    w: f32,
    h: f32,
    card: D2D_RECT_F,
    settings_hits: Vec<(D2D_RECT_F, SettingsHit)>,
) -> Vec<(D2D_RECT_F, Hit)> {
    let mut hits = Vec::new();
    for r in [
        rect(0.0, 0.0, w, card.top),
        rect(0.0, card.bottom, w, h),
        rect(0.0, card.top, card.left, card.bottom),
        rect(card.right, card.top, w, card.bottom),
    ] {
        if r.right > r.left && r.bottom > r.top {
            hits.push((r, Hit::SettingsItem(SettingsHit::Backdrop)));
        }
    }
    let viewport = rect(
        card.left + 8.0,
        card.top + 66.0,
        card.right - 8.0,
        card.bottom - 14.0,
    );
    for (r, hit) in settings_hits {
        if hit == SettingsHit::Backdrop {
            continue;
        }
        let clip = if hit == SettingsHit::Close {
            card
        } else {
            viewport
        };
        if r.right > clip.left && r.left < clip.right && r.bottom > clip.top && r.top < clip.bottom
        {
            hits.push((
                rect(
                    r.left.max(clip.left),
                    r.top.max(clip.top),
                    r.right.min(clip.right),
                    r.bottom.min(clip.bottom),
                ),
                Hit::SettingsItem(hit),
            ));
        }
    }
    hits
}

#[allow(clippy::too_many_arguments)]
pub fn draw(
    rt: &ID2D1RenderTarget,
    factory: &ID2D1Factory,
    stroke: Option<&ID2D1StrokeStyle>,
    engine: &TextEngine,
    atlas: &mut ShadowAtlas,
    anim: &mut Animator,
    dpi: f32,
    w: f32,
    h: f32,
    scene: &Scene<'_>,
) -> Output {
    let g = geometry(w, h, scene.settings, scene.find_open);
    unsafe {
        rt.Clear(Some(&COL_BG));
    }
    let mut p = Painter {
        rt,
        factory,
        stroke,
        engine,
        atlas,
        anim,
        dpi,
        scene,
        hits: Vec::new(),
    };
    p.chrome(w);
    let sidebar_max = p.sidebar(&g);
    if let Some(doc) = scene.active.and_then(|i| scene.docs.get(i)) {
        if scene.find_open && !scene.editing {
            p.find(&g);
        }
        if !scene.editing {
            p.reader(&g);
        }
        p.status(&g, w, doc);
        if !scene.editing {
            p.annotation(&g);
        }
    } else {
        p.empty(&g);
    }
    let mut settings_max = 0.0;
    if scene.settings_open {
        let hovered = match scene.hovered {
            Some(Hit::SettingsItem(h)) => Some(h),
            _ => None,
        };
        let pressed = match scene.pressed {
            Some(Hit::SettingsItem(h)) => Some(h),
            _ => None,
        };
        let out = render_settings_modal(
            rt,
            factory,
            stroke,
            engine,
            p.atlas,
            p.anim,
            dpi,
            w,
            h,
            scene.settings_scroll,
            scene.settings,
            scene.paths,
            scene.hotkey_errors,
            scene.recording.clone(),
            scene.local_hk_err.clone(),
            hovered,
            pressed,
            scene.grabbing_knob,
        );
        settings_max = (out.content_height - out.viewport_height).max(0.0);
        // Replace the base map entirely. Only the four areas outside the card
        // dismiss it; blank card space has no action and cannot reach base hits.
        p.hits = modal_hits(w, h, out.card_rect, out.hits);
    }
    draw_toasts(rt, engine, p.atlas, dpi, w, h, scene.toasts);
    Output {
        hits: p.hits,
        sidebar_max,
        settings_max,
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;
    use crate::layout::{build_layout, ImageCache};
    use crate::markdown::parse_document;
    use crate::state::TextFile;
    use windows::Win32::Graphics::{
        Direct2D::{
            D2D1CreateFactory, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_RENDER_TARGET_PROPERTIES,
            D2D1_RENDER_TARGET_TYPE_SOFTWARE,
        },
        Imaging::{GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnDemand},
    };

    #[test]
    fn native_reader_keeps_controls_separate_and_filename_readable() {
        crate::platform::init_com();
        let engine = TextEngine::new().unwrap();
        let factory: ID2D1Factory =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }.unwrap();
        let stroke = crate::icons::create_round_stroke(&factory);
        let wic = engine.wic.as_ref().unwrap();
        let docs = [OpenDoc::from(TextFile {
            path: r"D:\文档\游戏攻略\角色培养和装备收集总指南_全图鉴全成就完整阅读攻略.md".into(),
            name: "角色培养和装备收集总指南_全图鉴全成就完整阅读攻略.md".into(),
            content: "# 角色培养和装备收集总指南\n\n> 适用：初次阅读与查阅。\n>\n> 范围：从开局准备到全部物品的收集路线。\n\n## 目录\n\n- 开局准备\n- 角色培养\n- 装备收集\n\n| 项目 | 说明 |\n| --- | --- |\n| 角色 | 完整记录 |".into(),
            modified: 0.0, size: 768, encoding: "UTF-8".into(), revision: String::new(),
        })];
        let parsed = parse_document(&docs[0].content, DocKind::Markdown, false, false);
        let paths = AppPaths {
            data_dir: std::path::PathBuf::new(),
            portable: true,
            portable_failed: false,
        };
        let settings = Settings::default();
        let errors = HashMap::new();
        let dpi = 1.5;
        for (width, height) in [(1707u32, 960u32), (1140, 780)] {
            let (w, h) = (width as f32 / dpi, height as f32 / dpi);
            let bitmap = unsafe {
                wic.CreateBitmap(
                    width,
                    height,
                    &GUID_WICPixelFormat32bppPBGRA,
                    WICBitmapCacheOnDemand,
                )
            }
            .unwrap();
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                dpiX: dpi * 96.0,
                dpiY: dpi * 96.0,
                ..Default::default()
            };
            let rt = unsafe { factory.CreateWicBitmapRenderTarget(&bitmap, &props) }.unwrap();
            let g = geometry(w, h, &settings, false);
            assert!(g.sidebar.right < g.reader.left);
            assert!(g.content_width >= 460.0);
            let short = elide_filename(
                &engine,
                &docs[0].name,
                g.sidebar.right - g.sidebar.left - 96.0,
                13.5,
                false,
            );
            assert!(short.ends_with("….md") && !short.starts_with('…'));
            let laid = build_layout(
                &engine,
                &rt,
                &mut ImageCache::default(),
                &parsed.blocks,
                "",
                g.content_width,
                16.0,
                DocPalette::main_reader(),
                18.0,
                106.0,
            );
            let scene = Scene {
                settings: &settings,
                paths: &paths,
                docs: &docs,
                active: Some(0),
                recent: &[],
                parsed: Some(&parsed),
                laid: &laid,
                extras: None,
                main_scroll: 0.0,
                sidebar_scroll: 0.0,
                settings_scroll: 0.0,
                settings_open: false,
                editing: false,
                dirty: false,
                find_open: false,
                find_status: "",
                toasts: &[],
                hotkey_errors: &errors,
                recording: None,
                local_hk_err: None,
                hovered: None,
                pressed: None,
                grabbing_knob: None,
                annotation_at: None,
                annotation_existing: false,
                maximized: false,
                overlay_visible: false,
            };
            unsafe {
                rt.BeginDraw();
            }
            let output = draw(
                &rt,
                &factory,
                stroke.as_ref(),
                &engine,
                &mut ShadowAtlas::default(),
                &mut Animator::default(),
                dpi,
                w,
                h,
                &scene,
            );
            unsafe { rt.EndDraw(None, None) }.unwrap();
            let mut header: Vec<_> = output
                .hits
                .iter()
                .filter(|(r, _)| r.bottom <= 74.0)
                .collect();
            header.sort_by(|a, b| a.0.left.total_cmp(&b.0.left));
            assert_eq!(header.len(), 11);
            assert!(header.windows(2).all(|p| p[0].0.right <= p[1].0.left));
            if let Some(path) = std::env::var_os("NEUMO_LAYOUT_PREVIEW") {
                let dir = std::path::PathBuf::from(path);
                std::fs::create_dir_all(&dir).unwrap();
                let mut bytes = vec![0; width as usize * height as usize * 4];
                unsafe { bitmap.CopyPixels(std::ptr::null(), width * 4, &mut bytes) }.unwrap();
                for rgba in bytes.chunks_exact_mut(4) {
                    rgba.swap(0, 2);
                }
                tiny_skia::Pixmap::from_vec(
                    bytes,
                    tiny_skia::IntSize::from_wh(width, height).unwrap(),
                )
                .unwrap()
                .save_png(dir.join(format!("reader-{width}x{height}.png")))
                .unwrap();
            }
        }
        // The test runner owns the thread's COM apartment; no windows or user data were touched.
    }
}
