use std::collections::HashMap;
use std::path::Path;
use windows::core::{Interface, PCWSTR};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D_RECT_F, D2D_SIZE_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap, ID2D1Brush, ID2D1Factory, ID2D1RenderTarget, ID2D1SolidColorBrush,
    ID2D1StrokeStyle, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_CAP_STYLE_ROUND,
    D2D1_DASH_STYLE_DOT, D2D1_ELLIPSE, D2D1_LINE_JOIN_ROUND, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout, IDWriteTypography,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_FEATURE, DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_ITALIC, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_MEDIUM,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_HIT_TEST_METRICS,
    DWRITE_LINE_SPACING_METHOD_UNIFORM, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS,
    DWRITE_TEXT_RANGE, DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows_numerics::Vector2 as D2D_POINT_2F;

use crate::icons::{draw_icon, Icon};
use crate::markdown::{AlertKind, ColAlign, DocBlock, ImageBlock, RichText, SearchMatch};
use crate::platform::to_wide;
use crate::state::{Anchor, Mark, Slice};
use crate::theme::{
    rgba, NeuShadow, ShadowAtlas, COL_ACCENT, COL_BG, COL_DARK, COL_FIND_MATCH, COL_FLAT,
    COL_HAIRLINE, COL_INK_HIGHLIGHT, COL_INK_NOTE, COL_MARK_BG, COL_SELECTION, COL_TABLE_EVEN,
    COL_TEXT, COL_TEXT_2, COL_WARN, PEEK_ACCENT_TRANS, PEEK_OUTLINE_DARK, PEEK_OUTLINE_LIGHT,
    PEEK_TEXT2_TRANS, PEEK_TEXT_TRANS, PEEK_WARN_TRANS, R_BTN,
};

/* =========================================================
DirectWrite 字体服务与图片缓存
========================================================= */

pub struct TextEngine {
    pub dwrite: IDWriteFactory,
    pub ui_font: String,
    pub mono_font: String,
    pub ui_font_w: Vec<u16>,
    pub mono_font_w: Vec<u16>,
    pub tabular_typo: Option<IDWriteTypography>,
    pub wic: Option<IWICImagingFactory>,
}

impl TextEngine {
    pub fn new() -> Result<Self, String> {
        let dwrite: IDWriteFactory = unsafe {
            DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
                .map_err(|e| format!("初始化 DirectWrite 失败: {e}"))?
        };
        let ui_font = pick_installed_font(
            &dwrite,
            &[
                "HarmonyOS Sans SC",
                "MiSans",
                "Microsoft YaHei UI",
                "Microsoft YaHei",
                "Segoe UI",
            ],
            "Microsoft YaHei UI",
        );
        let mono_font = pick_installed_font(
            &dwrite,
            &[
                "Cascadia Mono",
                "JetBrains Mono",
                "Sarasa Mono SC",
                "Consolas",
                "Courier New",
            ],
            "Consolas",
        );
        let tabular_typo = unsafe {
            dwrite.CreateTypography().ok().inspect(|t| {
                let _ = t.AddFontFeature(DWRITE_FONT_FEATURE {
                    nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
                    parameter: 1,
                });
            })
        };
        let wic =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok() };
        Ok(Self {
            dwrite,
            ui_font_w: to_wide(&ui_font),
            mono_font_w: to_wide(&mono_font),
            ui_font,
            mono_font,
            tabular_typo,
            wic,
        })
    }

    pub fn create_format(
        &self,
        mono: bool,
        size: f32,
        weight: DWRITE_FONT_WEIGHT,
        wrap: bool,
        align: DWRITE_TEXT_ALIGNMENT,
        vcenter: bool,
    ) -> Option<IDWriteTextFormat> {
        let family = if mono {
            &self.mono_font_w
        } else {
            &self.ui_font_w
        };
        let locale = to_wide("zh-CN");
        unsafe {
            let fmt = self
                .dwrite
                .CreateTextFormat(
                    PCWSTR(family.as_ptr()),
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size.max(8.0),
                    PCWSTR(locale.as_ptr()),
                )
                .ok()?;
            let _ = fmt.SetWordWrapping(if wrap {
                DWRITE_WORD_WRAPPING_WRAP
            } else {
                DWRITE_WORD_WRAPPING_NO_WRAP
            });
            let _ = fmt.SetTextAlignment(align);
            let _ = fmt.SetParagraphAlignment(if vcenter {
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER
            } else {
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR
            });
            Some(fmt)
        }
    }

    pub fn create_layout(
        &self,
        text: &str,
        fmt: &IDWriteTextFormat,
        max_w: f32,
        max_h: f32,
        tabular_nums: bool,
    ) -> Option<IDWriteTextLayout> {
        let w: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let layout = self
                .dwrite
                .CreateTextLayout(&w, fmt, max_w.max(1.0), max_h.max(1.0))
                .ok()?;
            if tabular_nums {
                if let Some(ref typo) = self.tabular_typo {
                    let _ = layout.SetTypography(
                        typo,
                        DWRITE_TEXT_RANGE {
                            startPosition: 0,
                            length: w.len() as u32,
                        },
                    );
                }
            }
            Some(layout)
        }
    }

    pub fn draw_ui_text(
        &self,
        rt: &ID2D1RenderTarget,
        text: &str,
        rect: D2D_RECT_F,
        size: f32,
        weight: DWRITE_FONT_WEIGHT,
        color: D2D1_COLOR_F,
        mono: bool,
        align: DWRITE_TEXT_ALIGNMENT,
        vcenter: bool,
        tabular: bool,
    ) {
        let w = (rect.right - rect.left).max(1.0);
        let h = (rect.bottom - rect.top).max(1.0);
        let Some(fmt) = self.create_format(mono, size, weight, false, align, vcenter) else {
            return;
        };
        let Some(layout) = self.create_layout(text, &fmt, w, h, tabular) else {
            return;
        };
        unsafe {
            if let Ok(brush) = rt.CreateSolidColorBrush(&color, None) {
                rt.DrawTextLayout(
                    D2D_POINT_2F {
                        X: rect.left,
                        Y: rect.top,
                    },
                    &layout,
                    &brush,
                    windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
                );
            }
        }
    }

    pub fn draw_outlined_ui_text(
        &self,
        rt: &ID2D1RenderTarget,
        text: &str,
        rect: D2D_RECT_F,
        size: f32,
        weight: DWRITE_FONT_WEIGHT,
        color: D2D1_COLOR_F,
        outline: Option<D2D1_COLOR_F>,
        mono: bool,
        align: DWRITE_TEXT_ALIGNMENT,
        vcenter: bool,
        tabular: bool,
    ) {
        let w = (rect.right - rect.left).max(1.0);
        let h = (rect.bottom - rect.top).max(1.0);
        let Some(fmt) = self.create_format(mono, size, weight, false, align, vcenter) else {
            return;
        };
        let Some(layout) = self.create_layout(text, &fmt, w, h, tabular) else {
            return;
        };
        unsafe {
            if let Some(oc) = outline {
                if let Ok(ob) = rt.CreateSolidColorBrush(&oc, None) {
                    for (dx, dy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                        rt.DrawTextLayout(
                            D2D_POINT_2F {
                                X: rect.left + dx,
                                Y: rect.top + dy,
                            },
                            &layout,
                            &ob,
                            windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        );
                    }
                }
            }
            if let Ok(brush) = rt.CreateSolidColorBrush(&color, None) {
                rt.DrawTextLayout(
                    D2D_POINT_2F {
                        X: rect.left,
                        Y: rect.top,
                    },
                    &layout,
                    &brush,
                    windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
                );
            }
        }
    }

    pub fn measure_single_line(
        &self,
        text: &str,
        size: f32,
        weight: DWRITE_FONT_WEIGHT,
        mono: bool,
    ) -> f32 {
        let Some(fmt) = self.create_format(
            mono,
            size,
            weight,
            false,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            false,
        ) else {
            return text.len() as f32 * size * 0.6;
        };
        let Some(layout) = self.create_layout(text, &fmt, 4096.0, 100.0, true) else {
            return text.len() as f32 * size * 0.6;
        };
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe {
            let _ = layout.GetMetrics(&mut m);
        }
        m.widthIncludingTrailingWhitespace
    }
}

fn pick_installed_font(dwrite: &IDWriteFactory, candidates: &[&str], fallback: &str) -> String {
    unsafe {
        let mut collection = None;
        if dwrite
            .GetSystemFontCollection(&mut collection, false)
            .is_ok()
        {
            if let Some(col) = collection {
                for &name in candidates {
                    let w = to_wide(name);
                    let mut idx = 0u32;
                    let mut exists = windows::core::BOOL(0);
                    if col
                        .FindFamilyName(PCWSTR(w.as_ptr()), &mut idx, &mut exists)
                        .is_ok()
                        && exists.as_bool()
                    {
                        return name.to_string();
                    }
                }
            }
        }
    }
    fallback.to_string()
}

#[derive(Clone)]
pub struct CachedImage {
    pub bitmap: ID2D1Bitmap,
    pub width: f32,
    pub height: f32,
}

#[derive(Default)]
pub struct ImageCache {
    entries: HashMap<String, Option<CachedImage>>,
}

impl ImageCache {
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn get_or_load(
        &mut self,
        engine: &TextEngine,
        rt: &ID2D1RenderTarget,
        base_dir: &str,
        raw_src: &str,
    ) -> Option<CachedImage> {
        let src = raw_src.trim();
        let encoded = crate::image_bytes::is_embedded(src) || crate::image_bytes::is_remote(src);
        let key = if encoded {
            src.to_owned()
        } else {
            resolve_local_image_path(base_dir, src)?
        };
        if let Some(cached) = self.entries.get(&key) {
            return cached.clone();
        }
        let loaded = if encoded {
            match crate::image_bytes::request(src) {
                crate::image_bytes::ImageBytes::Ready(bytes) => {
                    load_bitmap_bytes(engine, rt, &bytes)
                }
                crate::image_bytes::ImageBytes::Invalid => None,
                crate::image_bytes::ImageBytes::Pending => return None,
            }
        } else {
            load_bitmap_wic(engine, rt, Path::new(&key))
        };
        self.entries.insert(key, loaded.clone());
        loaded
    }
}

fn resolve_local_image_path(base_dir: &str, src: &str) -> Option<String> {
    let trimmed = src.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with("data:")
    {
        return None;
    }
    let clean = trimmed
        .strip_prefix("file:///")
        .or_else(|| trimmed.strip_prefix("file://"))
        .unwrap_or(trimmed);
    let clean = clean.split('?').next().unwrap_or(clean);
    let decoded = percent_decode(clean);
    let full = crate::state::resolve_rel_path(base_dir, &decoded);
    Some(full)
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

fn load_bitmap_wic(
    engine: &TextEngine,
    rt: &ID2D1RenderTarget,
    path: &Path,
) -> Option<CachedImage> {
    let wic = engine.wic.as_ref()?;
    if !path.is_file() {
        return None;
    }
    let wpath = to_wide(&path.to_string_lossy());
    unsafe {
        let decoder = wic
            .CreateDecoderFromFilename(
                PCWSTR(wpath.as_ptr()),
                None,
                windows::Win32::Foundation::GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )
            .ok()?;
        decode_bitmap(wic, rt, &decoder)
    }
}

fn load_bitmap_bytes(
    engine: &TextEngine,
    rt: &ID2D1RenderTarget,
    bytes: &[u8],
) -> Option<CachedImage> {
    let wic = engine.wic.as_ref()?;
    unsafe {
        let stream = wic.CreateStream().ok()?;
        stream.InitializeFromMemory(bytes).ok()?;
        let decoder = wic
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
            .ok()?;
        decode_bitmap(wic, rt, &decoder)
    }
}

unsafe fn decode_bitmap(
    wic: &IWICImagingFactory,
    rt: &ID2D1RenderTarget,
    decoder: &windows::Win32::Graphics::Imaging::IWICBitmapDecoder,
) -> Option<CachedImage> {
    let frame = decoder.GetFrame(0).ok()?;
    let (mut w, mut h) = (0, 0);
    frame.GetSize(&mut w, &mut h).ok()?;
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > 80_000_000 {
        return None;
    }
    let converter = wic.CreateFormatConverter().ok()?;
    if w.max(h) > 2400 {
        let scale = 2400.0 / w.max(h) as f32;
        let scaler = wic.CreateBitmapScaler().ok()?;
        scaler
            .Initialize(
                &frame,
                (w as f32 * scale).round().max(1.0) as u32,
                (h as f32 * scale).round().max(1.0) as u32,
                windows::Win32::Graphics::Imaging::WICBitmapInterpolationModeFant,
            )
            .ok()?;
        converter
            .Initialize(
                &scaler,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;
    } else {
        converter
            .Initialize(
                &frame,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;
    }
    let bitmap = rt.CreateBitmapFromWicBitmap(&converter, None).ok()?;
    Some(CachedImage {
        bitmap,
        width: w as f32,
        height: h as f32,
    })
}

/* =========================================================
文档排版几何与渲染树
========================================================= */

#[derive(Clone, Copy)]
pub struct DocPalette {
    pub text: D2D1_COLOR_F,
    pub text2: D2D1_COLOR_F,
    pub accent: D2D1_COLOR_F,
    pub warn: D2D1_COLOR_F,
    pub hairline: D2D1_COLOR_F,
    pub flat_bg: D2D1_COLOR_F,
    pub table_even: D2D1_COLOR_F,
    pub outline: Option<D2D1_COLOR_F>,
    pub is_overlay: bool,
    pub is_card_mode: bool,
    pub base_weight: DWRITE_FONT_WEIGHT,
    pub line_height_ratio: f32,
}

impl DocPalette {
    pub fn main_reader() -> Self {
        Self {
            text: COL_TEXT,
            text2: COL_TEXT_2,
            accent: COL_ACCENT,
            warn: COL_WARN,
            hairline: COL_HAIRLINE,
            flat_bg: COL_FLAT,
            table_even: COL_TABLE_EVEN,
            outline: None,
            is_overlay: false,
            is_card_mode: false,
            base_weight: DWRITE_FONT_WEIGHT_NORMAL,
            line_height_ratio: 1.85,
        }
    }

    pub fn overlay(opacity: f32, card_mode: bool) -> Self {
        let outlined = opacity < 0.97;
        let transparent = opacity < 0.5;
        let flat_alpha = (opacity * 0.85).clamp(0.0, 1.0);
        Self {
            text: if transparent {
                PEEK_TEXT_TRANS
            } else {
                COL_TEXT
            },
            text2: if transparent {
                PEEK_TEXT2_TRANS
            } else {
                COL_TEXT_2
            },
            accent: if transparent {
                PEEK_ACCENT_TRANS
            } else {
                COL_ACCENT
            },
            warn: if transparent {
                PEEK_WARN_TRANS
            } else {
                COL_WARN
            },
            hairline: rgba(0xD6, 0xC8, 0xBD, (0.3 + opacity * 0.4).clamp(0.25, 0.9)),
            flat_bg: rgba(0xE8, 0xDC, 0xD1, flat_alpha),
            table_even: rgba(0xE8, 0xDC, 0xD1, flat_alpha * 0.55),
            outline: if outlined {
                Some(if transparent {
                    PEEK_OUTLINE_DARK
                } else {
                    PEEK_OUTLINE_LIGHT
                })
            } else {
                None
            },
            is_overlay: true,
            is_card_mode: card_mode,
            base_weight: DWRITE_FONT_WEIGHT_MEDIUM,
            line_height_ratio: 1.70,
        }
    }
}

#[derive(Clone)]
pub struct LinkRange {
    pub start_u16: usize,
    pub end_u16: usize,
    pub url: String,
}

#[derive(Clone)]
pub struct InlineBgRun {
    pub start_u16: usize,
    pub end_u16: usize,
    pub color: D2D1_COLOR_F,
    pub radius: f32,
}

pub struct TextRunItem {
    pub layout: IDWriteTextLayout,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub default_color: D2D1_COLOR_F,
    pub text_block_id: Option<usize>,
    pub top_block_index: usize,
    pub utf16_len: usize,
    pub links: Vec<LinkRange>,
    pub inline_bgs: Vec<InlineBgRun>,
    pub dim_ranges: Vec<(usize, usize)>,
    pub accent_ranges: Vec<(usize, usize)>,
}

pub enum DecorItem {
    FillRoundedRect {
        rect: D2D_RECT_F,
        radius: f32,
        color: D2D1_COLOR_F,
    },
    StrokeRoundedRect {
        rect: D2D_RECT_F,
        radius: f32,
        color: D2D1_COLOR_F,
        width: f32,
    },
    Line {
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        color: D2D1_COLOR_F,
        width: f32,
    },
    BulletDot {
        cx: f32,
        cy: f32,
        r: f32,
        color: D2D1_COLOR_F,
    },
    TaskBox {
        rect: D2D_RECT_F,
        checked: bool,
    },
    Image {
        rect: D2D_RECT_F,
        bitmap: ID2D1Bitmap,
    },
}

pub struct CodeCopyBtn {
    pub rect: D2D_RECT_F,
    pub code: String,
    pub block_index: usize,
}

pub struct HeadingPos {
    pub id: String,
    pub text: String,
    pub y: f32,
    pub top_block_index: usize,
}

pub struct TopBlockBounds {
    pub y: f32,
    pub height: f32,
    pub bottom: f32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextHit {
    pub text_block_id: usize,
    pub offset_u16: usize,
    pub link_url: Option<String>,
}

pub struct LaidOutDoc {
    pub width: f32,
    pub font_size: f32,
    pub total_height: f32,
    pub top_blocks: Vec<TopBlockBounds>,
    pub headings: Vec<HeadingPos>,
    pub decors: Vec<DecorItem>,
    pub texts: Vec<TextRunItem>,
    pub code_copies: Vec<CodeCopyBtn>,
    /// text_block_id -> indices into `texts`
    pub tb_to_texts: HashMap<usize, Vec<usize>>,
}

impl Default for LaidOutDoc {
    fn default() -> Self {
        Self {
            width: 0.0,
            font_size: 16.0,
            total_height: 0.0,
            top_blocks: Vec::new(),
            headings: Vec::new(),
            decors: Vec::new(),
            texts: Vec::new(),
            code_copies: Vec::new(),
            tb_to_texts: HashMap::new(),
        }
    }
}

impl LaidOutDoc {
    /// 与原版 Reader.tsx capture() 完全一致：二分寻找视口顶部的顶层块和块内比例
    pub fn capture_anchor(&self, scroll_top: f32) -> Anchor {
        if scroll_top <= 1.0 || self.top_blocks.is_empty() {
            return Anchor { i: 0, f: -1.0 };
        }
        let mut lo = 0usize;
        let mut hi = self.top_blocks.len().saturating_sub(1);
        let mut found = None;
        while lo <= hi {
            let mid = (lo + hi) >> 1;
            if self.top_blocks[mid].bottom > scroll_top + 1.0 {
                found = Some(mid);
                if mid == 0 {
                    break;
                }
                hi = mid - 1;
            } else {
                lo = mid + 1;
            }
        }
        let i = found.unwrap_or(self.top_blocks.len() - 1);
        let b = &self.top_blocks[i];
        let f = if b.height > 0.5 {
            (scroll_top - b.y) / b.height
        } else {
            0.0
        };
        Anchor { i, f }
    }

    pub fn resolve_anchor(&self, anchor: Anchor) -> Option<f32> {
        if anchor.i == 0 && anchor.f <= -1.0 {
            return Some(0.0);
        }
        let b = self.top_blocks.get(anchor.i)?;
        Some((b.y + anchor.f * b.height).max(0.0))
    }

    pub fn current_heading_id(
        &self,
        scroll_top: f32,
        ratio: f32,
        threshold: f32,
    ) -> Option<String> {
        if self.headings.is_empty() {
            return None;
        }
        let limit = scroll_top + threshold;
        let mut current = None;
        for h in &self.headings {
            if h.y <= limit {
                current = Some(h.id.clone());
            } else {
                break;
            }
        }
        if current.is_none() && ratio >= 0.999 {
            current = self.headings.last().map(|h| h.id.clone());
        }
        current
    }

    pub fn current_heading_text(&self, scroll_top: f32, threshold: f32) -> String {
        let limit = scroll_top + threshold;
        let mut cur = "";
        for h in &self.headings {
            if h.y <= limit {
                cur = &h.text;
            } else {
                break;
            }
        }
        cur.to_string()
    }

    pub fn heading_y_by_id(&self, id: &str) -> Option<f32> {
        let lower = id.to_lowercase();
        let uc = format!("user-content-{id}");
        self.headings
            .iter()
            .find(|h| h.id == id || h.id == uc || h.id.to_lowercase() == lower)
            .map(|h| (h.y - 12.0).max(0.0))
    }

    /// 命中测试：文档坐标 (doc_x, doc_y) 映射到精确文字块与 UTF-16 偏移
    pub fn hit_test(&self, doc_x: f32, doc_y: f32) -> Option<TextHit> {
        for item in &self.texts {
            let Some(tb_id) = item.text_block_id else {
                continue;
            };
            if doc_y >= item.y - 2.0
                && doc_y <= item.y + item.h + 2.0
                && doc_x >= item.x - 4.0
                && doc_x <= item.x + item.w + 8.0
            {
                let mut is_trailing = windows::core::BOOL(0);
                let mut is_inside = windows::core::BOOL(0);
                let mut metrics = DWRITE_HIT_TEST_METRICS::default();
                let ok = unsafe {
                    item.layout
                        .HitTestPoint(
                            doc_x - item.x,
                            doc_y - item.y,
                            &mut is_trailing,
                            &mut is_inside,
                            &mut metrics,
                        )
                        .is_ok()
                };
                if ok {
                    let pos = (metrics.textPosition
                        + if is_trailing.as_bool() {
                            metrics.length
                        } else {
                            0
                        }) as usize;
                    let pos = pos.min(item.utf16_len);
                    let link_url = if is_inside.as_bool() {
                        item.links
                            .iter()
                            .find(|l| pos >= l.start_u16 && pos < l.end_u16)
                            .map(|l| l.url.clone())
                    } else {
                        None
                    };
                    return Some(TextHit {
                        text_block_id: tb_id,
                        offset_u16: pos,
                        link_url,
                    });
                }
            }
        }
        None
    }

    /// 查找距离 (doc_x, doc_y) 最近的文字光标位置（用于拖动选区超出单行或空白处时顺滑延续）
    pub fn hit_test_nearest(&self, doc_x: f32, doc_y: f32) -> Option<TextHit> {
        if let Some(exact) = self.hit_test(doc_x, doc_y) {
            return Some(exact);
        }
        let mut best_idx = None;
        let mut best_dist = f32::MAX;
        for (i, item) in self.texts.iter().enumerate() {
            if item.text_block_id.is_none() || item.utf16_len == 0 {
                continue;
            }
            let dy = if doc_y < item.y {
                item.y - doc_y
            } else if doc_y > item.y + item.h {
                doc_y - (item.y + item.h)
            } else {
                0.0
            };
            let dx = if doc_x < item.x {
                item.x - doc_x
            } else if doc_x > item.x + item.w {
                doc_x - (item.x + item.w)
            } else {
                0.0
            };
            let dist = dy * 4.0 + dx;
            if dist < best_dist {
                best_dist = dist;
                best_idx = Some(i);
            }
        }
        let item = self.texts.get(best_idx?)?;
        let tb_id = item.text_block_id?;
        let lx = (doc_x - item.x).clamp(0.0, item.w);
        let ly = (doc_y - item.y).clamp(0.0, item.h);
        let mut is_trailing = windows::core::BOOL(0);
        let mut is_inside = windows::core::BOOL(0);
        let mut metrics = DWRITE_HIT_TEST_METRICS::default();
        unsafe {
            let _ =
                item.layout
                    .HitTestPoint(lx, ly, &mut is_trailing, &mut is_inside, &mut metrics);
        }
        let pos = (metrics.textPosition
            + if is_trailing.as_bool() {
                metrics.length
            } else {
                0
            }) as usize;
        Some(TextHit {
            text_block_id: tb_id,
            offset_u16: pos.min(item.utf16_len),
            link_url: None,
        })
    }

    /// 计算某个文字块内 UTF-16 范围在文档坐标中的包围矩形列表
    pub fn text_range_rects(
        &self,
        text_block_id: usize,
        start_u16: usize,
        end_u16: usize,
    ) -> Vec<D2D_RECT_F> {
        let mut rects = Vec::new();
        let Some(indices) = self.tb_to_texts.get(&text_block_id) else {
            return rects;
        };
        if end_u16 <= start_u16 {
            return rects;
        }
        for &idx in indices {
            let item = &self.texts[idx];
            let s = start_u16.min(item.utf16_len);
            let e = end_u16.min(item.utf16_len);
            if e <= s {
                continue;
            }
            let len = (e - s) as u32;
            let mut count = 0u32;
            unsafe {
                let _ = item
                    .layout
                    .HitTestTextRange(s as u32, len, item.x, item.y, None, &mut count);
                if count == 0 {
                    continue;
                }
                let mut buf = vec![DWRITE_HIT_TEST_METRICS::default(); count as usize];
                if item
                    .layout
                    .HitTestTextRange(s as u32, len, item.x, item.y, Some(&mut buf), &mut count)
                    .is_ok()
                {
                    for m in buf.into_iter().take(count as usize) {
                        if m.width > 0.2 && m.height > 0.2 {
                            rects.push(D2D_RECT_F {
                                left: m.left,
                                top: m.top,
                                right: m.left + m.width,
                                bottom: m.top + m.height,
                            });
                        }
                    }
                }
            }
        }
        rects
    }

    pub fn hit_test_code_copy(&self, doc_x: f32, doc_y: f32) -> Option<&CodeCopyBtn> {
        self.code_copies.iter().find(|b| {
            doc_x >= b.rect.left
                && doc_x <= b.rect.right
                && doc_y >= b.rect.top
                && doc_y <= b.rect.bottom
        })
    }
}

/* =========================================================
核心排版构建器
========================================================= */

pub fn build_layout(
    engine: &TextEngine,
    rt: &ID2D1RenderTarget,
    images: &mut ImageCache,
    blocks: &[DocBlock],
    base_dir: &str,
    content_width: f32,
    font_size: f32,
    palette: DocPalette,
    top_pad: f32,
    bottom_pad: f32,
) -> LaidOutDoc {
    let mut doc = LaidOutDoc {
        width: content_width.max(120.0),
        font_size,
        ..LaidOutDoc::default()
    };
    let mut y = top_pad;
    for (top_idx, block) in blocks.iter().enumerate() {
        let start_y = y;
        let is_first = top_idx == 0;
        y = layout_block(
            engine, rt, images, base_dir, block, 0.0, doc.width, y, font_size, palette, top_idx,
            is_first, false, &mut doc,
        );
        doc.top_blocks.push(TopBlockBounds {
            y: start_y,
            height: (y - start_y).max(1.0),
            bottom: y,
        });
    }
    doc.total_height = y + bottom_pad;
    for (idx, t) in doc.texts.iter().enumerate() {
        if let Some(tb) = t.text_block_id {
            doc.tb_to_texts.entry(tb).or_default().push(idx);
        }
    }
    doc
}

#[allow(clippy::too_many_arguments)]
fn layout_block(
    engine: &TextEngine,
    rt: &ID2D1RenderTarget,
    images: &mut ImageCache,
    base_dir: &str,
    block: &DocBlock,
    x: f32,
    avail_w: f32,
    mut y: f32,
    font_size: f32,
    palette: DocPalette,
    top_idx: usize,
    is_first: bool,
    in_quote: bool,
    out: &mut LaidOutDoc,
) -> f32 {
    let avail_w = avail_w.max(60.0);
    match block {
        DocBlock::Heading {
            level, id, content, ..
        } => {
            let (scale, mt, mb, col) = match level {
                1 => (1.85, if is_first { 0.0 } else { 0.35 }, 0.72, palette.text),
                2 => (1.42, if is_first { 0.0 } else { 1.45 }, 0.62, palette.text),
                3 => (1.20, if is_first { 0.0 } else { 1.25 }, 0.50, palette.text),
                4 => (1.05, if is_first { 0.0 } else { 1.05 }, 0.45, palette.text),
                _ => (1.00, if is_first { 0.0 } else { 0.95 }, 0.38, palette.text2),
            };
            y += mt * font_size;
            let hy = y;
            out.headings.push(HeadingPos {
                id: id.clone(),
                text: content.text.clone(),
                y: hy,
                top_block_index: top_idx,
            });
            let h_size = font_size * scale;
            let h = push_rich_text(
                rt,
                engine,
                content,
                x,
                y,
                avail_w,
                h_size,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                1.35,
                col,
                palette,
                top_idx,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                false,
                out,
            );
            y += h;
            if *level == 2 {
                y += 0.30 * font_size;
                out.decors.push(DecorItem::Line {
                    x1: x,
                    y1: y,
                    x2: x + avail_w,
                    y2: y,
                    color: palette.hairline,
                    width: 1.0,
                });
            }
            y + mb * font_size
        }

        DocBlock::Paragraph {
            content,
            standalone_image,
            ..
        } => {
            if let Some(img) = standalone_image {
                y = layout_image(engine, rt, images, base_dir, img, x, avail_w, y, true, out);
                return y + font_size * 0.95;
            }
            let col = if in_quote {
                palette.text2
            } else {
                palette.text
            };
            let h = push_rich_text(
                rt,
                engine,
                content,
                x,
                y,
                avail_w,
                font_size,
                palette.base_weight,
                palette.line_height_ratio,
                col,
                palette,
                top_idx,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                false,
                out,
            );
            y + h + font_size * 0.85
        }

        DocBlock::Image(img) => {
            y = layout_image(engine, rt, images, base_dir, img, x, avail_w, y, false, out);
            y + font_size * 0.85
        }

        DocBlock::CodeBlock {
            lang,
            code,
            utf16_len,
            text_block_id,
            ..
        } => {
            if !is_first {
                y += font_size * 0.35;
            }
            let has_lang = !lang.is_empty();
            let pad_top = if has_lang { 34.0 } else { 15.0 };
            let pad_x = 18.0;
            let pad_bottom = 15.0;
            let code_size = (font_size * 0.86).max(11.0);
            let inner_w = (avail_w - pad_x * 2.0).max(40.0);

            let display_code = code.trim_end_matches('\n');
            let code_h = if let Some(fmt) = engine.create_format(
                true,
                code_size,
                palette.base_weight,
                true,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                false,
            ) {
                unsafe {
                    let _ = fmt.SetLineSpacing(
                        DWRITE_LINE_SPACING_METHOD_UNIFORM,
                        code_size * 1.65,
                        code_size * 1.28,
                    );
                }
                if let Some(layout) =
                    engine.create_layout(display_code, &fmt, inner_w, 100_000.0, true)
                {
                    let mut m = DWRITE_TEXT_METRICS::default();
                    unsafe {
                        let _ = layout.GetMetrics(&mut m);
                    }
                    let bh = m.height.max(code_size * 1.65);
                    let box_rect = D2D_RECT_F {
                        left: x,
                        top: y,
                        right: x + avail_w,
                        bottom: y + pad_top + bh + pad_bottom,
                    };
                    out.decors.push(DecorItem::FillRoundedRect {
                        rect: box_rect,
                        radius: 14.0,
                        color: palette.flat_bg,
                    });
                    if has_lang {
                        if let Some(lfmt) = engine.create_format(
                            true,
                            11.0,
                            DWRITE_FONT_WEIGHT_SEMI_BOLD,
                            false,
                            DWRITE_TEXT_ALIGNMENT_LEADING,
                            false,
                        ) {
                            let upper = lang.to_ascii_uppercase();
                            if let Some(ll) =
                                engine.create_layout(&upper, &lfmt, inner_w, 20.0, true)
                            {
                                out.texts.push(TextRunItem {
                                    layout: ll,
                                    x: x + pad_x,
                                    y: y + 11.0,
                                    w: inner_w,
                                    h: 16.0,
                                    default_color: palette.text2,
                                    text_block_id: None,
                                    top_block_index: top_idx,
                                    utf16_len: 0,
                                    links: Vec::new(),
                                    inline_bgs: Vec::new(),
                                    dim_ranges: Vec::new(),
                                    accent_ranges: Vec::new(),
                                });
                            }
                        }
                    }
                    if !palette.is_overlay {
                        out.code_copies.push(CodeCopyBtn {
                            rect: D2D_RECT_F {
                                left: x + avail_w - 64.0,
                                top: y + 8.0,
                                right: x + avail_w - 8.0,
                                bottom: y + 36.0,
                            },
                            code: display_code.to_string(),
                            block_index: top_idx,
                        });
                    }
                    out.texts.push(TextRunItem {
                        layout,
                        x: x + pad_x,
                        y: y + pad_top,
                        w: inner_w,
                        h: bh,
                        default_color: palette.text,
                        text_block_id: *text_block_id,
                        top_block_index: top_idx,
                        utf16_len: *utf16_len,
                        links: Vec::new(),
                        inline_bgs: Vec::new(),
                        dim_ranges: Vec::new(),
                        accent_ranges: Vec::new(),
                    });
                    pad_top + bh + pad_bottom
                } else {
                    40.0
                }
            } else {
                40.0
            };
            y + code_h + font_size * 0.9
        }

        DocBlock::BlockQuote { blocks, .. } => {
            if !is_first {
                y += font_size * 0.25;
            }
            let start_y = y;
            let indent = font_size * 1.1;
            let mut cy = y + 2.0;
            for (i, sub) in blocks.iter().enumerate() {
                cy = layout_block(
                    engine,
                    rt,
                    images,
                    base_dir,
                    sub,
                    x + indent,
                    avail_w - indent,
                    cy,
                    font_size,
                    palette,
                    top_idx,
                    i == 0,
                    true,
                    out,
                );
            }
            let end_y = (cy - font_size * 0.65).max(start_y + font_size);
            out.decors.push(DecorItem::Line {
                x1: x + 1.5,
                y1: start_y + 2.0,
                x2: x + 1.5,
                y2: end_y,
                color: COL_DARK,
                width: 3.0,
            });
            end_y + font_size * 0.9
        }

        DocBlock::Alert {
            kind,
            title,
            blocks,
            ..
        } => {
            if !is_first {
                y += font_size * 0.3;
            }
            let bar_col = match kind {
                AlertKind::Note | AlertKind::Important => palette.accent,
                AlertKind::Warning | AlertKind::Caution => palette.warn,
                AlertKind::Tip => palette.text2,
            };
            let start_y = y;
            let pad_x = font_size * 1.1;
            let pad_y = font_size * 0.72;
            let bg_idx = out.decors.len();
            // 占位背景，排完子块后回填高度
            out.decors.push(DecorItem::FillRoundedRect {
                rect: D2D_RECT_F::default(),
                radius: 12.0,
                color: palette.flat_bg,
            });
            let line_idx = out.decors.len();
            out.decors.push(DecorItem::Line {
                x1: x + 1.5,
                y1: start_y + 4.0,
                x2: x + 1.5,
                y2: start_y + 20.0,
                color: bar_col,
                width: 3.0,
            });

            let mut cy = start_y + pad_y;
            let title_size = font_size * 0.88;
            if let Some(tfmt) = engine.create_format(
                false,
                title_size,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                false,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                false,
            ) {
                if let Some(tl) =
                    engine.create_layout(title, &tfmt, avail_w - pad_x * 2.0, 40.0, false)
                {
                    let mut m = DWRITE_TEXT_METRICS::default();
                    unsafe {
                        let _ = tl.GetMetrics(&mut m);
                    }
                    out.texts.push(TextRunItem {
                        layout: tl,
                        x: x + pad_x,
                        y: cy,
                        w: avail_w - pad_x * 2.0,
                        h: m.height,
                        default_color: bar_col,
                        text_block_id: None,
                        top_block_index: top_idx,
                        utf16_len: 0,
                        links: Vec::new(),
                        inline_bgs: Vec::new(),
                        dim_ranges: Vec::new(),
                        accent_ranges: Vec::new(),
                    });
                    cy += m.height + font_size * 0.35;
                }
            }
            for (i, sub) in blocks.iter().enumerate() {
                cy = layout_block(
                    engine,
                    rt,
                    images,
                    base_dir,
                    sub,
                    x + pad_x,
                    avail_w - pad_x * 1.8,
                    cy,
                    font_size,
                    palette,
                    top_idx,
                    i == 0,
                    false,
                    out,
                );
            }
            let end_y = (cy - font_size * 0.85 + pad_y).max(start_y + pad_y * 2.0 + font_size);
            out.decors[bg_idx] = DecorItem::FillRoundedRect {
                rect: D2D_RECT_F {
                    left: x,
                    top: start_y,
                    right: x + avail_w,
                    bottom: end_y,
                },
                radius: 12.0,
                color: palette.flat_bg,
            };
            out.decors[line_idx] = DecorItem::Line {
                x1: x + 1.5,
                y1: start_y + 4.0,
                x2: x + 1.5,
                y2: end_y - 4.0,
                color: bar_col,
                width: 3.0,
            };
            end_y + font_size * 0.9
        }

        DocBlock::List {
            ordered,
            is_task_list,
            items,
            ..
        } => {
            let marker_w = if *is_task_list {
                font_size * 1.55
            } else if *ordered {
                font_size * 2.1
            } else {
                font_size * 1.5
            };
            let mut cy = y;
            for item in items {
                let item_y = cy;
                let checked = item.task_checked;
                if let Some(is_checked) = checked {
                    let bs = font_size * 0.92;
                    let top_off = (font_size * palette.line_height_ratio - bs) * 0.5;
                    out.decors.push(DecorItem::TaskBox {
                        rect: D2D_RECT_F {
                            left: x + 2.0,
                            top: item_y + top_off,
                            right: x + 2.0 + bs,
                            bottom: item_y + top_off + bs,
                        },
                        checked: is_checked,
                    });
                } else if *ordered {
                    let num_str = format!("{}.", item.number.unwrap_or(1));
                    let m_col = if palette.is_card_mode {
                        palette.accent
                    } else {
                        palette.text2
                    };
                    let m_weight = if palette.is_card_mode {
                        DWRITE_FONT_WEIGHT_BOLD
                    } else {
                        DWRITE_FONT_WEIGHT_NORMAL
                    };
                    if let Some(mfmt) = engine.create_format(
                        true,
                        font_size * 0.90,
                        m_weight,
                        false,
                        DWRITE_TEXT_ALIGNMENT_TRAILING,
                        false,
                    ) {
                        let lh = font_size * palette.line_height_ratio;
                        unsafe {
                            let _ = mfmt.SetLineSpacing(
                                DWRITE_LINE_SPACING_METHOD_UNIFORM,
                                lh,
                                lh * 0.78,
                            );
                        }
                        if let Some(ml) =
                            engine.create_layout(&num_str, &mfmt, marker_w - 7.0, lh + 4.0, true)
                        {
                            out.texts.push(TextRunItem {
                                layout: ml,
                                x,
                                y: item_y,
                                w: marker_w - 7.0,
                                h: lh,
                                default_color: m_col,
                                text_block_id: None,
                                top_block_index: top_idx,
                                utf16_len: 0,
                                links: Vec::new(),
                                inline_bgs: Vec::new(),
                                dim_ranges: Vec::new(),
                                accent_ranges: Vec::new(),
                            });
                        }
                    }
                } else {
                    let dot_y = item_y + font_size * palette.line_height_ratio * 0.5;
                    out.decors.push(DecorItem::BulletDot {
                        cx: x + marker_w * 0.45,
                        cy: dot_y,
                        r: (font_size * 0.16).clamp(2.2, 3.6),
                        color: palette.text2,
                    });
                }

                let item_dim = checked == Some(true);
                let mut inner_y = item_y;
                for (bi, sub) in item.blocks.iter().enumerate() {
                    inner_y = layout_block(
                        engine,
                        rt,
                        images,
                        base_dir,
                        sub,
                        x + marker_w,
                        avail_w - marker_w,
                        inner_y,
                        font_size,
                        palette,
                        top_idx,
                        bi == 0,
                        in_quote || item_dim,
                        out,
                    );
                }
                cy = (inner_y - font_size * 0.52).max(item_y + font_size * 1.4);
            }
            cy + font_size * 0.65
        }

        DocBlock::Table {
            alignments,
            headers,
            rows,
            ..
        } => {
            let cols = headers
                .len()
                .max(rows.iter().map(|r| r.len()).max().unwrap_or(0));
            if cols == 0 {
                return y;
            }
            if !is_first {
                y += font_size * 0.35;
            }
            let tbl_font = (font_size * 0.93).max(11.5);
            let pad_x = (tbl_font * 0.78).clamp(8.0, 14.0);
            let pad_y = (tbl_font * 0.48).clamp(6.0, 10.0);

            // 按每列内容估算权重并合理分配总宽，确保中文和窄列都不挤断
            let mut weights = vec![1.0f32; cols];
            for (c, h) in headers.iter().enumerate() {
                weights[c] = weights[c].max((h.utf16_len as f32).sqrt().clamp(1.0, 5.5));
            }
            for row in rows.iter().take(24) {
                for (c, cell) in row.iter().enumerate() {
                    if c < cols {
                        weights[c] = weights[c].max((cell.utf16_len as f32).sqrt().clamp(1.0, 6.5));
                    }
                }
            }
            let sum_w: f32 = weights.iter().sum::<f32>().max(1.0);
            let col_ws: Vec<f32> = weights
                .iter()
                .map(|w| (avail_w * (w / sum_w)).max(56.0))
                .collect();
            let total_col_w: f32 = col_ws.iter().sum();
            let scale = if total_col_w > avail_w {
                avail_w / total_col_w
            } else {
                1.0
            };
            let col_ws: Vec<f32> = col_ws.into_iter().map(|w| w * scale).collect();
            let table_w: f32 = col_ws.iter().sum();
            let start_y = y;

            let all_rows_count = (if headers.is_empty() { 0 } else { 1 }) + rows.len();
            let mut row_idx_global = 0usize;

            let mut render_row = |cells: &[RichText],
                                  is_header: bool,
                                  is_even_body: bool,
                                  ry: f32,
                                  out: &mut LaidOutDoc|
             -> f32 {
                let row_bg_idx = out.decors.len();
                let bg_col = if is_header {
                    Some(palette.flat_bg)
                } else if is_even_body {
                    Some(palette.table_even)
                } else {
                    None
                };
                if bg_col.is_some() {
                    out.decors.push(DecorItem::FillRoundedRect {
                        rect: D2D_RECT_F::default(),
                        radius: 0.0,
                        color: bg_col.unwrap(),
                    });
                }

                let mut cx = x;
                let mut max_h = tbl_font * 1.5;
                for c in 0..cols {
                    let cw = col_ws[c];
                    if let Some(cell) = cells.get(c) {
                        let align = match alignments.get(c).copied().unwrap_or(ColAlign::None) {
                            ColAlign::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                            ColAlign::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
                            _ => DWRITE_TEXT_ALIGNMENT_LEADING,
                        };
                        let h = push_rich_text(
                            rt,
                            engine,
                            cell,
                            cx + pad_x,
                            ry + pad_y,
                            (cw - pad_x * 2.0).max(20.0),
                            tbl_font,
                            if is_header {
                                DWRITE_FONT_WEIGHT_SEMI_BOLD
                            } else {
                                palette.base_weight
                            },
                            1.55,
                            palette.text,
                            palette,
                            top_idx,
                            align,
                            true,
                            out,
                        );
                        max_h = max_h.max(h);
                    }
                    cx += cw;
                }
                let row_bottom = ry + max_h + pad_y * 2.0;
                if let Some(col) = bg_col {
                    out.decors[row_bg_idx] = DecorItem::FillRoundedRect {
                        rect: D2D_RECT_F {
                            left: x + 0.5,
                            top: ry + 0.5,
                            right: x + table_w - 0.5,
                            bottom: row_bottom - 0.5,
                        },
                        radius: if row_idx_global == 0 || row_idx_global + 1 == all_rows_count {
                            10.0
                        } else {
                            0.0
                        },
                        color: col,
                    };
                }
                if row_idx_global + 1 < all_rows_count {
                    out.decors.push(DecorItem::Line {
                        x1: x,
                        y1: row_bottom,
                        x2: x + table_w,
                        y2: row_bottom,
                        color: palette.hairline,
                        width: 1.0,
                    });
                }
                row_idx_global += 1;
                row_bottom
            };

            if !headers.is_empty() {
                y = render_row(headers, true, false, y, out);
            }
            for (ri, row) in rows.iter().enumerate() {
                y = render_row(row, false, ri % 2 == 1, y, out);
            }

            // 垂直列分割线 + 外圆角细边框（平整表格，无阴影）
            let mut vx = x;
            for c in 0..cols.saturating_sub(1) {
                vx += col_ws[c];
                out.decors.push(DecorItem::Line {
                    x1: vx,
                    y1: start_y,
                    x2: vx,
                    y2: y,
                    color: palette.hairline,
                    width: 1.0,
                });
            }
            out.decors.push(DecorItem::StrokeRoundedRect {
                rect: D2D_RECT_F {
                    left: x,
                    top: start_y,
                    right: x + table_w,
                    bottom: y,
                },
                radius: 12.0,
                color: palette.hairline,
                width: 1.0,
            });
            y + font_size * 0.95
        }

        DocBlock::ThematicBreak { .. } => {
            y += font_size * 0.9;
            out.decors.push(DecorItem::Line {
                x1: x,
                y1: y,
                x2: x + avail_w,
                y2: y,
                color: palette.hairline,
                width: 1.0,
            });
            y + font_size * 1.1
        }

        DocBlock::PlainText {
            text,
            utf16_len,
            mono,
            text_block_id,
            ..
        } => {
            let p_size = if *mono { font_size * 0.88 } else { font_size };
            let lh_ratio = if *mono {
                1.70
            } else {
                palette.line_height_ratio
            };
            if let Some(fmt) = engine.create_format(
                *mono,
                p_size,
                palette.base_weight,
                true,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                false,
            ) {
                let lh = p_size * lh_ratio;
                unsafe {
                    let _ = fmt.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, lh, lh * 0.78);
                }
                if let Some(layout) = engine.create_layout(text, &fmt, avail_w, 100_000.0, *mono) {
                    let mut m = DWRITE_TEXT_METRICS::default();
                    unsafe {
                        let _ = layout.GetMetrics(&mut m);
                    }
                    let bh = m.height.max(lh);
                    out.texts.push(TextRunItem {
                        layout,
                        x,
                        y,
                        w: avail_w,
                        h: bh,
                        default_color: palette.text,
                        text_block_id: *text_block_id,
                        top_block_index: top_idx,
                        utf16_len: *utf16_len,
                        links: Vec::new(),
                        inline_bgs: Vec::new(),
                        dim_ranges: Vec::new(),
                        accent_ranges: Vec::new(),
                    });
                    return y + bh + font_size * 0.35;
                }
            }
            y + font_size
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn layout_image(
    engine: &TextEngine,
    rt: &ID2D1RenderTarget,
    images: &mut ImageCache,
    base_dir: &str,
    img: &ImageBlock,
    x: f32,
    avail_w: f32,
    y: f32,
    center: bool,
    out: &mut LaidOutDoc,
) -> f32 {
    if let Some(cached) = images.get_or_load(engine, rt, base_dir, &img.src) {
        let mut draw_w = img.width.unwrap_or(cached.width).max(16.0);
        let mut draw_h = img.height.unwrap_or(cached.height).max(16.0);
        if draw_w > avail_w {
            let ratio = avail_w / draw_w;
            draw_w = avail_w;
            draw_h *= ratio;
        }
        let draw_x = if center {
            x + (avail_w - draw_w) * 0.5
        } else {
            x
        };
        out.decors.push(DecorItem::Image {
            rect: D2D_RECT_F {
                left: draw_x,
                top: y,
                right: draw_x + draw_w,
                bottom: y + draw_h,
            },
            bitmap: cached.bitmap,
        });
        y + draw_h
    } else {
        // 图片不存在或为远端地址时，优雅显示简洁占位标签
        let label = if img.alt.is_empty() {
            format!("[图片: {}]", img.src)
        } else {
            format!("[图片: {}]", img.alt)
        };
        if let Some(fmt) = engine.create_format(
            false,
            13.0,
            DWRITE_FONT_WEIGHT_NORMAL,
            true,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            false,
        ) {
            if let Some(layout) = engine.create_layout(&label, &fmt, avail_w - 20.0, 80.0, false) {
                let mut m = DWRITE_TEXT_METRICS::default();
                unsafe {
                    let _ = layout.GetMetrics(&mut m);
                }
                out.decors.push(DecorItem::FillRoundedRect {
                    rect: D2D_RECT_F {
                        left: x,
                        top: y,
                        right: x + (m.width + 20.0).min(avail_w),
                        bottom: y + m.height + 12.0,
                    },
                    radius: 8.0,
                    color: COL_FLAT,
                });
                out.texts.push(TextRunItem {
                    layout,
                    x: x + 10.0,
                    y: y + 6.0,
                    w: avail_w - 20.0,
                    h: m.height,
                    default_color: COL_TEXT_2,
                    text_block_id: None,
                    top_block_index: 0,
                    utf16_len: 0,
                    links: Vec::new(),
                    inline_bgs: Vec::new(),
                    dim_ranges: Vec::new(),
                    accent_ranges: Vec::new(),
                });
                return y + m.height + 12.0;
            }
        }
        y
    }
}

#[allow(clippy::too_many_arguments)]
fn push_rich_text(
    rt: &ID2D1RenderTarget,
    engine: &TextEngine,
    rt_text: &RichText,
    x: f32,
    y: f32,
    avail_w: f32,
    font_size: f32,
    weight: DWRITE_FONT_WEIGHT,
    line_height_ratio: f32,
    default_color: D2D1_COLOR_F,
    palette: DocPalette,
    top_idx: usize,
    align: DWRITE_TEXT_ALIGNMENT,
    tabular: bool,
    out: &mut LaidOutDoc,
) -> f32 {
    let align = if rt_text.spans.iter().any(|s| s.math_display == Some(true)) {
        DWRITE_TEXT_ALIGNMENT_CENTER
    } else {
        align
    };
    let Some(fmt) = engine.create_format(false, font_size, weight, true, align, false) else {
        return font_size * line_height_ratio;
    };
    let mut formulas = Vec::new();
    let natural_lh = font_size * line_height_ratio;
    let mut baseline = natural_lh * 0.78;
    let mut descent = natural_lh - baseline;
    for span in rt_text
        .spans
        .iter()
        .filter(|s| s.math_display.is_some())
        .take(512)
    {
        let source = crate::state::utf16_slice(&rt_text.text, span.start_u16, span.end_u16);
        let display = span.math_display.unwrap_or(false);
        if let Some(formula) =
            crate::math::rasterize(rt, &source, display, font_size, avail_w, default_color)
        {
            baseline = baseline.max(formula.baseline + 2.0);
            descent = descent.max(formula.height - formula.baseline + 2.0);
            formulas.push((span, formula));
        }
    }
    let lh = baseline + descent;
    unsafe {
        let _ = fmt.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, lh, baseline);
    }
    let Some(layout) = engine.create_layout(&rt_text.text, &fmt, avail_w, 100_000.0, tabular)
    else {
        return lh;
    };

    let mut links = Vec::new();
    let mut inline_bgs = Vec::new();
    let mut dim_ranges = Vec::new();
    let mut accent_ranges = Vec::new();

    for sp in &rt_text.spans {
        if sp.end_u16 <= sp.start_u16 {
            continue;
        }
        let range = DWRITE_TEXT_RANGE {
            startPosition: sp.start_u16 as u32,
            length: (sp.end_u16 - sp.start_u16) as u32,
        };
        unsafe {
            if sp.bold {
                let bw = if palette.is_overlay {
                    DWRITE_FONT_WEIGHT_BOLD
                } else {
                    DWRITE_FONT_WEIGHT_SEMI_BOLD
                };
                let _ = layout.SetFontWeight(bw, range);
            }
            if sp.italic {
                let _ = layout.SetFontStyle(DWRITE_FONT_STYLE_ITALIC, range);
            }
            if sp.strikethrough {
                let _ = layout.SetStrikethrough(true, range);
                dim_ranges.push((sp.start_u16, sp.end_u16));
            }
            if sp.underline {
                let _ = layout.SetUnderline(true, range);
            }
            if sp.code {
                let _ = layout.SetFontFamilyName(PCWSTR(engine.mono_font_w.as_ptr()), range);
                let _ = layout.SetFontSize((font_size * 0.86).max(10.5), range);
                inline_bgs.push(InlineBgRun {
                    start_u16: sp.start_u16,
                    end_u16: sp.end_u16,
                    color: palette.flat_bg,
                    radius: 5.0,
                });
            }
            if sp.mark {
                inline_bgs.push(InlineBgRun {
                    start_u16: sp.start_u16,
                    end_u16: sp.end_u16,
                    color: COL_MARK_BG,
                    radius: 3.0,
                });
            }
            if sp.dim {
                dim_ranges.push((sp.start_u16, sp.end_u16));
            }
            if let Some(ref url) = sp.link_url {
                let _ = layout.SetUnderline(true, range);
                accent_ranges.push((sp.start_u16, sp.end_u16));
                links.push(LinkRange {
                    start_u16: sp.start_u16,
                    end_u16: sp.end_u16,
                    url: url.clone(),
                });
            }
        }
    }

    formulas.retain(|(span, formula)| unsafe {
        layout
            .SetInlineObject(
                &formula.inline_space(),
                DWRITE_TEXT_RANGE {
                    startPosition: span.start_u16 as u32,
                    length: (span.end_u16 - span.start_u16) as u32,
                },
            )
            .is_ok()
    });
    for (span, formula) in formulas {
        let mut px = 0.0;
        let mut py = 0.0;
        let mut hit = DWRITE_HIT_TEST_METRICS::default();
        if unsafe {
            layout.HitTestTextPosition(span.start_u16 as u32, false, &mut px, &mut py, &mut hit)
        }
        .is_ok()
        {
            let top = y + py + baseline - formula.baseline;
            out.decors.push(DecorItem::Image {
                rect: D2D_RECT_F {
                    left: x + px,
                    top,
                    right: x + px + formula.width,
                    bottom: top + formula.height,
                },
                bitmap: formula.bitmap,
            });
        }
    }
    let mut m = DWRITE_TEXT_METRICS::default();
    unsafe {
        let _ = layout.GetMetrics(&mut m);
    }
    let bh = m.height.max(lh);
    out.texts.push(TextRunItem {
        layout,
        x,
        y,
        w: avail_w,
        h: bh,
        default_color,
        text_block_id: rt_text.text_block_id,
        top_block_index: top_idx,
        utf16_len: rt_text.utf16_len,
        links,
        inline_bgs,
        dim_ranges,
        accent_ranges,
    });
    bh
}

/* =========================================================
文档渲染（仅绘制可见视口范围内的元素，万字长文保持极低 CPU）
========================================================= */

pub struct DocRenderExtras<'a> {
    pub marks: &'a [(Mark, Vec<Slice>)],
    pub selection: &'a [Slice],
    pub find_matches: &'a [SearchMatch],
    pub find_current: Option<usize>,
    pub hovered_copy_block: Option<usize>,
    pub copied_block: Option<usize>,
}

#[allow(clippy::too_many_arguments)]
pub fn render_laid_out_doc(
    doc: &LaidOutDoc,
    engine: &TextEngine,
    rt: &ID2D1RenderTarget,
    d2d_factory: &ID2D1Factory,
    stroke_style: Option<&ID2D1StrokeStyle>,
    atlas: &mut ShadowAtlas,
    dpi_scale: f32,
    origin_x: f32,
    origin_y: f32,
    scroll_top: f32,
    viewport_h: f32,
    palette: DocPalette,
    extras: Option<&DocRenderExtras<'_>>,
) {
    let vis_top = scroll_top - 80.0;
    let vis_bottom = scroll_top + viewport_h + 80.0;

    // 1. 装饰背景、表格框线、勾选框、图片
    for d in &doc.decors {
        match d {
            DecorItem::FillRoundedRect {
                rect,
                radius,
                color,
            } => {
                if rect.bottom < vis_top || rect.top > vis_bottom {
                    continue;
                }
                let r = shift_rect(*rect, origin_x, origin_y - scroll_top);
                unsafe {
                    if let Ok(b) = rt.CreateSolidColorBrush(color, None) {
                        if *radius > 0.5 {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT {
                                    rect: r,
                                    radiusX: *radius,
                                    radiusY: *radius,
                                },
                                &b,
                            );
                        } else {
                            rt.FillRectangle(&r, &b);
                        }
                    }
                }
            }
            DecorItem::StrokeRoundedRect {
                rect,
                radius,
                color,
                width,
            } => {
                if rect.bottom < vis_top || rect.top > vis_bottom {
                    continue;
                }
                let r = shift_rect(*rect, origin_x, origin_y - scroll_top);
                unsafe {
                    if let Ok(b) = rt.CreateSolidColorBrush(color, None) {
                        rt.DrawRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: r,
                                radiusX: *radius,
                                radiusY: *radius,
                            },
                            &b,
                            *width,
                            None,
                        );
                    }
                }
            }
            DecorItem::Line {
                x1,
                y1,
                x2,
                y2,
                color,
                width,
            } => {
                let top = y1.min(*y2);
                let bottom = y1.max(*y2);
                if bottom < vis_top || top > vis_bottom {
                    continue;
                }
                unsafe {
                    if let Ok(b) = rt.CreateSolidColorBrush(color, None) {
                        rt.DrawLine(
                            D2D_POINT_2F {
                                X: origin_x + *x1,
                                Y: origin_y + *y1 - scroll_top,
                            },
                            D2D_POINT_2F {
                                X: origin_x + *x2,
                                Y: origin_y + *y2 - scroll_top,
                            },
                            &b,
                            *width,
                            stroke_style,
                        );
                    }
                }
            }
            DecorItem::BulletDot { cx, cy, r, color } => {
                if *cy + *r < vis_top || *cy - *r > vis_bottom {
                    continue;
                }
                unsafe {
                    if let Ok(b) = rt.CreateSolidColorBrush(color, None) {
                        rt.FillEllipse(
                            &D2D1_ELLIPSE {
                                point: D2D_POINT_2F {
                                    X: origin_x + *cx,
                                    Y: origin_y + *cy - scroll_top,
                                },
                                radiusX: *r,
                                radiusY: *r,
                            },
                            &b,
                        );
                    }
                }
            }
            DecorItem::TaskBox { rect, checked } => {
                if rect.bottom < vis_top || rect.top > vis_bottom {
                    continue;
                }
                let r = shift_rect(*rect, origin_x, origin_y - scroll_top);
                let rr = D2D1_ROUNDED_RECT {
                    rect: r,
                    radiusX: 4.0,
                    radiusY: 4.0,
                };
                unsafe {
                    if *checked {
                        if let Ok(b) = rt.CreateSolidColorBrush(&palette.accent, None) {
                            rt.FillRoundedRectangle(&rr, &b);
                        }
                        if let Ok(wb) = rt.CreateSolidColorBrush(
                            &D2D1_COLOR_F {
                                r: 1.0,
                                g: 1.0,
                                b: 1.0,
                                a: 1.0,
                            },
                            None,
                        ) {
                            let wb_base: ID2D1Brush = wb.cast().unwrap();
                            draw_icon(
                                rt,
                                d2d_factory,
                                stroke_style,
                                Icon::Check,
                                (r.left + r.right) * 0.5,
                                (r.top + r.bottom) * 0.5,
                                (r.right - r.left) * 0.85,
                                &wb_base,
                            );
                        }
                    } else if let Ok(b) = rt.CreateSolidColorBrush(&palette.text2, None) {
                        rt.DrawRoundedRectangle(&rr, &b, 1.5, None);
                    }
                }
            }
            DecorItem::Image { rect, bitmap } => {
                if rect.bottom < vis_top || rect.top > vis_bottom {
                    continue;
                }
                let r = shift_rect(*rect, origin_x, origin_y - scroll_top);
                unsafe {
                    rt.DrawBitmap(
                        bitmap,
                        Some(&r),
                        1.0,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        None,
                    );
                }
            }
        }
    }

    // 2. 批注高亮 / 划线 / 注释虚线 / 查找命中 / 多选区背景（在文字下方绘制，保持文字清晰）
    if let Some(ex) = extras {
        let dotted_style = create_dotted_stroke(d2d_factory);
        // 2a. 批注高亮
        for (mark, slices) in ex.marks {
            if !mark.highlight {
                continue;
            }
            for s in slices {
                draw_slice_bg(
                    doc,
                    rt,
                    s.block,
                    s.start,
                    s.end,
                    origin_x,
                    origin_y - scroll_top,
                    vis_top,
                    vis_bottom,
                    COL_INK_HIGHLIGHT,
                );
            }
        }
        // 2b. 查找匹配
        for (mi, m) in ex.find_matches.iter().enumerate() {
            let col = if ex.find_current == Some(mi) {
                COL_ACCENT
            } else {
                COL_FIND_MATCH
            };
            draw_slice_bg(
                doc,
                rt,
                m.text_block_id,
                m.start_u16,
                m.end_u16,
                origin_x,
                origin_y - scroll_top,
                vis_top,
                vis_bottom,
                col,
            );
        }
        // 2c. 选区
        for s in ex.selection {
            draw_slice_bg(
                doc,
                rt,
                s.block,
                s.start,
                s.end,
                origin_x,
                origin_y - scroll_top,
                vis_top,
                vis_bottom,
                COL_SELECTION,
            );
        }
        // 2d. 批注划线与注释下划线
        for (mark, slices) in ex.marks {
            if mark.line {
                for s in slices {
                    draw_slice_underline(
                        doc,
                        rt,
                        s.block,
                        s.start,
                        s.end,
                        origin_x,
                        origin_y - scroll_top,
                        vis_top,
                        vis_bottom,
                        COL_ACCENT,
                        2.0,
                        None,
                    );
                }
            }
            if !mark.note.is_empty() {
                for s in slices {
                    draw_slice_underline(
                        doc,
                        rt,
                        s.block,
                        s.start,
                        s.end,
                        origin_x,
                        origin_y - scroll_top,
                        vis_top,
                        vis_bottom,
                        COL_INK_NOTE,
                        2.0,
                        dotted_style.as_ref(),
                    );
                }
            }
        }
    }

    // 3. 文字块（含行内代码/mark底色、可选透明描边、正文）
    let b_dim = unsafe { rt.CreateSolidColorBrush(&palette.text2, None).ok() };
    let b_accent = unsafe { rt.CreateSolidColorBrush(&palette.accent, None).ok() };
    let b_outline = palette
        .outline
        .and_then(|c| unsafe { rt.CreateSolidColorBrush(&c, None).ok() });

    for item in &doc.texts {
        if item.y + item.h < vis_top || item.y > vis_bottom {
            continue;
        }
        let draw_x = origin_x + item.x;
        let draw_y = origin_y + item.y - scroll_top;

        // 行内代码 / <mark> 底色
        for bg in &item.inline_bgs {
            let rects =
                hit_test_layout_range(&item.layout, bg.start_u16, bg.end_u16, draw_x, draw_y);
            unsafe {
                if let Ok(br) = rt.CreateSolidColorBrush(&bg.color, None) {
                    for mut r in rects {
                        r.left -= 2.5;
                        r.right += 2.5;
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: r,
                                radiusX: bg.radius,
                                radiusY: bg.radius,
                            },
                            &br,
                        );
                    }
                }
            }
        }

        // 先应用静态内联颜色刷（悬浮描边时先清颜色刷再恢复）
        if let Some(ref ob) = b_outline {
            // 清除局部颜色刷以统一绘制纯色 1px 四向描边
            clear_layout_brushes(&item.layout, item.utf16_len);
            for (dx, dy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                unsafe {
                    rt.DrawTextLayout(
                        D2D_POINT_2F {
                            X: draw_x + dx,
                            Y: draw_y + dy,
                        },
                        &item.layout,
                        ob,
                        windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_NONE,
                    );
                }
            }
        }

        apply_layout_brushes(&item.layout, &item.dim_ranges, b_dim.as_ref());
        apply_layout_brushes(&item.layout, &item.accent_ranges, b_accent.as_ref());

        unsafe {
            if let Ok(br) = rt.CreateSolidColorBrush(&item.default_color, None) {
                rt.DrawTextLayout(
                    D2D_POINT_2F {
                        X: draw_x,
                        Y: draw_y,
                    },
                    &item.layout,
                    &br,
                    windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
            }
        }
    }

    // 4. 代码块右上角新拟物复制按钮（仅主窗口）
    if !palette.is_overlay {
        for btn in &doc.code_copies {
            if btn.rect.bottom < vis_top || btn.rect.top > vis_bottom {
                continue;
            }
            let r = shift_rect(btn.rect, origin_x, origin_y - scroll_top);
            let is_copied = extras.and_then(|e| e.copied_block) == Some(btn.block_index);
            let is_hover = extras.and_then(|e| e.hovered_copy_block) == Some(btn.block_index);
            if is_hover || is_copied {
                atlas.draw_rounded(
                    rt,
                    dpi_scale,
                    r,
                    12.0,
                    if is_copied {
                        NeuShadow::InsetSm
                    } else {
                        NeuShadow::RaisedSm
                    },
                    1.0,
                );
                let label = if is_copied { "已复制" } else { "复制" };
                let col = if is_copied { COL_ACCENT } else { COL_TEXT_2 };
                engine.draw_ui_text(
                    rt,
                    label,
                    r,
                    12.0,
                    DWRITE_FONT_WEIGHT_MEDIUM,
                    col,
                    false,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    true,
                    false,
                );
            }
        }
    }
}

fn shift_rect(r: D2D_RECT_F, dx: f32, dy: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: r.left + dx,
        top: r.top + dy,
        right: r.right + dx,
        bottom: r.bottom + dy,
    }
}

fn hit_test_layout_range(
    layout: &IDWriteTextLayout,
    start_u16: usize,
    end_u16: usize,
    ox: f32,
    oy: f32,
) -> Vec<D2D_RECT_F> {
    let mut out = Vec::new();
    if end_u16 <= start_u16 {
        return out;
    }
    let len = (end_u16 - start_u16) as u32;
    let mut count = 0u32;
    unsafe {
        let _ = layout.HitTestTextRange(start_u16 as u32, len, ox, oy, None, &mut count);
        if count == 0 {
            return out;
        }
        let mut buf = vec![DWRITE_HIT_TEST_METRICS::default(); count as usize];
        if layout
            .HitTestTextRange(start_u16 as u32, len, ox, oy, Some(&mut buf), &mut count)
            .is_ok()
        {
            for m in buf.into_iter().take(count as usize) {
                if m.width > 0.2 && m.height > 0.2 {
                    out.push(D2D_RECT_F {
                        left: m.left,
                        top: m.top,
                        right: m.left + m.width,
                        bottom: m.top + m.height,
                    });
                }
            }
        }
    }
    out
}

fn apply_layout_brushes(
    layout: &IDWriteTextLayout,
    ranges: &[(usize, usize)],
    brush: Option<&ID2D1SolidColorBrush>,
) {
    let Some(br) = brush else {
        return;
    };
    let unk: windows::core::IUnknown = match br.cast() {
        Ok(u) => u,
        Err(_) => return,
    };
    for &(s, e) in ranges {
        if e > s {
            unsafe {
                let _ = layout.SetDrawingEffect(
                    &unk,
                    DWRITE_TEXT_RANGE {
                        startPosition: s as u32,
                        length: (e - s) as u32,
                    },
                );
            }
        }
    }
}

fn clear_layout_brushes(layout: &IDWriteTextLayout, utf16_len: usize) {
    if utf16_len == 0 {
        return;
    }
    unsafe {
        let _ = layout.SetDrawingEffect(
            None,
            DWRITE_TEXT_RANGE {
                startPosition: 0,
                length: utf16_len as u32,
            },
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_slice_bg(
    doc: &LaidOutDoc,
    rt: &ID2D1RenderTarget,
    tb_id: usize,
    start: usize,
    end: usize,
    ox: f32,
    oy: f32,
    vis_top: f32,
    vis_bottom: f32,
    color: D2D1_COLOR_F,
) {
    let rects = doc.text_range_rects(tb_id, start, end);
    if rects.is_empty() {
        return;
    }
    unsafe {
        if let Ok(br) = rt.CreateSolidColorBrush(&color, None) {
            for r in rects {
                if r.bottom < vis_top || r.top > vis_bottom {
                    continue;
                }
                let sr = shift_rect(r, ox, oy);
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: sr,
                        radiusX: 3.0,
                        radiusY: 3.0,
                    },
                    &br,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_slice_underline(
    doc: &LaidOutDoc,
    rt: &ID2D1RenderTarget,
    tb_id: usize,
    start: usize,
    end: usize,
    ox: f32,
    oy: f32,
    vis_top: f32,
    vis_bottom: f32,
    color: D2D1_COLOR_F,
    width: f32,
    style: Option<&ID2D1StrokeStyle>,
) {
    let rects = doc.text_range_rects(tb_id, start, end);
    if rects.is_empty() {
        return;
    }
    unsafe {
        if let Ok(br) = rt.CreateSolidColorBrush(&color, None) {
            for r in rects {
                if r.bottom < vis_top || r.top > vis_bottom {
                    continue;
                }
                let y = oy + r.bottom - 1.5;
                rt.DrawLine(
                    D2D_POINT_2F {
                        X: ox + r.left,
                        Y: y,
                    },
                    D2D_POINT_2F {
                        X: ox + r.right,
                        Y: y,
                    },
                    &br,
                    width,
                    style,
                );
            }
        }
    }
}

fn create_dotted_stroke(factory: &ID2D1Factory) -> Option<ID2D1StrokeStyle> {
    let props = D2D1_STROKE_STYLE_PROPERTIES {
        startCap: D2D1_CAP_STYLE_ROUND,
        endCap: D2D1_CAP_STYLE_ROUND,
        dashCap: D2D1_CAP_STYLE_ROUND,
        lineJoin: D2D1_LINE_JOIN_ROUND,
        dashStyle: D2D1_DASH_STYLE_DOT,
        ..Default::default()
    };
    unsafe { factory.CreateStrokeStyle(&props, None).ok() }
}

/// 辅助：抑制未使用导入警告
#[allow(dead_code)]
fn _unused_markers() -> (D2D_SIZE_F, f32) {
    let _ = (
        D2D1_FIGURE_BEGIN_FILLED,
        D2D1_FIGURE_END_CLOSED,
        COL_BG,
        R_BTN,
    );
    (D2D_SIZE_F::default(), 0.0)
}
