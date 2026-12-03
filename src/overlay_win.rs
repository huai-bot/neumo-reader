use std::cell::RefCell;
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Factory, ID2D1RenderTarget, ID2D1StrokeStyle, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, AC_SRC_ALPHA,
    AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC,
};
use windows::Win32::Graphics::Imaging::{
    GUID_WICPixelFormat32bppPBGRA, IWICBitmap, WICBitmapCacheOnDemand, WICBitmapLockRead, WICRect,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, GetWindowRect, LoadCursorW,
    PostMessageW, RegisterClassExW, SendMessageW, SetWindowLongPtrW, UpdateLayeredWindow,
    CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HTBOTTOMRIGHT, HTCAPTION, IDC_ARROW, IDC_SIZEALL,
    IDC_SIZENWSE, ULW_ALPHA, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_MOUSEWHEEL, WM_MOVE,
    WM_NCLBUTTONDOWN, WM_SETCURSOR, WM_SIZE, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows_numerics::Vector2 as D2D_POINT_2F;

use crate::anim::{anim_id, Animator, SpringPreset};
use crate::layout::{
    build_layout, render_laid_out_doc, DocPalette, ImageCache, LaidOutDoc, TextEngine,
};
use crate::markdown::{build_cards, card_for_anchor, CardSpec, ParsedDoc};
use crate::platform::{
    apply_overlay_blur, apply_window_round_corners, hide_window, is_rect_on_any_monitor,
    primary_work_area, set_overlay_interactive, show_overlay_no_activate, to_wide,
    OVERLAY_CLASS_NAME,
};
use crate::state::{
    dirname, effective_hotkeys, format_hotkey, format_pair, Anchor, CardSplit, DocKind,
    HotkeyAction, OverlayBounds, PeekView, Settings,
};
use crate::theme::{
    draw_flat_scrollbar, rgba, ShadowAtlas, COL_ACCENT, COL_ACCENT_GLOW, COL_DARK, COL_TEXT,
    COL_TEXT_2, PEEK_ACCENT_TRANS, PEEK_OUTLINE_DARK, PEEK_OUTLINE_LIGHT, PEEK_TEXT2_TRANS,
    PEEK_TEXT_TRANS,
};

/// 悬浮层通知主窗口的自定义消息
pub const WM_APP_OVERLAY_SYNC: u32 = 0x8003;
pub const OVERLAY_EVT_WHEEL: usize = 1;
pub const OVERLAY_EVT_BOUNDS: usize = 2;

/// 按住小于 250ms 视为轻按切换固定
const TAP_MS: u64 = 250;
/// 按住偷看超过 1000ms 且未手动翻页，松开自动推进下一步
const READ_MS: u64 = 1000;
/// 按住滚动键 220ms 后进入连续滚动
const HOLD_DELAY_MS: u64 = 220;

struct OverlayWndBridge {
    main_hwnd: HWND,
    interactive: bool,
    width_px: i32,
    height_px: i32,
    dpi_scale: f32,
}

pub struct OverlaySnapshot {
    pub doc_key: String,
    pub doc_name: String,
    pub doc_path: String,
    pub doc_kind: DocKind,
}

pub struct OverlayController {
    pub hwnd: HWND,
    pub main_hwnd: HWND,
    bridge: Box<RefCell<OverlayWndBridge>>,

    pub visible: bool,
    pub pinned: bool,
    pub interactive: bool,
    peek_pressed_at: Option<Instant>,
    was_pinned: bool,

    pub bounds: OverlayBounds,
    dpi_scale: f32,

    // 实时文档与排版状态
    pub current_doc: Option<OverlaySnapshot>,
    cards: Vec<CardSpec>,
    card_idx: usize,
    layout: LaidOutDoc,
    scroll_top: f32,
    scroll_target: f32,
    dirty_in_session: bool,
    navigated_in_session: bool,
    shown_at: Option<Instant>,
    pending_advanced: bool,
    badge_until: Option<Instant>,

    // 按住连续滚动状态
    hold_dir: i32,
    hold_started: Option<Instant>,
    hold_last_tick: Option<Instant>,

    // 动画与图形资源缓存（仅在尺寸变化时重建位图，保持极低内存占用）
    pub anim: Animator,
    shadow_atlas: ShadowAtlas,
    images: ImageCache,
    wic_bitmap: Option<IWICBitmap>,
    wic_rt: Option<ID2D1RenderTarget>,
    dib_dc: HDC,
    dib_bmp: HBITMAP,
    dib_bits: *mut u8,
    buf_w: u32,
    buf_h: u32,
    last_opacity: f32,
    last_blur: bool,
    last_view: PeekView,
    last_split: CardSplit,
    last_font_size: f32,
    needs_redraw: bool,
}

impl Drop for OverlayController {
    fn drop(&mut self) {
        self.release_buffers();
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

impl OverlayController {
    pub fn create(
        main_hwnd: HWND,
        saved_bounds: Option<OverlayBounds>,
        settings: &Settings,
    ) -> Result<Self, String> {
        let hinst = unsafe { GetModuleHandleW(PCWSTR::null()).unwrap_or_default() };
        let cls_name = to_wide(OVERLAY_CLASS_NAME);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(overlay_wnd_proc),
            hInstance: hinst.into(),
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
            lpszClassName: PCWSTR(cls_name.as_ptr()),
            ..Default::default()
        };
        unsafe {
            RegisterClassExW(&wc);
        }

        let bounds = saved_bounds
            .filter(|b| b.width >= 240 && b.height >= 200 && is_rect_on_any_monitor(b.x, b.y))
            .unwrap_or_else(default_overlay_bounds);

        let title = to_wide("拟物阅读 · 悬浮层");
        let ex_style =
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;

        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                PCWSTR(cls_name.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_POPUP,
                bounds.x,
                bounds.y,
                bounds.width as i32,
                bounds.height as i32,
                None,
                None,
                Some(hinst.into()),
                None,
            )
            .map_err(|e| format!("创建悬浮层窗口失败: {e}"))?
        };

        let dpi = unsafe { GetDpiForWindow(hwnd) };
        let dpi_scale = if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 };

        let bridge = Box::new(RefCell::new(OverlayWndBridge {
            main_hwnd,
            interactive: false,
            width_px: bounds.width as i32,
            height_px: bounds.height as i32,
            dpi_scale,
        }));
        unsafe {
            SetWindowLongPtrW(
                hwnd,
                GWLP_USERDATA,
                (&*bridge) as *const RefCell<OverlayWndBridge> as isize,
            );
        }

        apply_window_round_corners(
            hwnd,
            bounds.width as i32,
            bounds.height as i32,
            (8.0 * dpi_scale).round() as i32,
        );
        apply_overlay_blur(hwnd, settings.overlay_blur);
        set_overlay_interactive(hwnd, false);
        hide_window(hwnd);

        Ok(Self {
            hwnd,
            main_hwnd,
            bridge,
            visible: false,
            pinned: false,
            interactive: false,
            peek_pressed_at: None,
            was_pinned: false,
            bounds,
            dpi_scale,
            current_doc: None,
            cards: Vec::new(),
            card_idx: 0,
            layout: LaidOutDoc::default(),
            scroll_top: 0.0,
            scroll_target: 0.0,
            dirty_in_session: false,
            navigated_in_session: false,
            shown_at: None,
            pending_advanced: false,
            badge_until: None,
            hold_dir: 0,
            hold_started: None,
            hold_last_tick: None,
            anim: Animator::default(),
            shadow_atlas: ShadowAtlas::default(),
            images: ImageCache::default(),
            wic_bitmap: None,
            wic_rt: None,
            dib_dc: HDC::default(),
            dib_bmp: HBITMAP::default(),
            dib_bits: std::ptr::null_mut(),
            buf_w: 0,
            buf_h: 0,
            last_opacity: settings.overlay_opacity,
            last_blur: settings.overlay_blur,
            last_view: settings.overlay_view,
            last_split: settings.overlay_card_split,
            last_font_size: settings.overlay_font_size,
            needs_redraw: true,
        })
    }

    pub fn card_mode(&self, settings: &Settings) -> bool {
        settings.overlay_view == PeekView::Card
            && self
                .current_doc
                .as_ref()
                .is_some_and(|d| d.doc_kind == DocKind::Markdown)
    }

    /// 获取悬浮层当前正在阅读的文件 key 和精确锚点（切换文件前调用，100% 防止旧文件进度丢失！）
    pub fn current_anchor(&self, settings: &Settings) -> Option<(String, Anchor)> {
        let doc = self.current_doc.as_ref()?;
        let anchor = if self.card_mode(settings) {
            self.cards
                .get(self.card_idx)
                .map(|c| c.anchor)
                .unwrap_or(Anchor { i: 0, f: -1.0 })
        } else {
            self.layout.capture_anchor(self.scroll_top)
        };
        Some((doc.doc_key.clone(), anchor))
    }

    /// 当悬浮层正在显示且用户刚修改了位置时，返回需回写主状态的 (doc_key, anchor)
    pub fn current_dirty_anchor(&self, settings: &Settings) -> Option<(String, Anchor)> {
        if self.dirty_in_session {
            self.current_anchor(settings)
        } else {
            None
        }
    }

    /// 【核心修复】：主窗口打开/切换/刷新文档时调用，无论悬浮层当前是否正在显示，都立即同步内容与该文件独立锚点！
    #[allow(clippy::too_many_arguments)]
    pub fn sync_document(
        &mut self,
        engine: &TextEngine,
        d2d_factory: &ID2D1Factory,
        stroke_style: Option<&ID2D1StrokeStyle>,
        doc: Option<OverlaySnapshot>,
        parsed: Option<&ParsedDoc>,
        anchor: Option<Anchor>,
        settings: &Settings,
        doc_changed: bool,
    ) {
        if doc_changed {
            self.images.clear();
            // 切换文档时彻底清理旧文件的滚动、连按与自动推进会话状态，绝不借用旧文件卡片序号！
            self.stop_hold();
            self.dirty_in_session = false;
            self.navigated_in_session = false;
            self.pending_advanced = false;
            self.badge_until = None;
            self.shown_at = if self.visible {
                Some(Instant::now())
            } else {
                None
            };
            self.card_idx = 0;
            self.scroll_top = 0.0;
            self.scroll_target = 0.0;
            self.anim.snap(anim_id(80, 1), 0.0, SpringPreset::Soft);
            self.anim.snap(anim_id(81, 1), 0.0, SpringPreset::Fast);
        }

        self.current_doc = doc;
        self.rebuild_content_layout(engine, d2d_factory, parsed, anchor, settings, doc_changed);
        self.needs_redraw = true;
        if self.visible {
            self.render(engine, d2d_factory, stroke_style, settings);
        }
    }

    /// 同文件下主窗口滚动时同步锚点（悬浮层隐藏时立即跟随；显示期间若用户未在悬浮层手动翻动也跟随）
    pub fn sync_same_doc_anchor(
        &mut self,
        doc_key: &str,
        anchor: Anchor,
        engine: &TextEngine,
        d2d_factory: &ID2D1Factory,
        stroke_style: Option<&ID2D1StrokeStyle>,
        parsed: Option<&ParsedDoc>,
        settings: &Settings,
    ) {
        if self.current_doc.as_ref().map(|d| d.doc_key.as_str()) != Some(doc_key) {
            return;
        }
        // An explicit move in either window supersedes its previous position.
        self.dirty_in_session = false;
        self.stop_hold();
        if self.card_mode(settings) {
            let target_idx = card_for_anchor(&self.cards, anchor);
            if target_idx != self.card_idx {
                self.card_idx = target_idx;
                self.scroll_top = 0.0;
                self.scroll_target = 0.0;
                self.rebuild_active_card_layout(engine, d2d_factory, settings);
                self.needs_redraw = true;
                if self.visible {
                    self.render(engine, d2d_factory, stroke_style, settings);
                }
            }
        } else if let Some(y) = self.layout.resolve_anchor(anchor) {
            let max_s = self.max_scroll();
            let clamped = y.clamp(0.0, max_s);
            if (clamped - self.scroll_top).abs() > 1.5 {
                self.scroll_top = clamped;
                self.scroll_target = clamped;
                self.anim.snap(anim_id(81, 1), clamped, SpringPreset::Fast);
                self.needs_redraw = true;
                if self.visible {
                    self.render(engine, d2d_factory, stroke_style, settings);
                }
            }
        }
        let _ = parsed;
    }

    /// 设置变化（不透明度、模糊、字号、视图、拆卡方式）实时刷新悬浮层
    pub fn sync_style(
        &mut self,
        engine: &TextEngine,
        d2d_factory: &ID2D1Factory,
        stroke_style: Option<&ID2D1StrokeStyle>,
        parsed: Option<&ParsedDoc>,
        settings: &Settings,
    ) {
        if self.last_blur != settings.overlay_blur {
            self.last_blur = settings.overlay_blur;
            apply_overlay_blur(self.hwnd, settings.overlay_blur);
        }
        let mut previous_view = settings.clone();
        previous_view.overlay_view = self.last_view;
        let anchor_before = self.current_anchor(&previous_view).map(|(_, a)| a);
        let relayout = (self.last_font_size - settings.overlay_font_size).abs() > 0.01
            || self.last_view != settings.overlay_view
            || self.last_split != settings.overlay_card_split
            || (self.last_opacity < 0.5) != (settings.overlay_opacity < 0.5)
            || (self.last_opacity < 0.97) != (settings.overlay_opacity < 0.97)
            || (self.last_opacity - settings.overlay_opacity).abs() > 0.02;

        self.last_opacity = settings.overlay_opacity;
        self.last_view = settings.overlay_view;
        self.last_split = settings.overlay_card_split;
        self.last_font_size = settings.overlay_font_size;

        if relayout {
            self.rebuild_content_layout(
                engine,
                d2d_factory,
                parsed,
                anchor_before,
                settings,
                false,
            );
        }
        self.needs_redraw = true;
        if self.visible {
            self.render(engine, d2d_factory, stroke_style, settings);
        }
    }

    pub fn handle_bounds_changed(
        &mut self,
        engine: &TextEngine,
        d2d_factory: &ID2D1Factory,
        stroke_style: Option<&ID2D1StrokeStyle>,
        parsed: Option<&ParsedDoc>,
        settings: &Settings,
    ) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut rc);
        }
        let new_w = (rc.right - rc.left).max(260) as u32;
        let new_h = (rc.bottom - rc.top).max(220) as u32;
        let size_changed = new_w != self.bounds.width || new_h != self.bounds.height;
        self.bounds = OverlayBounds {
            x: rc.left,
            y: rc.top,
            width: new_w,
            height: new_h,
        };
        let dpi = unsafe { GetDpiForWindow(self.hwnd) };
        let new_scale = if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 };
        let dpi_changed = (new_scale - self.dpi_scale).abs() > 0.01;
        self.dpi_scale = new_scale;
        {
            let mut b = self.bridge.borrow_mut();
            b.width_px = new_w as i32;
            b.height_px = new_h as i32;
            b.dpi_scale = new_scale;
        }

        if size_changed || dpi_changed {
            apply_window_round_corners(
                self.hwnd,
                new_w as i32,
                new_h as i32,
                (8.0 * self.dpi_scale).round() as i32,
            );
            let anchor_before = self.current_anchor(settings).map(|(_, a)| a);
            self.rebuild_content_layout(
                engine,
                d2d_factory,
                parsed,
                anchor_before,
                settings,
                false,
            );
            self.needs_redraw = true;
            if self.visible {
                self.render(engine, d2d_factory, stroke_style, settings);
            }
        }
    }

    /* ---------------- 悬浮层显隐状态机（与原版 overlay.rs 完全一致） ---------------- */

    /// 返回 (visibility_changed, Option<(doc_key, anchor)> 需要写回主窗口的进度)
    pub fn handle_peek_key(
        &mut self,
        pressed: bool,
        engine: &TextEngine,
        d2d_factory: &ID2D1Factory,
        stroke_style: Option<&ID2D1StrokeStyle>,
        settings: &Settings,
    ) -> (bool, Option<(String, Anchor)>) {
        if pressed {
            if self.peek_pressed_at.is_some() {
                return (false, None);
            }
            self.peek_pressed_at = Some(Instant::now());
            self.was_pinned = self.pinned;
            if !self.visible {
                self.show_internal(engine, d2d_factory, stroke_style, settings);
                return (true, None);
            }
            return (false, None);
        }

        let Some(t0) = self.peek_pressed_at.take() else {
            return (false, None);
        };
        let tap = t0.elapsed() < Duration::from_millis(TAP_MS);
        if tap {
            if self.was_pinned {
                let back = self.hide_internal(engine, d2d_factory, settings);
                return (true, back);
            } else {
                self.pinned = true;
                self.needs_redraw = true;
                if self.visible {
                    self.render(engine, d2d_factory, stroke_style, settings);
                }
                return (false, None);
            }
        } else if self.pinned {
            return (false, None);
        } else {
            let back = self.hide_internal(engine, d2d_factory, settings);
            return (true, back);
        }
    }

    /// 调整模式（允许拖动与右下角缩放）
    pub fn handle_adjust_key(
        &mut self,
        engine: &TextEngine,
        d2d_factory: &ID2D1Factory,
        stroke_style: Option<&ID2D1StrokeStyle>,
        settings: &Settings,
    ) -> bool {
        self.interactive = !self.interactive;
        self.bridge.borrow_mut().interactive = self.interactive;
        set_overlay_interactive(self.hwnd, self.interactive);
        let mut vis_changed = false;
        if self.interactive {
            self.pinned = true;
            if !self.visible {
                self.show_internal(engine, d2d_factory, stroke_style, settings);
                vis_changed = true;
            }
        }
        self.needs_redraw = true;
        if self.visible {
            self.render(engine, d2d_factory, stroke_style, settings);
        }
        vis_changed
    }

    /// 托盘或设置中的「显示 / 隐藏」切换
    pub fn toggle_pinned(
        &mut self,
        engine: &TextEngine,
        d2d_factory: &ID2D1Factory,
        stroke_style: Option<&ID2D1StrokeStyle>,
        settings: &Settings,
    ) -> (bool, Option<(String, Anchor)>) {
        if self.visible {
            let back = self.hide_internal(engine, d2d_factory, settings);
            (true, back)
        } else {
            self.pinned = true;
            self.show_internal(engine, d2d_factory, stroke_style, settings);
            (true, None)
        }
    }

    fn show_internal(
        &mut self,
        engine: &TextEngine,
        d2d_factory: &ID2D1Factory,
        stroke_style: Option<&ID2D1StrokeStyle>,
        settings: &Settings,
    ) {
        self.visible = true;
        self.dirty_in_session = false;
        self.navigated_in_session = false;
        self.shown_at = Some(Instant::now());
        if self.pending_advanced {
            self.pending_advanced = false;
            self.badge_until = Some(Instant::now() + Duration::from_millis(1600));
        }
        self.needs_redraw = true;
        self.render(engine, d2d_factory, stroke_style, settings);
        show_overlay_no_activate(self.hwnd);
    }

    fn hide_internal(
        &mut self,
        engine: &TextEngine,
        d2d_factory: &ID2D1Factory,
        settings: &Settings,
    ) -> Option<(String, Anchor)> {
        self.stop_hold();
        let was_pinned = self.pinned;
        self.pinned = false;
        self.visible = false;
        if self.interactive {
            self.interactive = false;
            self.bridge.borrow_mut().interactive = false;
            set_overlay_interactive(self.hwnd, false);
        }
        hide_window(self.hwnd);

        let read_enough = self
            .shown_at
            .is_some_and(|t| t.elapsed() >= Duration::from_millis(READ_MS));
        let can_advance = self.card_mode(settings)
            && settings.overlay_auto_advance
            && !was_pinned
            && !self.navigated_in_session
            && read_enough
            && self.card_idx + 1 < self.cards.len();

        let back = if can_advance {
            self.card_idx += 1;
            self.scroll_top = 0.0;
            self.scroll_target = 0.0;
            self.rebuild_active_card_layout(engine, d2d_factory, settings);
            self.pending_advanced = true;
            self.current_anchor(settings)
        } else if self.dirty_in_session {
            self.current_anchor(settings)
        } else {
            None
        };
        self.dirty_in_session = false;
        self.shown_at = None;
        back
    }

    /* ---------------- 悬浮层导航热键 ---------------- */

    /// 返回可选需要立刻同步回主窗口的新锚点
    pub fn handle_nav(
        &mut self,
        action: HotkeyAction,
        pressed: bool,
        engine: &TextEngine,
        d2d_factory: &ID2D1Factory,
        stroke_style: Option<&ID2D1StrokeStyle>,
        settings: &Settings,
    ) -> Option<(String, Anchor)> {
        if !self.visible {
            return None;
        }
        let vp_h = self.scroll_viewport_h();
        let mut back = None;

        match action {
            HotkeyAction::ScrollUp | HotkeyAction::ScrollDown => {
                let dir = if action == HotkeyAction::ScrollUp {
                    -1
                } else {
                    1
                };
                if !pressed {
                    self.stop_hold();
                    if self.dirty_in_session && !self.card_mode(settings) {
                        back = self.current_anchor(settings);
                    }
                    return back;
                }
                self.dirty_in_session = true;
                let step = (vp_h * 0.22).max(60.0);
                self.scroll_target =
                    (self.scroll_target + dir as f32 * step).clamp(0.0, self.max_scroll());
                self.anim.animate(
                    anim_id(81, 1),
                    self.scroll_top,
                    self.scroll_target,
                    SpringPreset::Fast,
                );
                self.hold_dir = dir;
                self.hold_started = Some(Instant::now());
                self.hold_last_tick = Some(Instant::now());
                self.needs_redraw = true;
                if !self.card_mode(settings) {
                    back = self.current_anchor(settings);
                }
            }
            HotkeyAction::PageUp | HotkeyAction::PageDown => {
                if !pressed {
                    return None;
                }
                let dir = if action == HotkeyAction::PageUp {
                    -1
                } else {
                    1
                };
                if self.card_mode(settings) {
                    let at_edge = if dir > 0 {
                        self.scroll_top + vp_h >= self.layout.total_height - 2.0
                    } else {
                        self.scroll_top <= 1.0
                    };
                    if at_edge {
                        back = self.step_card(dir, engine, d2d_factory, settings);
                    } else {
                        self.dirty_in_session = true;
                        let step = (vp_h - 56.0).max(80.0);
                        self.scroll_target =
                            (self.scroll_target + dir as f32 * step).clamp(0.0, self.max_scroll());
                        self.anim.animate(
                            anim_id(81, 1),
                            self.scroll_top,
                            self.scroll_target,
                            SpringPreset::Fast,
                        );
                    }
                } else {
                    self.dirty_in_session = true;
                    let step = (vp_h - 56.0).max(80.0);
                    self.scroll_target =
                        (self.scroll_target + dir as f32 * step).clamp(0.0, self.max_scroll());
                    self.scroll_top = self.scroll_target;
                    back = self.current_anchor(settings);
                }
                self.needs_redraw = true;
            }
            HotkeyAction::PrevSection | HotkeyAction::NextSection => {
                if !pressed {
                    return None;
                }
                let dir = if action == HotkeyAction::PrevSection {
                    -1
                } else {
                    1
                };
                if self.card_mode(settings) {
                    back = self.step_card(dir, engine, d2d_factory, settings);
                } else {
                    self.dirty_in_session = true;
                    let target_y = if self.layout.headings.is_empty() {
                        (self.scroll_top + dir as f32 * (vp_h - 56.0).max(80.0))
                            .clamp(0.0, self.max_scroll())
                    } else if dir > 0 {
                        self.layout
                            .headings
                            .iter()
                            .find(|h| h.y - self.scroll_top > 12.0)
                            .map(|h| (h.y - 8.0).max(0.0))
                            .unwrap_or_else(|| self.max_scroll())
                    } else {
                        self.layout
                            .headings
                            .iter()
                            .rev()
                            .find(|h| h.y - self.scroll_top < -12.0)
                            .map(|h| (h.y - 8.0).max(0.0))
                            .unwrap_or(0.0)
                    };
                    self.scroll_top = target_y.clamp(0.0, self.max_scroll());
                    self.scroll_target = self.scroll_top;
                    back = self.current_anchor(settings);
                }
                self.needs_redraw = true;
            }
            _ => {}
        }

        if self.needs_redraw {
            self.render(engine, d2d_factory, stroke_style, settings);
        }
        back
    }

    pub fn handle_wheel(
        &mut self,
        delta: i32,
        engine: &TextEngine,
        d2d_factory: &ID2D1Factory,
        stroke_style: Option<&ID2D1StrokeStyle>,
        settings: &Settings,
    ) -> Option<(String, Anchor)> {
        if !self.visible {
            return None;
        }
        self.dirty_in_session = true;
        let step = -(delta as f32 / 120.0) * 84.0;
        self.scroll_top = (self.scroll_top + step).clamp(0.0, self.max_scroll());
        self.scroll_target = self.scroll_top;
        self.anim
            .snap(anim_id(81, 1), self.scroll_top, SpringPreset::Fast);
        self.needs_redraw = true;
        self.render(engine, d2d_factory, stroke_style, settings);
        if !self.card_mode(settings) {
            self.current_anchor(settings)
        } else {
            None
        }
    }

    fn step_card(
        &mut self,
        dir: i32,
        engine: &TextEngine,
        d2d_factory: &ID2D1Factory,
        settings: &Settings,
    ) -> Option<(String, Anchor)> {
        if self.cards.is_empty() {
            return None;
        }
        let next = (self.card_idx as isize + dir as isize).clamp(0, self.cards.len() as isize - 1)
            as usize;
        if next == self.card_idx {
            return None;
        }
        self.card_idx = next;
        self.navigated_in_session = true;
        self.dirty_in_session = true;
        self.scroll_top = 0.0;
        self.scroll_target = 0.0;
        self.anim.snap(anim_id(81, 1), 0.0, SpringPreset::Fast);
        // 卡片 240ms 弹簧滑入偏移（dir * 14px -> 0）
        self.anim
            .impulse(anim_id(80, 1), dir as f32 * 14.0, 0.0, SpringPreset::Bounce);
        self.rebuild_active_card_layout(engine, d2d_factory, settings);
        self.current_anchor(settings)
    }

    pub fn stop_hold(&mut self) {
        self.hold_dir = 0;
        self.hold_started = None;
        self.hold_last_tick = None;
    }

    pub fn needs_tick(&self) -> bool {
        if !self.visible {
            return false;
        }
        self.hold_dir != 0 || self.anim.has_active() || self.badge_until.is_some()
    }

    /// 驱动悬浮层动画、连续滚动与自动翻页徽章过期
    pub fn tick(
        &mut self,
        engine: &TextEngine,
        d2d_factory: &ID2D1Factory,
        stroke_style: Option<&ID2D1StrokeStyle>,
        settings: &Settings,
    ) -> Option<(String, Anchor)> {
        if !self.visible {
            return None;
        }
        let mut changed = false;
        let mut back = None;

        if self.hold_dir != 0 {
            if let Some(t0) = self.hold_started {
                if t0.elapsed() >= Duration::from_millis(HOLD_DELAY_MS) {
                    let now = Instant::now();
                    let dt = self
                        .hold_last_tick
                        .map(|p| now.duration_since(p).as_secs_f32().min(0.05))
                        .unwrap_or(0.016);
                    self.hold_last_tick = Some(now);
                    let speed = 900.0 * (settings.overlay_font_size / 16.0);
                    let next = (self.scroll_top + self.hold_dir as f32 * speed * dt)
                        .clamp(0.0, self.max_scroll());
                    if (next - self.scroll_top).abs() > 0.1 {
                        self.scroll_top = next;
                        self.scroll_target = next;
                        self.anim.snap(anim_id(81, 1), next, SpringPreset::Fast);
                        changed = true;
                        if !self.card_mode(settings) {
                            back = self.current_anchor(settings);
                        }
                    }
                } else {
                    self.hold_last_tick = Some(Instant::now());
                }
            }
        }

        if self.anim.has_active() {
            let _ = self.anim.tick();
            if self.hold_dir == 0 {
                let s_val = self.anim.get(anim_id(81, 1), self.scroll_top);
                if (s_val - self.scroll_top).abs() > 0.1 {
                    self.scroll_top = s_val.clamp(0.0, self.max_scroll());
                    if self.dirty_in_session && !self.card_mode(settings) {
                        back = self.current_anchor(settings);
                    }
                }
            }
            changed = true;
        }

        if let Some(until) = self.badge_until {
            if Instant::now() >= until {
                self.badge_until = None;
                changed = true;
            } else {
                changed = true;
            }
        }

        if changed {
            self.render(engine, d2d_factory, stroke_style, settings);
        }
        back
    }

    /* ---------------- 排版与 32 位 PBGRA 分层渲染 ---------------- */

    fn logical_size(&self) -> (f32, f32) {
        (
            self.bounds.width as f32 / self.dpi_scale,
            self.bounds.height as f32 / self.dpi_scale,
        )
    }

    fn scroll_viewport_h(&self) -> f32 {
        let (_, lh) = self.logical_size();
        (lh - 34.0 - 28.0).max(40.0)
    }

    fn max_scroll(&self) -> f32 {
        (self.layout.total_height - self.scroll_viewport_h()).max(0.0)
    }

    fn ensure_buffers(&mut self, engine: &TextEngine, d2d_factory: &ID2D1Factory) -> bool {
        let w = self.bounds.width.max(1);
        let h = self.bounds.height.max(1);
        if self.buf_w == w && self.buf_h == h && self.wic_rt.is_some() && !self.dib_bits.is_null() {
            return true;
        }
        self.release_buffers();
        let Some(ref wic) = engine.wic else {
            return false;
        };

        unsafe {
            let Ok(wb) =
                wic.CreateBitmap(w, h, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnDemand)
            else {
                return false;
            };
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0 * self.dpi_scale,
                dpiY: 96.0 * self.dpi_scale,
                ..Default::default()
            };
            let Ok(rt) = d2d_factory.CreateWicBitmapRenderTarget(&wb, &props) else {
                return false;
            };

            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return false;
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w as i32,
                    biHeight: -(h as i32), // top-down DIB
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            let Ok(hbmp) = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            else {
                let _ = DeleteDC(dc);
                return false;
            };
            if bits.is_null() {
                let _ = DeleteObject(hbmp.into());
                let _ = DeleteDC(dc);
                return false;
            }
            SelectObject(dc, hbmp.into());

            self.wic_bitmap = Some(wb);
            self.wic_rt = Some(rt);
            self.dib_dc = dc;
            self.dib_bmp = hbmp;
            self.dib_bits = bits as *mut u8;
            self.buf_w = w;
            self.buf_h = h;
            self.shadow_atlas.clear();
            self.images.clear();
            true
        }
    }

    fn release_buffers(&mut self) {
        self.wic_rt = None;
        self.wic_bitmap = None;
        self.shadow_atlas.clear();
        self.images.clear();
        unsafe {
            if !self.dib_bmp.0.is_null() {
                let _ = DeleteObject(self.dib_bmp.into());
                self.dib_bmp = HBITMAP::default();
            }
            if !self.dib_dc.0.is_null() {
                let _ = DeleteDC(self.dib_dc);
                self.dib_dc = HDC::default();
            }
        }
        self.dib_bits = std::ptr::null_mut();
        self.buf_w = 0;
        self.buf_h = 0;
    }

    fn rebuild_content_layout(
        &mut self,
        engine: &TextEngine,
        d2d_factory: &ID2D1Factory,
        parsed: Option<&ParsedDoc>,
        anchor: Option<Anchor>,
        settings: &Settings,
        doc_changed: bool,
    ) {
        if !self.ensure_buffers(engine, d2d_factory) {
            return;
        }
        let Some(parsed) = parsed else {
            self.cards.clear();
            self.card_idx = 0;
            self.layout = LaidOutDoc::default();
            self.scroll_top = 0.0;
            self.scroll_target = 0.0;
            return;
        };

        if self.card_mode(settings) {
            self.cards = build_cards(parsed, settings.overlay_card_split);
            if self.cards.is_empty() {
                self.card_idx = 0;
                self.layout = LaidOutDoc::default();
            } else {
                self.card_idx = if let Some(a) = anchor {
                    card_for_anchor(&self.cards, a)
                } else if doc_changed {
                    0
                } else {
                    self.card_idx.min(self.cards.len() - 1)
                };
                self.scroll_top = 0.0;
                self.scroll_target = 0.0;
                self.anim.snap(anim_id(81, 1), 0.0, SpringPreset::Fast);
                self.rebuild_active_card_layout(engine, d2d_factory, settings);
            }
        } else {
            self.cards.clear();
            self.card_idx = 0;
            let (lw, _) = self.logical_size();
            let content_w = (lw - 36.0).max(160.0);
            let base_dir = self
                .current_doc
                .as_ref()
                .map(|d| dirname(&d.doc_path))
                .unwrap_or_default();
            let palette = DocPalette::overlay(settings.overlay_opacity, false);
            if let Some(ref rt) = self.wic_rt {
                self.layout = build_layout(
                    engine,
                    rt,
                    &mut self.images,
                    &parsed.blocks,
                    &base_dir,
                    content_w,
                    settings.overlay_font_size,
                    palette,
                    12.0,
                    20.0,
                );
            }
            if let Some(a) = anchor {
                if let Some(y) = self.layout.resolve_anchor(a) {
                    self.scroll_top = y.clamp(0.0, self.max_scroll());
                    self.scroll_target = self.scroll_top;
                    self.anim
                        .snap(anim_id(81, 1), self.scroll_top, SpringPreset::Fast);
                }
            } else if doc_changed {
                self.scroll_top = 0.0;
                self.scroll_target = 0.0;
                self.anim.snap(anim_id(81, 1), 0.0, SpringPreset::Fast);
            }
        }
    }

    fn rebuild_active_card_layout(
        &mut self,
        engine: &TextEngine,
        d2d_factory: &ID2D1Factory,
        settings: &Settings,
    ) {
        if !self.ensure_buffers(engine, d2d_factory) {
            return;
        }
        let Some(card) = self.cards.get(self.card_idx) else {
            self.layout = LaidOutDoc::default();
            return;
        };
        let (lw, _) = self.logical_size();
        let content_w = (lw - 36.0).max(160.0);
        let base_dir = self
            .current_doc
            .as_ref()
            .map(|d| dirname(&d.doc_path))
            .unwrap_or_default();
        let palette = DocPalette::overlay(settings.overlay_opacity, true);
        if let Some(ref rt) = self.wic_rt {
            self.layout = build_layout(
                engine,
                rt,
                &mut self.images,
                &card.blocks,
                &base_dir,
                content_w,
                settings.overlay_font_size,
                palette,
                12.0,
                20.0,
            );
        }
    }

    pub fn render(
        &mut self,
        engine: &TextEngine,
        d2d_factory: &ID2D1Factory,
        stroke_style: Option<&ID2D1StrokeStyle>,
        settings: &Settings,
    ) {
        if !self.ensure_buffers(engine, d2d_factory) {
            return;
        }
        let Some(rt) = self.wic_rt.clone() else {
            return;
        };
        let (lw, lh) = self.logical_size();
        let alpha = settings.overlay_opacity.clamp(0.0, 1.0);
        let outlined = alpha < 0.97;
        let transparent = alpha < 0.5;
        let card_mode = self.card_mode(settings);

        let text_col = if transparent {
            PEEK_TEXT_TRANS
        } else {
            COL_TEXT
        };
        let text2_col = if transparent {
            PEEK_TEXT2_TRANS
        } else {
            COL_TEXT_2
        };
        let accent_col = if transparent {
            PEEK_ACCENT_TRANS
        } else {
            COL_ACCENT
        };
        let outline_col = if outlined {
            Some(if transparent {
                PEEK_OUTLINE_DARK
            } else {
                PEEK_OUTLINE_LIGHT
            })
        } else {
            None
        };
        let border_alpha = if outlined {
            (0.3 + alpha * 0.4).clamp(0.25, 0.85)
        } else {
            0.7
        };
        let border_col = rgba(0xD6, 0xC8, 0xBD, border_alpha);
        // 调整模式或完全透明时保留极低点击 alpha（>= 0.01）使鼠标可命中拖动区
        let effective_bg_alpha = if self.interactive {
            alpha.max(0.08)
        } else {
            alpha
        };
        let bg_col = rgba(0xF2, 0xE8, 0xE0, effective_bg_alpha);

        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));

            // 1. 扁平圆角背景与 1px/2px 柔内框（悬浮层不用拟物大阴影）
            let win_rect = D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: lw,
                bottom: lh,
            };
            if let Ok(b_bg) = rt.CreateSolidColorBrush(&bg_col, None) {
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: win_rect,
                        radiusX: 8.0,
                        radiusY: 8.0,
                    },
                    &b_bg,
                );
            }
            if alpha > 0.02 || self.interactive {
                if let Ok(b_in) = rt.CreateSolidColorBrush(
                    &rgba(0xFF, 0xFF, 0xFF, (0.55 * (alpha.max(0.25))).min(0.55)),
                    None,
                ) {
                    rt.DrawRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: 0.5,
                                top: 0.5,
                                right: lw - 0.5,
                                bottom: lh - 0.5,
                            },
                            radiusX: 8.0,
                            radiusY: 8.0,
                        },
                        &b_in,
                        1.0,
                        None,
                    );
                }
            }

            // 2. 顶部栏（34px）
            let head_h = 34.0;
            let foot_h = 28.0;
            if self.interactive {
                if let Ok(b_int) = rt.CreateSolidColorBrush(&rgba(0x2F, 0x4B, 0xD0, 0.09), None) {
                    rt.FillRectangle(
                        &D2D_RECT_F {
                            left: 0.0,
                            top: 0.0,
                            right: lw,
                            bottom: head_h,
                        },
                        &b_int,
                    );
                }
            }
            if let Ok(b_line) = rt.CreateSolidColorBrush(&border_col, None) {
                rt.DrawLine(
                    D2D_POINT_2F { X: 0.0, Y: head_h },
                    D2D_POINT_2F { X: lw, Y: head_h },
                    &b_line,
                    1.0,
                    None,
                );
                rt.DrawLine(
                    D2D_POINT_2F {
                        X: 0.0,
                        Y: lh - foot_h,
                    },
                    D2D_POINT_2F {
                        X: lw,
                        Y: lh - foot_h,
                    },
                    &b_line,
                    1.0,
                    None,
                );
            }

            // 固定状态圆点
            let dot_col = if self.pinned { accent_col } else { COL_DARK };
            if self.pinned {
                if let Ok(bg) = rt.CreateSolidColorBrush(&COL_ACCENT_GLOW, None) {
                    rt.FillEllipse(
                        &windows::Win32::Graphics::Direct2D::D2D1_ELLIPSE {
                            point: D2D_POINT_2F { X: 18.0, Y: 17.0 },
                            radiusX: 6.5,
                            radiusY: 6.5,
                        },
                        &bg,
                    );
                }
            }
            if let Ok(bd) = rt.CreateSolidColorBrush(&dot_col, None) {
                rt.FillEllipse(
                    &windows::Win32::Graphics::Direct2D::D2D1_ELLIPSE {
                        point: D2D_POINT_2F { X: 18.0, Y: 17.0 },
                        radiusX: 4.0,
                        radiusY: 4.0,
                    },
                    &bd,
                );
            }

            // 标题 + 当前章节/步骤 + 进度计数
            let title = self
                .current_doc
                .as_ref()
                .map(|d| d.doc_name.as_str())
                .unwrap_or("拟物阅读");
            let plain_in_card = settings.overlay_view == PeekView::Card
                && self
                    .current_doc
                    .as_ref()
                    .is_some_and(|d| d.doc_kind != DocKind::Markdown);
            let section = if plain_in_card {
                "纯文本只能全文显示".to_string()
            } else if card_mode {
                self.cards
                    .get(self.card_idx)
                    .map(|c| match &c.step {
                        Some(st) => format!("{} · 第 {}/{} 步", c.title, st.n, st.total),
                        None => c.title.clone(),
                    })
                    .unwrap_or_default()
            } else {
                self.layout.current_heading_text(self.scroll_top, 40.0)
            };

            let max_s = self.max_scroll();
            let pct = if max_s > 0.5 {
                ((self.scroll_top / max_s) * 100.0).round() as i32
            } else {
                100
            };
            let counter = if self.current_doc.is_none() {
                String::new()
            } else if card_mode && !self.cards.is_empty() {
                format!("{} / {}", self.card_idx + 1, self.cards.len())
            } else {
                format!("{}%", pct)
            };
            let progress = if card_mode && !self.cards.is_empty() {
                (self.card_idx + 1) as f32 / self.cards.len() as f32
            } else if max_s > 0.5 {
                (self.scroll_top / max_s).clamp(0.0, 1.0)
            } else {
                1.0
            };

            let counter_w = if counter.is_empty() {
                0.0
            } else {
                engine.measure_single_line(&counter, 11.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, true)
                    + 12.0
            };
            let badge_w = if self.badge_until.is_some() {
                92.0
            } else {
                0.0
            };
            let right_limit = lw - 14.0 - counter_w - badge_w;
            let title_max_w = ((right_limit - 30.0) * 0.48).max(60.0);
            let title_w = engine
                .measure_single_line(title, 12.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, false)
                .min(title_max_w);

            engine.draw_outlined_ui_text(
                &rt,
                title,
                D2D_RECT_F {
                    left: 30.0,
                    top: 0.0,
                    right: 30.0 + title_w + 4.0,
                    bottom: head_h,
                },
                12.5,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                text_col,
                outline_col,
                false,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                true,
                false,
            );

            if !section.is_empty() && right_limit > 30.0 + title_w + 24.0 {
                let sec_label = format!("› {}", section);
                engine.draw_outlined_ui_text(
                    &rt,
                    &sec_label,
                    D2D_RECT_F {
                        left: 30.0 + title_w + 8.0,
                        top: 0.0,
                        right: right_limit - 6.0,
                        bottom: head_h,
                    },
                    12.0,
                    DWRITE_FONT_WEIGHT_MEDIUM,
                    text2_col,
                    outline_col,
                    false,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    true,
                    false,
                );
            }

            if self.badge_until.is_some() {
                let br = D2D_RECT_F {
                    left: lw - 14.0 - counter_w - 86.0,
                    top: 8.0,
                    right: lw - 14.0 - counter_w - 6.0,
                    bottom: 26.0,
                };
                if let Ok(bb) = rt.CreateSolidColorBrush(&COL_ACCENT, None) {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: br,
                            radiusX: 9.0,
                            radiusY: 9.0,
                        },
                        &bb,
                    );
                }
                engine.draw_ui_text(
                    &rt,
                    "已翻到下一步",
                    br,
                    11.0,
                    DWRITE_FONT_WEIGHT_MEDIUM,
                    D2D1_COLOR_F {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 1.0,
                    },
                    false,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    true,
                    false,
                );
            }

            if !counter.is_empty() {
                engine.draw_outlined_ui_text(
                    &rt,
                    &counter,
                    D2D_RECT_F {
                        left: lw - 14.0 - counter_w,
                        top: 0.0,
                        right: lw - 14.0,
                        bottom: head_h,
                    },
                    11.5,
                    DWRITE_FONT_WEIGHT_SEMI_BOLD,
                    accent_col,
                    outline_col,
                    true,
                    DWRITE_TEXT_ALIGNMENT_TRAILING,
                    true,
                    true,
                );
            }

            // 头部底部 2px 进度条
            if progress > 0.001 && self.current_doc.is_some() {
                if let Ok(bp) = rt.CreateSolidColorBrush(&accent_col, None) {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: 0.0,
                                top: head_h - 1.5,
                                right: lw * progress.clamp(0.0, 1.0),
                                bottom: head_h + 0.5,
                            },
                            radiusX: 1.0,
                            radiusY: 1.0,
                        },
                        &bp,
                    );
                }
            }

            // 3. 正文内容视口
            let body_rect = D2D_RECT_F {
                left: 0.0,
                top: head_h,
                right: lw,
                bottom: lh - foot_h,
            };
            rt.PushAxisAlignedClip(
                &body_rect,
                windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            );
            if self.current_doc.is_none() {
                engine.draw_outlined_ui_text(
                    &rt,
                    "请在主窗口打开一个文档",
                    body_rect,
                    14.0,
                    DWRITE_FONT_WEIGHT_MEDIUM,
                    text2_col,
                    outline_col,
                    false,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    true,
                    false,
                );
            } else {
                let slide_y = self.anim.get(anim_id(80, 1), 0.0);
                let palette = DocPalette::overlay(alpha, card_mode);
                render_laid_out_doc(
                    &self.layout,
                    engine,
                    &rt,
                    d2d_factory,
                    stroke_style,
                    &mut self.shadow_atlas,
                    self.dpi_scale,
                    18.0,
                    head_h + slide_y,
                    self.scroll_top,
                    lh - head_h - foot_h,
                    palette,
                    None,
                );
                let _ = draw_flat_scrollbar(
                    &rt,
                    D2D_RECT_F {
                        left: lw - 7.0,
                        top: head_h + 4.0,
                        right: lw - 1.0,
                        bottom: lh - foot_h - 4.0,
                    },
                    self.scroll_top,
                    self.layout.total_height,
                    lh - head_h - foot_h,
                    false,
                    Some(rgba(0x6E, 0x65, 0x5E, 0.35)),
                );
            }
            rt.PopAxisAlignedClip();

            // 4. 底部快捷键提示栏（28px）
            let eff = effective_hotkeys(settings);
            let get_k = |a: HotkeyAction| eff.get(&a).map(|s| s.as_str()).unwrap_or("");
            let mut parts: Vec<String> = Vec::new();
            if self.interactive {
                let adj = format_hotkey(get_k(HotkeyAction::Adjust));
                parts.push(format!(
                    "调整模式 · 拖顶部移动 · 拖右下角缩放 · {} 完成",
                    adj
                ));
            } else if card_mode {
                let p1 = format_pair(
                    get_k(HotkeyAction::PrevSection),
                    get_k(HotkeyAction::NextSection),
                );
                let p2 = format_pair(
                    get_k(HotkeyAction::ScrollUp),
                    get_k(HotkeyAction::ScrollDown),
                );
                let p3 = get_k(HotkeyAction::ToggleView);
                if !p1.is_empty() {
                    parts.push(format!("{} 上一步/下一步", p1));
                }
                if !p2.is_empty() {
                    parts.push(format!("{} 滚动", p2));
                }
                if !p3.is_empty() {
                    parts.push(format!("{} 看全文", format_hotkey(p3)));
                }
            } else {
                let p1 = format_pair(
                    get_k(HotkeyAction::ScrollUp),
                    get_k(HotkeyAction::ScrollDown),
                );
                let p2 = format_pair(get_k(HotkeyAction::PageUp), get_k(HotkeyAction::PageDown));
                let p3 = format_pair(
                    get_k(HotkeyAction::PrevSection),
                    get_k(HotkeyAction::NextSection),
                );
                let p4 = get_k(HotkeyAction::ToggleView);
                if !p1.is_empty() {
                    parts.push(format!("{} 滚动", p1));
                }
                if !p2.is_empty() {
                    parts.push(format!("{} 翻页", p2));
                }
                if !p3.is_empty() {
                    parts.push(format!("{} 换节", p3));
                }
                if !p4.is_empty() {
                    parts.push(format!("{} 卡片", format_hotkey(p4)));
                }
            }
            let foot_text = parts.join("   ");
            engine.draw_outlined_ui_text(
                &rt,
                &foot_text,
                D2D_RECT_F {
                    left: 14.0,
                    top: lh - foot_h,
                    right: lw - 24.0,
                    bottom: lh,
                },
                11.0,
                DWRITE_FONT_WEIGHT_MEDIUM,
                text2_col,
                outline_col,
                false,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                true,
                true,
            );

            // 调整模式右下角缩放握柄
            if self.interactive {
                if let Ok(bg) = rt.CreateSolidColorBrush(&rgba(0x2F, 0x4B, 0xD0, 0.65), None) {
                    rt.DrawLine(
                        D2D_POINT_2F {
                            X: lw - 14.0,
                            Y: lh - 4.0,
                        },
                        D2D_POINT_2F {
                            X: lw - 4.0,
                            Y: lh - 14.0,
                        },
                        &bg,
                        1.8,
                        stroke_style,
                    );
                    rt.DrawLine(
                        D2D_POINT_2F {
                            X: lw - 8.5,
                            Y: lh - 4.0,
                        },
                        D2D_POINT_2F {
                            X: lw - 4.0,
                            Y: lh - 8.5,
                        },
                        &bg,
                        1.8,
                        stroke_style,
                    );
                }
            }

            let _ = rt.EndDraw(None, None);
        }

        // 将 WIC 32位 PBGRA 像素拷贝到 DIB 并执行 UpdateLayeredWindow
        if let Some(ref wb) = self.wic_bitmap {
            let w = self.buf_w;
            let h = self.buf_h;
            let rc = WICRect {
                X: 0,
                Y: 0,
                Width: w as i32,
                Height: h as i32,
            };
            unsafe {
                if let Ok(lock) = wb.Lock(&rc, WICBitmapLockRead.0 as u32) {
                    let stride = lock.GetStride().unwrap_or_default();
                    let mut buf_size = 0u32;
                    let mut src_ptr: *mut u8 = std::ptr::null_mut();
                    if stride >= w * 4
                        && lock.GetDataPointer(&mut buf_size, &mut src_ptr).is_ok()
                        && !src_ptr.is_null()
                    {
                        let dst_stride = w * 4;
                        for row in 0..h {
                            std::ptr::copy_nonoverlapping(
                                src_ptr.add((row * stride) as usize),
                                self.dib_bits.add((row * dst_stride) as usize),
                                dst_stride as usize,
                            );
                        }
                    }
                }
                let pt_src = POINT { x: 0, y: 0 };
                let pt_dst = POINT {
                    x: self.bounds.x,
                    y: self.bounds.y,
                };
                let sz = SIZE {
                    cx: w as i32,
                    cy: h as i32,
                };
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };
                let _ = UpdateLayeredWindow(
                    self.hwnd,
                    None,
                    Some(&pt_dst),
                    Some(&sz),
                    Some(self.dib_dc),
                    Some(&pt_src),
                    windows::Win32::Foundation::COLORREF(0),
                    Some(&blend),
                    ULW_ALPHA,
                );
            }
        }
        self.needs_redraw = false;
    }
}

fn default_overlay_bounds() -> OverlayBounds {
    let wa = primary_work_area();
    let mw = (wa.right - wa.left).max(800) as f32;
    let mh = (wa.bottom - wa.top).max(600) as f32;
    let w = (mw * 0.36).min(460.0).max(320.0) as u32;
    let h = (mh - 180.0).min(680.0).max(400.0) as u32;
    let x = wa.right - w as i32 - 28;
    let y = wa.top + 90;
    OverlayBounds {
        x,
        y,
        width: w,
        height: h,
    }
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<OverlayWndBridge>;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let bridge_cell = &*ptr;

    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_LBUTTONDOWN => {
            let b = bridge_cell.borrow();
            if b.interactive {
                let x = (lparam.0 & 0xFFFF) as i16 as f32 / b.dpi_scale;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / b.dpi_scale;
                let lw = b.width_px as f32 / b.dpi_scale;
                let lh = b.height_px as f32 / b.dpi_scale;
                drop(b);
                let _ = ReleaseCapture();
                if x >= lw - 24.0 && y >= lh - 24.0 {
                    SendMessageW(
                        hwnd,
                        WM_NCLBUTTONDOWN,
                        Some(WPARAM(HTBOTTOMRIGHT as usize)),
                        Some(LPARAM(0)),
                    );
                } else if y <= 40.0 {
                    SendMessageW(
                        hwnd,
                        WM_NCLBUTTONDOWN,
                        Some(WPARAM(HTCAPTION as usize)),
                        Some(LPARAM(0)),
                    );
                }
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let b = bridge_cell.borrow();
            if b.interactive {
                let mut pt = POINT::default();
                let _ = windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt);
                let mut rc = RECT::default();
                let _ = GetWindowRect(hwnd, &mut rc);
                let x = (pt.x - rc.left) as f32 / b.dpi_scale;
                let y = (pt.y - rc.top) as f32 / b.dpi_scale;
                let lw = (rc.right - rc.left) as f32 / b.dpi_scale;
                let lh = (rc.bottom - rc.top) as f32 / b.dpi_scale;
                let cur = if x >= lw - 24.0 && y >= lh - 24.0 {
                    IDC_SIZENWSE
                } else if y <= 40.0 {
                    IDC_SIZEALL
                } else {
                    IDC_ARROW
                };
                if let Ok(hc) = LoadCursorW(None, cur) {
                    windows::Win32::UI::WindowsAndMessaging::SetCursor(Some(hc));
                }
                return LRESULT(1);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as u16) as i16 as isize;
            let main_hwnd = bridge_cell.borrow().main_hwnd;
            let _ = PostMessageW(
                Some(main_hwnd),
                WM_APP_OVERLAY_SYNC,
                WPARAM(OVERLAY_EVT_WHEEL),
                LPARAM(delta),
            );
            LRESULT(0)
        }
        WM_MOVE | WM_SIZE => {
            let main_hwnd = bridge_cell.borrow().main_hwnd;
            let _ = PostMessageW(
                Some(main_hwnd),
                WM_APP_OVERLAY_SYNC,
                WPARAM(OVERLAY_EVT_BOUNDS),
                LPARAM(0),
            );
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
