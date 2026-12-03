//! In-process TeX layout. DirectWrite reserves the inline space and Direct2D paints the ink.
use latex_rust::{Dim, MathFont, MathStyle, PngOptions};
use std::sync::OnceLock;
use windows::Win32::Graphics::{
    Direct2D::{
        Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_SIZE_U},
        ID2D1Bitmap, ID2D1RenderTarget, D2D1_BITMAP_PROPERTIES,
    },
    DirectWrite::{
        IDWriteInlineObject, IDWriteInlineObject_Impl, IDWriteTextRenderer, DWRITE_BREAK_CONDITION,
        DWRITE_BREAK_CONDITION_NEUTRAL, DWRITE_INLINE_OBJECT_METRICS, DWRITE_OVERHANG_METRICS,
    },
    Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
};
use windows_core::{implement, IUnknown, Ref, Result, BOOL};

static FONT: OnceLock<Option<MathFont>> = OnceLock::new();
const SCALE: f32 = 2.0;

pub struct Formula {
    pub bitmap: ID2D1Bitmap,
    pub width: f32,
    pub height: f32,
    pub baseline: f32,
}

fn value(dim: &Dim) -> f32 {
    f32::from_bits(dim.to_ieee32_bits())
}

pub fn rasterize(
    rt: &ID2D1RenderTarget,
    source: &str,
    display: bool,
    em: f32,
    avail: f32,
    color: D2D1_COLOR_F,
) -> Option<Formula> {
    if source.is_empty() || source.len() > 4096 {
        return None;
    }
    let font = FONT
        .get_or_init(|| MathFont::stix_two_math().ok())
        .as_ref()?;
    let tree = latex_rust::parse(source).ok()?;
    let style = if display {
        MathStyle::Display
    } else {
        MathStyle::Text
    };
    let layout = latex_rust::layout_with_max_depth(&tree, font, style, 48).ok()?;
    let width = value(&layout.width);
    let above = value(&layout.height);
    let total = above + value(&layout.depth);
    if !width.is_finite()
        || !total.is_finite()
        || width <= 0.0
        || total <= 0.0
        || width > 4000.0
        || total > 1000.0
    {
        return None;
    }
    let em = em.min(avail.max(20.0) / width).min(400.0 / total);
    if em < 2.0 {
        return None;
    }
    let options = PngOptions {
        font_size_pt: Dim::ratio((em * 750.0).round() as i64, 1000),
        dpi: Dim::from_i64(192),
        color: latex_rust::Color::rgb(
            (color.r * 255.0).round() as u8,
            (color.g * 255.0).round() as u8,
            (color.b * 255.0).round() as u8,
        ),
        display,
        ..PngOptions::default()
    };
    let bytes = latex_rust::render_png(&layout, font, &options).ok()?;
    let mut pixmap = tiny_skia::Pixmap::decode_png(&bytes).ok()?;
    let (w, h) = (pixmap.width(), pixmap.height());
    for pixel in pixmap.data_mut().chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    let props = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0 * SCALE,
        dpiY: 96.0 * SCALE,
    };
    let bitmap = unsafe {
        rt.CreateBitmap(
            D2D_SIZE_U {
                width: w,
                height: h,
            },
            Some(pixmap.data().as_ptr().cast()),
            w * 4,
            &props,
        )
        .ok()?
    };
    Some(Formula {
        bitmap,
        width: w as f32 / SCALE,
        height: h as f32 / SCALE,
        baseline: (above * em).clamp(0.0, h as f32 / SCALE),
    })
}

#[implement(IDWriteInlineObject)]
struct FormulaSpace(DWRITE_INLINE_OBJECT_METRICS);
impl IDWriteInlineObject_Impl for FormulaSpace_Impl {
    fn Draw(
        &self,
        _: *const std::ffi::c_void,
        _: Ref<'_, IDWriteTextRenderer>,
        _: f32,
        _: f32,
        _: BOOL,
        _: BOOL,
        _: Ref<'_, IUnknown>,
    ) -> Result<()> {
        Ok(())
    }
    fn GetMetrics(&self) -> Result<DWRITE_INLINE_OBJECT_METRICS> {
        Ok(self.0)
    }
    fn GetOverhangMetrics(&self) -> Result<DWRITE_OVERHANG_METRICS> {
        Ok(DWRITE_OVERHANG_METRICS::default())
    }
    fn GetBreakConditions(
        &self,
        before: *mut DWRITE_BREAK_CONDITION,
        after: *mut DWRITE_BREAK_CONDITION,
    ) -> Result<()> {
        unsafe {
            if !before.is_null() {
                *before = DWRITE_BREAK_CONDITION_NEUTRAL;
            }
            if !after.is_null() {
                *after = DWRITE_BREAK_CONDITION_NEUTRAL;
            }
        }
        Ok(())
    }
}

impl Formula {
    pub fn inline_space(&self) -> IDWriteInlineObject {
        FormulaSpace(DWRITE_INLINE_OBJECT_METRICS {
            width: self.width + 1.0,
            height: self.height,
            baseline: self.baseline,
            supportsSideways: false.into(),
        })
        .into()
    }
}
