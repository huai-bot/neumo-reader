use std::collections::HashMap;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap, ID2D1RenderTarget, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES,
    D2D1_ELLIPSE, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows_numerics::Vector2 as D2D_POINT_2F;

/* =========================================================
拟物阅读 · Soft UI（新拟物）精确色彩与几何变量
========================================================= */

#[inline]
pub const fn rgb(r: u8, g: u8, b: u8) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a: 1.0,
    }
}

#[inline]
pub const fn rgba(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a,
    }
}

#[inline]
pub fn lerp_color(a: D2D1_COLOR_F, b: D2D1_COLOR_F, t: f32) -> D2D1_COLOR_F {
    let t = t.clamp(0.0, 1.0);
    D2D1_COLOR_F {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: a.a + (b.a - a.a) * t,
    }
}

/// 底色：暖米白 #F2E8E0，卡片、按钮与背景同色，只靠阴影成形
pub const COL_BG: D2D1_COLOR_F = rgb(0xF2, 0xE8, 0xE0);
/// 左上亮阴影 #FFFFFF
pub const COL_LIGHT: D2D1_COLOR_F = rgb(0xFF, 0xFF, 0xFF);
/// 右下暗阴影 #D6C8BD
pub const COL_DARK: D2D1_COLOR_F = rgb(0xD6, 0xC8, 0xBD);
/// 强调色：钴蓝 #2F4BD0（只给按下、开启、当前项与关键数据）
pub const COL_ACCENT: D2D1_COLOR_F = rgb(0x2F, 0x4B, 0xD0);
pub const COL_ACCENT_GLOW: D2D1_COLOR_F = rgba(0x2F, 0x4B, 0xD0, 0.45);
pub const COL_ACCENT_RING: D2D1_COLOR_F = rgba(0x2F, 0x4B, 0xD0, 0.14);
/// 告警色：朱橙 #E2552D（少量用于告警与危险悬停）
pub const COL_WARN: D2D1_COLOR_F = rgb(0xE2, 0x55, 0x2D);
pub const COL_WARN_GLOW: D2D1_COLOR_F = rgba(0xE2, 0x55, 0x2D, 0.45);
pub const COL_WARN_RING: D2D1_COLOR_F = rgba(0xE2, 0x55, 0x2D, 0.14);
/// 主文字 #23201D
pub const COL_TEXT: D2D1_COLOR_F = rgb(0x23, 0x20, 0x1D);
/// 次文字 #6E655E（不浅于 #6E655E）
pub const COL_TEXT_2: D2D1_COLOR_F = rgb(0x6E, 0x65, 0x5E);
/// 细分割线 #DCCFC4
pub const COL_HAIRLINE: D2D1_COLOR_F = rgb(0xDC, 0xCF, 0xC4);
/// 平整底色（代码块、表格表头、提示块） #EBE0D6
pub const COL_FLAT: D2D1_COLOR_F = rgb(0xEB, 0xE0, 0xD6);
/// 表格偶行微底色
pub const COL_TABLE_EVEN: D2D1_COLOR_F = rgba(0xEB, 0xE0, 0xD6, 0.45);
/// 滚动条悬停色
pub const COL_SCROLL_HOVER: D2D1_COLOR_F = rgb(0xC8, 0xB8, 0xAB);

/// 查找与批注色（与 annotations.css / neu.css 完全一致）
pub const COL_FIND_MATCH: D2D1_COLOR_F = rgb(0xD6, 0xD7, 0xEE);
pub const COL_SELECTION: D2D1_COLOR_F = rgb(0xC9, 0xCE, 0xEF);
pub const COL_INK_HIGHLIGHT: D2D1_COLOR_F = rgb(0xF2, 0xD7, 0x94);
pub const COL_INK_NOTE: D2D1_COLOR_F = rgb(0x8A, 0x58, 0x26);
pub const COL_MARK_BG: D2D1_COLOR_F = rgba(0xE2, 0x55, 0x2D, 0.16);

/// 悬浮层低不透明度高对比文字色（叠在游戏画面上）
pub const PEEK_TEXT_TRANS: D2D1_COLOR_F = rgb(0xF7, 0xF5, 0xF2);
pub const PEEK_TEXT2_TRANS: D2D1_COLOR_F = rgb(0xE4, 0xDE, 0xD8);
pub const PEEK_ACCENT_TRANS: D2D1_COLOR_F = rgb(0x9A, 0xAF, 0xFF);
pub const PEEK_WARN_TRANS: D2D1_COLOR_F = rgb(0xFF, 0xAD, 0x92);
pub const PEEK_OUTLINE_DARK: D2D1_COLOR_F = rgba(15, 18, 22, 0.95);
pub const PEEK_OUTLINE_LIGHT: D2D1_COLOR_F = rgba(242, 232, 224, 0.95);

/// 圆角规范：卡片 24px，按键 16px，旋钮与指示灯为正圆
pub const R_CARD: f32 = 24.0;
pub const R_BTN: f32 = 16.0;
pub const R_SEG: f32 = 21.0;

/* =========================================================
真实高斯卷积双向拟物阴影（凸起 + 凹陷）与九宫格 GPU 缓存
========================================================= */

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NeuShadow {
    /// 凸起：-6px -6px 14px #FFFFFF, 6px 6px 14px #D6C8BD
    Raised,
    /// 悬停凸起：-7px -7px 16px #FFFFFF, 7px 7px 16px #D6C8BD
    RaisedHover,
    /// 轻凸起：-3px -3px 7px #FFFFFF, 3px 3px 7px #D6C8BD
    RaisedSm,
    /// 凹陷：inset 4px 4px 10px #D6C8BD, inset -4px -4px 10px #FFFFFF
    Inset,
    /// 轻凹陷：inset 2px 2px 5px #D6C8BD, inset -2px -2px 5px #FFFFFF
    InsetSm,
}

impl NeuShadow {
    /// 返回 (is_inset, offset_px, blur_px)
    pub fn spec(self) -> (bool, f32, f32) {
        match self {
            NeuShadow::Raised => (false, 6.0, 14.0),
            NeuShadow::RaisedHover => (false, 7.0, 16.0),
            NeuShadow::RaisedSm => (false, 3.0, 7.0),
            NeuShadow::Inset => (true, 4.0, 10.0),
            NeuShadow::InsetSm => (true, 2.0, 5.0),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct NineSliceKey {
    shadow: NeuShadow,
    radius_q: u32, // radius * 4 四舍五入
    dpi_q: u32,    // dpi_scale * 100 四舍五入
    short_w: u16,  // zero keeps the stretchable template on this axis
    short_h: u16,
}

#[derive(Clone)]
struct NineSliceEntry {
    bitmap: ID2D1Bitmap,
    /// 外扩边距（逻辑像素，外阴影需要向外留出 blur + offset 空间，内阴影为 1px 抗锯齿余量）
    x: ShadowAxis,
    y: ShadowAxis,
}

#[derive(Clone, Copy)]
struct ShadowAxis {
    pad: f32,
    corner: f32,
    extent: f32,
}

impl ShadowAxis {
    fn slices(self, start: f32, end: f32) -> ([f32; 4], [f32; 4]) {
        let low = start - self.pad;
        let high = end + self.pad;
        if self.corner == 0.0 {
            // Draw an exact-size patch as one span; do not squeeze oversized corners.
            ([low, low, high, high], [0.0, 0.0, self.extent, self.extent])
        } else {
            (
                [low, low + self.corner, high - self.corner, high],
                [0.0, self.corner, self.extent - self.corner, self.extent],
            )
        }
    }
}

fn shadow_body_limit(radius: f32, shadow: NeuShadow) -> f32 {
    let (_, offset, blur) = shadow.spec();
    2.0 * (radius + offset + blur * 1.55 + 2.0).ceil() + 16.0
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct DiscKey {
    shadow: NeuShadow,
    diameter_q: u32, // 直径 * 4
    dpi_q: u32,
}

#[derive(Clone)]
struct DiscEntry {
    bitmap: ID2D1Bitmap,
    pad_dip: f32,
    tex_dip: f32,
}

pub struct ShadowAtlas {
    nine_slices: HashMap<NineSliceKey, NineSliceEntry>,
    discs: HashMap<DiscKey, DiscEntry>,
}

impl Default for ShadowAtlas {
    fn default() -> Self {
        Self {
            nine_slices: HashMap::new(),
            discs: HashMap::new(),
        }
    }
}

impl ShadowAtlas {
    pub fn clear(&mut self) {
        self.nine_slices.clear();
        self.discs.clear();
    }

    /// 绘制任意尺寸圆角新拟物块（自动使用九宫格 GPU 贴图；小尺寸时安全等比拼接）
    pub fn draw_rounded(
        &mut self,
        rt: &ID2D1RenderTarget,
        dpi_scale: f32,
        rect: D2D_RECT_F,
        radius: f32,
        shadow: NeuShadow,
        opacity: f32,
    ) {
        let w = rect.right - rect.left;
        let h = rect.bottom - rect.top;
        if w <= 0.5 || h <= 0.5 || opacity <= 0.001 {
            return;
        }
        let clamped_r = radius.min(w * 0.5).min(h * 0.5);
        // 若接近正圆且较小，直接走精确正圆缓存，保证圆球/小圆钮弧度完美
        if (w - h).abs() < 0.6 && (clamped_r - w * 0.5).abs() < 0.6 && w <= 140.0 {
            self.draw_disc(
                rt,
                dpi_scale,
                (rect.left + rect.right) * 0.5,
                (rect.top + rect.bottom) * 0.5,
                w,
                shadow,
                opacity,
            );
            return;
        }

        let limit = shadow_body_limit(clamped_r, shadow);
        let short = |v: f32| {
            if v < limit {
                v.round().max(1.0) as u16
            } else {
                0
            }
        };
        let key = NineSliceKey {
            shadow,
            radius_q: (clamped_r * 4.0).round() as u32,
            dpi_q: (dpi_scale * 100.0).round() as u32,
            short_w: short(w),
            short_h: short(h),
        };
        if !self.nine_slices.contains_key(&key) {
            let Some(entry) = build_nine_slice(rt, dpi_scale, key) else {
                return;
            };
            // Keep a hard cap across window resizes and button press animations.
            if self.nine_slices.len() >= 96 {
                if let Some(old) = self.nine_slices.keys().next().copied() {
                    self.nine_slices.remove(&old);
                }
            }
            self.nine_slices.insert(key, entry);
        }
        let entry = &self.nine_slices[&key];
        let (xs_dst, xs_src) = entry.x.slices(rect.left, rect.right);
        let (ys_dst, ys_src) = entry.y.slices(rect.top, rect.bottom);

        for iy in 0..3 {
            let dy0 = ys_dst[iy];
            let dy1 = ys_dst[iy + 1];
            let sy0 = ys_src[iy];
            let sy1 = ys_src[iy + 1];
            if dy1 <= dy0 + 0.01 || sy1 <= sy0 + 0.01 {
                continue;
            }
            for ix in 0..3 {
                let dx0 = xs_dst[ix];
                let dx1 = xs_dst[ix + 1];
                let sx0 = xs_src[ix];
                let sx1 = xs_src[ix + 1];
                if dx1 <= dx0 + 0.01 || sx1 <= sx0 + 0.01 {
                    continue;
                }
                let d_rect = D2D_RECT_F {
                    left: dx0,
                    top: dy0,
                    right: dx1,
                    bottom: dy1,
                };
                let s_rect = D2D_RECT_F {
                    left: sx0,
                    top: sy0,
                    right: sx1,
                    bottom: sy1,
                };
                unsafe {
                    rt.DrawBitmap(
                        &entry.bitmap,
                        Some(&d_rect),
                        opacity,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        Some(&s_rect),
                    );
                }
            }
        }
    }

    /// 绘制正圆新拟物实体（用于旋钮、正圆按键、开关圆珠、指示灯底座）
    pub fn draw_disc(
        &mut self,
        rt: &ID2D1RenderTarget,
        dpi_scale: f32,
        cx: f32,
        cy: f32,
        diameter: f32,
        shadow: NeuShadow,
        opacity: f32,
    ) {
        if diameter <= 0.5 || opacity <= 0.001 {
            return;
        }
        let key = DiscKey {
            shadow,
            diameter_q: (diameter * 4.0).round() as u32,
            dpi_q: (dpi_scale * 100.0).round() as u32,
        };
        if !self.discs.contains_key(&key) {
            if let Some(entry) = build_disc(rt, dpi_scale, diameter, shadow) {
                self.discs.insert(key, entry);
            } else {
                return;
            }
        }
        let entry = &self.discs[&key];
        let half = diameter * 0.5 + entry.pad_dip;
        let dst = D2D_RECT_F {
            left: cx - half,
            top: cy - half,
            right: cx + half,
            bottom: cy + half,
        };
        let src = D2D_RECT_F {
            left: 0.0,
            top: 0.0,
            right: entry.tex_dip,
            bottom: entry.tex_dip,
        };
        unsafe {
            rt.DrawBitmap(
                &entry.bitmap,
                Some(&dst),
                opacity,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                Some(&src),
            );
        }
    }
}

/// 4x4 超采样圆角矩形覆盖率 [0.0, 1.0]
fn rounded_rect_coverage(px: f32, py: f32, hx: f32, hy: f32, r: f32) -> f32 {
    let mut inside = 0u32;
    let r_clamped = r.min(hx).min(hy).max(0.0);
    let ix = hx - r_clamped;
    let iy = hy - r_clamped;
    for sy in 0..4 {
        let y = py + (sy as f32 + 0.5) * 0.25 - 0.5;
        let qy = (y.abs() - iy).max(0.0);
        for sx in 0..4 {
            let x = px + (sx as f32 + 0.5) * 0.25 - 0.5;
            let qx = (x.abs() - ix).max(0.0);
            let dist =
                (qx * qx + qy * qy).sqrt() + (x.abs() - ix).max(y.abs() - iy).min(0.0) - r_clamped;
            if dist <= 0.0 {
                inside += 1;
            }
        }
    }
    inside as f32 / 16.0
}

/// 精确可分离二维高斯模糊
fn gaussian_blur_2d(src: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    if sigma <= 0.2 {
        return src.to_vec();
    }
    let radius = (sigma * 3.0).ceil() as isize;
    let mut kernel = Vec::with_capacity((radius * 2 + 1) as usize);
    let mut sum = 0.0f32;
    let inv_2s2 = 1.0 / (2.0 * sigma * sigma);
    for k in -radius..=radius {
        let w_k = (-(k as f32 * k as f32) * inv_2s2).exp();
        kernel.push(w_k);
        sum += w_k;
    }
    for v in &mut kernel {
        *v /= sum;
    }

    let mut tmp = vec![0.0f32; w * h];
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let mut acc = 0.0f32;
            for (ki, k) in (-radius..=radius).enumerate() {
                let sx = (x as isize + k).clamp(0, w as isize - 1) as usize;
                acc += src[row + sx] * kernel[ki];
            }
            tmp[row + x] = acc;
        }
    }

    let mut out = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0.0f32;
            for (ki, k) in (-radius..=radius).enumerate() {
                let sy = (y as isize + k).clamp(0, h as isize - 1) as usize;
                acc += tmp[sy * w + x] * kernel[ki];
            }
            out[y * w + x] = acc;
        }
    }
    out
}

/// 标准 Porter-Duff Source-Over 预乘合成：(src_rgb, src_a) 叠在预乘 dst 之上
#[inline]
fn blend_over(dst: &mut [f32; 4], sr: f32, sg: f32, sb: f32, sa: f32) {
    let sa = sa.clamp(0.0, 1.0);
    let inv = 1.0 - sa;
    dst[0] = sr * sa + dst[0] * inv;
    dst[1] = sg * sa + dst[1] * inv;
    dst[2] = sb * sa + dst[2] * inv;
    dst[3] = sa + dst[3] * inv;
}

fn rasterize_neumo_patch(
    w_px: usize,
    h_px: usize,
    half_box_w: f32,
    half_box_h: f32,
    radius_px: f32,
    is_inset: bool,
    offset_px: f32,
    blur_px: f32,
) -> Vec<u8> {
    let cx = w_px as f32 * 0.5;
    let cy = h_px as f32 * 0.5;
    let mut mask = vec![0.0f32; w_px * h_px];
    for y in 0..h_px {
        let py = (y as f32 + 0.5) - cy;
        for x in 0..w_px {
            let px = (x as f32 + 0.5) - cx;
            mask[y * w_px + x] = rounded_rect_coverage(px, py, half_box_w, half_box_h, radius_px);
        }
    }

    // CSS box-shadow 中 blur-radius 对应高斯标准差 sigma = blur / 2
    let sigma = (blur_px * 0.5).max(0.5);
    let blurred = gaussian_blur_2d(&mask, w_px, h_px, sigma);

    let sample_bilinear = |fx: f32, fy: f32| -> f32 {
        let gx = fx - 0.5;
        let gy = fy - 0.5;
        let x0 = gx.floor() as isize;
        let y0 = gy.floor() as isize;
        let tx = gx - x0 as f32;
        let ty = gy - y0 as f32;
        let at = |ix: isize, iy: isize| -> f32 {
            if ix < 0 || iy < 0 || ix >= w_px as isize || iy >= h_px as isize {
                0.0
            } else {
                blurred[iy as usize * w_px + ix as usize]
            }
        };
        let v00 = at(x0, y0);
        let v10 = at(x0 + 1, y0);
        let v01 = at(x0, y0 + 1);
        let v11 = at(x0 + 1, y0 + 1);
        let a = v00 + (v10 - v00) * tx;
        let b = v01 + (v11 - v01) * tx;
        a + (b - a) * ty
    };

    let mut pixels = vec![0u8; w_px * h_px * 4];
    for y in 0..h_px {
        let fy = y as f32 + 0.5;
        for x in 0..w_px {
            let fx = x as f32 + 0.5;
            let cov = mask[y * w_px + x];
            let mut acc = [0.0f32; 4]; // premultiplied R, G, B, A

            if !is_inset {
                // 凸起：左上亮阴影 (-d, -d) #FFFFFF + 右下暗阴影 (+d, +d) #D6C8BD + 暖米白本体 #F2E8E0
                let a_light = sample_bilinear(fx + offset_px, fy + offset_px);
                let a_dark = sample_bilinear(fx - offset_px, fy - offset_px);
                blend_over(&mut acc, COL_LIGHT.r, COL_LIGHT.g, COL_LIGHT.b, a_light);
                blend_over(&mut acc, COL_DARK.r, COL_DARK.g, COL_DARK.b, a_dark);
                blend_over(&mut acc, COL_BG.r, COL_BG.g, COL_BG.b, cov);
            } else if cov > 0.0001 {
                // 凹陷：本体 #F2E8E0 + 左上内暗影 (inset +d +d) #D6C8BD + 右下内亮光 (inset -d -d) #FFFFFF
                acc = [COL_BG.r, COL_BG.g, COL_BG.b, 1.0];
                let a_dark_in =
                    (1.0 - sample_bilinear(fx - offset_px, fy - offset_px)).clamp(0.0, 1.0);
                let a_light_in =
                    (1.0 - sample_bilinear(fx + offset_px, fy + offset_px)).clamp(0.0, 1.0);
                blend_over(&mut acc, COL_DARK.r, COL_DARK.g, COL_DARK.b, a_dark_in);
                blend_over(&mut acc, COL_LIGHT.r, COL_LIGHT.g, COL_LIGHT.b, a_light_in);
                // 严格裁剪在圆角内部并保留抗锯齿边缘
                acc[0] *= cov;
                acc[1] *= cov;
                acc[2] *= cov;
                acc[3] *= cov;
            }

            let idx = (y * w_px + x) * 4;
            pixels[idx] = (acc[2].clamp(0.0, 1.0) * 255.0 + 0.5) as u8; // B
            pixels[idx + 1] = (acc[1].clamp(0.0, 1.0) * 255.0 + 0.5) as u8; // G
            pixels[idx + 2] = (acc[0].clamp(0.0, 1.0) * 255.0 + 0.5) as u8; // R
            pixels[idx + 3] = (acc[3].clamp(0.0, 1.0) * 255.0 + 0.5) as u8; // A
        }
    }
    pixels
}

fn upload_d2d_bitmap(
    rt: &ID2D1RenderTarget,
    w_px: u32,
    h_px: u32,
    dpi_scale: f32,
    pixels: &[u8],
) -> Option<ID2D1Bitmap> {
    let props = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0 * dpi_scale,
        dpiY: 96.0 * dpi_scale,
    };
    unsafe {
        rt.CreateBitmap(
            D2D_SIZE_U {
                width: w_px,
                height: h_px,
            },
            Some(pixels.as_ptr() as *const _),
            w_px * 4,
            &props,
        )
        .ok()
    }
}

fn build_nine_slice(
    rt: &ID2D1RenderTarget,
    dpi_scale: f32,
    key: NineSliceKey,
) -> Option<NineSliceEntry> {
    let radius = key.radius_q as f32 / 4.0;
    let (is_inset, offset, blur) = key.shadow.spec();
    let padding = if is_inset {
        2.0
    } else {
        (offset + blur * 1.65 + 2.0).ceil()
    };
    let stretch_body = shadow_body_limit(radius, key.shadow);
    let axis = |short: u16| {
        let body = if short == 0 {
            stretch_body
        } else {
            short as f32
        };
        let pixels = ((body + 2.0 * padding) * dpi_scale).ceil() as usize;
        let extent = pixels as f32 / dpi_scale;
        let pad = (extent - body) * 0.5;
        let corner = if short == 0 {
            pad + (body - 16.0) * 0.5
        } else {
            0.0
        };
        (
            body * 0.5 * dpi_scale,
            pixels,
            ShadowAxis {
                pad,
                corner,
                extent,
            },
        )
    };
    let (half_w, width, x) = axis(key.short_w);
    let (half_h, height, y) = axis(key.short_h);
    let pixels = rasterize_neumo_patch(
        width,
        height,
        half_w,
        half_h,
        radius * dpi_scale,
        is_inset,
        offset * dpi_scale,
        blur * dpi_scale,
    );
    let bitmap = upload_d2d_bitmap(rt, width as u32, height as u32, dpi_scale, &pixels)?;
    Some(NineSliceEntry { bitmap, x, y })
}

fn build_disc(
    rt: &ID2D1RenderTarget,
    dpi_scale: f32,
    diameter_dip: f32,
    shadow: NeuShadow,
) -> Option<DiscEntry> {
    let (is_inset, off_dip, blur_dip) = shadow.spec();
    let pad_dip = if is_inset {
        2.0
    } else {
        (off_dip + blur_dip * 1.65 + 2.0).ceil()
    };
    let tex_dip = diameter_dip + pad_dip * 2.0;
    let tex_px = ((tex_dip * dpi_scale).round() as usize).max(8);
    let actual_tex_dip = tex_px as f32 / dpi_scale;
    let half_px = (diameter_dip * 0.5) * dpi_scale;
    let offset_px = off_dip * dpi_scale;
    let blur_px = blur_dip * dpi_scale;

    let pixels = rasterize_neumo_patch(
        tex_px, tex_px, half_px, half_px, half_px, is_inset, offset_px, blur_px,
    );
    let bitmap = upload_d2d_bitmap(rt, tex_px as u32, tex_px as u32, dpi_scale, &pixels)?;
    let actual_pad_dip = (actual_tex_dip - diameter_dip) * 0.5;
    Some(DiscEntry {
        bitmap,
        pad_dip: actual_pad_dip,
        tex_dip: actual_tex_dip,
    })
}

/* =========================================================
通用绘图辅助：发光指示灯、平整边框矩形、滚动条
========================================================= */

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LampState {
    Off,
    On,
    Warn,
}

pub fn draw_lamp(
    atlas: &mut ShadowAtlas,
    rt: &ID2D1RenderTarget,
    dpi_scale: f32,
    cx: f32,
    cy: f32,
    state: LampState,
    pop_scale: f32,
) {
    match state {
        LampState::Off => {
            atlas.draw_disc(rt, dpi_scale, cx, cy, 9.0, NeuShadow::InsetSm, 1.0);
        }
        LampState::On | LampState::Warn => {
            let (col, ring, glow) = if state == LampState::On {
                (COL_ACCENT, COL_ACCENT_RING, COL_ACCENT_GLOW)
            } else {
                (COL_WARN, COL_WARN_RING, COL_WARN_GLOW)
            };
            let s = pop_scale.max(0.2);
            let r = 4.5 * s;
            unsafe {
                // 柔和光晕环 + 实体圆灯
                if let Ok(b_glow) = rt
                    .CreateSolidColorBrush(&rgba(col.r as u8, col.g as u8, col.b as u8, 0.0), None)
                {
                    b_glow.SetColor(&D2D1_COLOR_F {
                        a: glow.a * 0.35,
                        ..col
                    });
                    rt.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F { X: cx, Y: cy },
                            radiusX: r + 4.5,
                            radiusY: r + 4.5,
                        },
                        &b_glow,
                    );
                    b_glow.SetColor(&ring);
                    rt.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F { X: cx, Y: cy },
                            radiusX: r + 3.0,
                            radiusY: r + 3.0,
                        },
                        &b_glow,
                    );
                    b_glow.SetColor(&col);
                    rt.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F { X: cx, Y: cy },
                            radiusX: r,
                            radiusY: r,
                        },
                        &b_glow,
                    );
                }
            }
        }
    }
}

/// 平整滚动条绘制（与正文平整规范一致）
pub fn draw_flat_scrollbar(
    rt: &ID2D1RenderTarget,
    track_rect: D2D_RECT_F,
    scroll_top: f32,
    content_h: f32,
    viewport_h: f32,
    hovered: bool,
    thumb_color_override: Option<D2D1_COLOR_F>,
) -> Option<D2D_RECT_F> {
    if content_h <= viewport_h + 1.0 || viewport_h <= 10.0 {
        return None;
    }
    let track_h = track_rect.bottom - track_rect.top;
    let thumb_h = ((viewport_h / content_h) * track_h).clamp(28.0, track_h);
    let max_scroll = (content_h - viewport_h).max(1.0);
    let ratio = (scroll_top / max_scroll).clamp(0.0, 1.0);
    let thumb_y = track_rect.top + ratio * (track_h - thumb_h);
    let w = track_rect.right - track_rect.left;
    let pad = if w >= 9.0 { 2.5 } else { 1.0 };
    let thumb_rect = D2D_RECT_F {
        left: track_rect.left + pad,
        top: thumb_y + 2.0,
        right: track_rect.right - pad,
        bottom: (thumb_y + thumb_h - 2.0).max(thumb_y + 8.0),
    };
    let col = thumb_color_override.unwrap_or(if hovered { COL_SCROLL_HOVER } else { COL_DARK });
    unsafe {
        if let Ok(brush) = rt.CreateSolidColorBrush(&col, None) {
            let r = (thumb_rect.right - thumb_rect.left) * 0.5;
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: thumb_rect,
                    radiusX: r,
                    radiusY: r,
                },
                &brush,
            );
        }
    }
    Some(thumb_rect)
}
