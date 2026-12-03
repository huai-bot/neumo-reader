use std::{
    cell::RefCell,
    collections::HashMap,
    mem::size_of,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::{
            Direct2D::Common::{D2D_RECT_F, D2D_SIZE_U},
            Direct2D::{
                D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1RenderTarget,
                ID2D1StrokeStyle, D2D1_FACTORY_TYPE_SINGLE_THREADED,
                D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE,
                D2D1_RENDER_TARGET_PROPERTIES,
            },
            Gdi::{
                BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, EndPaint, InvalidateRect,
                SetBkColor, SetTextColor, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET,
                HBRUSH, HDC, HFONT, OUT_DEFAULT_PRECIS, PAINTSTRUCT,
            },
        },
        System::{DataExchange::COPYDATASTRUCT, LibraryLoader::GetModuleHandleW},
        UI::{
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::{GetKeyState, ReleaseCapture, SetCapture, SetFocus},
            Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP},
            WindowsAndMessaging::*,
        },
    },
};

use crate::{
    anim::Animator,
    hotkeys::{HotkeyManager, WM_APP_HOTKEY},
    icons::create_round_stroke,
    layout::{
        build_layout, DocPalette, DocRenderExtras, ImageCache, LaidOutDoc, TextEngine, TextHit,
    },
    markdown::{block_for_source_offset, parse_document, search_document, ParsedDoc, SearchMatch},
    overlay_win::{
        OverlayController, OverlaySnapshot, OVERLAY_EVT_BOUNDS, OVERLAY_EVT_WHEEL,
        WM_APP_OVERLAY_SYNC,
    },
    platform::{self, to_wide, ClosePromptChoice, TrayIcon, MAIN_CLASS_NAME},
    settings_ui::SettingsHit,
    state::*,
    theme::{ShadowAtlas, COL_BG},
    view::{self, Hit, Scene},
    widgets::{knob_value_from_point, rect_contains},
};

const TIMER_FRAME: usize = 1;
const TIMER_SAVE: usize = 2;
const TIMER_RELOAD: usize = 3;
const TIMER_FIND: usize = 4;
const TIMER_TOAST: usize = 5;
const WM_INITIALIZE: u32 = WM_APP + 10;
const ID_FIND: usize = 101;
const ID_EDITOR: usize = 102;
const ID_NOTE: usize = 103;
const EDIT_LIMIT: u32 = 0x00c5; // EM_LIMITTEXT
const EDIT_SEL_GET: u32 = 0x00b0;
const EDIT_SEL_SET: u32 = 0x00b1;
const EDIT_SCROLL_CARET: u32 = 0x00b7;
const EDIT_FIRST_VISIBLE_LINE: u32 = 0x00ce;
const EDIT_LINE_INDEX: u32 = 0x00bb;
const EDIT_LINE_FROM_CHAR: u32 = 0x00c9;
const EDIT_LINE_SCROLL: u32 = 0x00b6;

struct Draft {
    text: String,
    revision: String,
    sel_start: u32,
    sel_end: u32,
    first_line: i32,
}

struct App {
    hwnd: HWND,
    paths: AppPaths,
    state: PersistedState,
    docs: Vec<OpenDoc>,
    active: Option<usize>,
    parsed: Option<ParsedDoc>,
    laid: LaidOutDoc,
    main_scroll: f32,
    sidebar_scroll: f32,
    settings_scroll: f32,
    settings_open: bool,
    find_open: bool,
    find_hits: Vec<SearchMatch>,
    find_current: Option<usize>,
    selection: Vec<Slice>,
    select_from: Option<TextHit>,
    select_base: Vec<Slice>,
    select_start: (f32, f32),
    annotation_at: Option<(f32, f32)>,
    mark_id: Option<String>,
    note_open: bool,
    marks: Vec<(Mark, Vec<Slice>)>,
    mark_read_failed: bool,
    drafts: HashMap<String, Draft>,
    editor_dirty: bool,
    child_find: HWND,
    child_edit: HWND,
    child_note: HWND,
    font: HFONT,
    background: HBRUSH,
    font_stamp: (f32, f32),
    text: TextEngine,
    factory: ID2D1Factory,
    stroke: Option<ID2D1StrokeStyle>,
    target: Option<ID2D1HwndRenderTarget>,
    atlas: ShadowAtlas,
    images: ImageCache,
    image_generation: u64,
    needs_layout: bool,
    dpi: f32,
    w: f32,
    h: f32,
    anim: Animator,
    frame_armed: bool,
    scrollbar_drag: bool,
    hits: Vec<(D2D_RECT_F, Hit)>,
    hovered: Option<Hit>,
    pressed: Option<Hit>,
    pointer: (f32, f32),
    sidebar_max: f32,
    settings_max: f32,
    toasts: Vec<(String, bool, Instant)>,
    copied: Option<(usize, Instant)>,
    overlay: Option<OverlayController>,
    tray: Option<TrayIcon>,
    hotkeys: Option<HotkeyManager>,
    hotkey_errors: HashMap<HotkeyAction, String>,
    recording: Option<(HotkeyAction, String)>,
    recording_menu: bool,
    local_hotkey_error: Option<(HotkeyAction, String)>,
    bounds: WindowBounds,
    exiting: bool,
    startup: Option<String>,
    start_hidden: bool,
    pending_position_error: bool,
}

impl Drop for App {
    fn drop(&mut self) {
        unsafe {
            if !self.font.0.is_null() {
                let _ = DeleteObject(self.font.into());
            }
            if !self.background.0.is_null() {
                let _ = DeleteObject(self.background.into());
            }
        }
    }
}

impl App {
    fn new(
        hwnd: HWND,
        paths: AppPaths,
        bounds: WindowBounds,
        startup: Option<String>,
        start_hidden: bool,
    ) -> Result<Self, String> {
        let state = load_persisted_state(&paths.data_dir);
        let factory =
            unsafe { D2D1CreateFactory::<ID2D1Factory>(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }
                .map_err(|e| format!("无法初始化 Windows 图形：{e}"))?;
        let text = TextEngine::new()?;
        let stroke = create_round_stroke(&factory);
        Ok(Self {
            hwnd,
            paths,
            state,
            docs: Vec::new(),
            active: None,
            parsed: None,
            laid: LaidOutDoc::default(),
            main_scroll: 0.0,
            sidebar_scroll: 0.0,
            settings_scroll: 0.0,
            settings_open: false,
            find_open: false,
            find_hits: Vec::new(),
            find_current: None,
            selection: Vec::new(),
            select_from: None,
            select_base: Vec::new(),
            select_start: (0.0, 0.0),
            annotation_at: None,
            mark_id: None,
            note_open: false,
            marks: Vec::new(),
            mark_read_failed: false,
            drafts: HashMap::new(),
            editor_dirty: false,
            child_find: HWND::default(),
            child_edit: HWND::default(),
            child_note: HWND::default(),
            font: HFONT::default(),
            background: unsafe { CreateSolidBrush(platform::colorref_bg()) },
            font_stamp: (0.0, 0.0),
            text,
            factory,
            stroke,
            target: None,
            atlas: ShadowAtlas::default(),
            images: ImageCache::default(),
            image_generation: crate::image_bytes::generation(),
            needs_layout: true,
            dpi: 1.0,
            w: 1200.0,
            h: 800.0,
            anim: Animator::default(),
            frame_armed: false,
            scrollbar_drag: false,
            hits: Vec::new(),
            hovered: None,
            pressed: None,
            pointer: (0.0, 0.0),
            sidebar_max: 0.0,
            settings_max: 0.0,
            toasts: Vec::new(),
            copied: None,
            overlay: None,
            tray: None,
            hotkeys: None,
            hotkey_errors: HashMap::new(),
            recording: None,
            recording_menu: false,
            local_hotkey_error: None,
            bounds,
            exiting: false,
            startup,
            start_hidden,
            pending_position_error: false,
        })
    }

    fn initialize(&mut self) {
        self.tray = Some(TrayIcon::create(self.hwnd));
        match HotkeyManager::start(self.hwnd.0 as isize) {
            Ok(manager) => self.hotkeys = Some(manager),
            Err(e) => self.toast(e, true),
        }
        self.apply_hotkeys();
        let maximized = self.bounds.maximized;
        self.resize();
        // Keep the overlay lazy: without a peek request, there is no layered surface or second layout.
        let restore = self.state.settings.restore_last_session;
        let initial = self.startup.take();
        let files = self.state.open_files.clone();
        let active = self.state.active_file.clone();
        if let Some(file) = initial {
            self.open_paths([file], true);
        } else if restore {
            let mut missing = 0;
            for file in files {
                match read_text_file(&file) {
                    Ok(f) => {
                        let doc = OpenDoc::from(f);
                        if !self.docs.iter().any(|x| x.key == doc.key) {
                            self.docs.push(doc);
                        }
                    }
                    Err(_) => missing += 1,
                }
            }
            let index = active
                .as_ref()
                .and_then(|s| self.docs.iter().position(|d| d.key == path_key(s)))
                .or_else(|| (!self.docs.is_empty()).then_some(0));
            self.activate(index);
            if missing > 0 {
                self.toast(format!("上次打开的 {missing} 个文件已找不到"), true);
            }
        }
        if self.paths.portable_failed {
            self.toast("软件目录不可写，数据暂存到用户目录", true);
        }
        if !self.start_hidden || !self.tray.as_ref().is_some_and(TrayIcon::is_active) {
            unsafe {
                let _ = ShowWindow(
                    self.hwnd,
                    if maximized { SW_SHOWMAXIMIZED } else { SW_SHOW },
                );
            }
            self.resize();
        }
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_RELOAD, 1500, None);
        }
        self.redraw();
    }

    fn doc(&self) -> Option<&OpenDoc> {
        self.active.and_then(|i| self.docs.get(i))
    }
    fn active_key(&self) -> Option<String> {
        self.doc().map(|d| d.key.clone())
    }
    fn editing(&self) -> bool {
        self.doc().is_some_and(|d| self.drafts.contains_key(&d.key))
    }
    fn geom(&self) -> view::Geometry {
        view::geometry(self.w, self.h, &self.state.settings, self.find_open)
    }
    fn max_scroll(&self) -> f32 {
        let r = self.geom().reader;
        (self.laid.total_height - (r.bottom - r.top)).max(0.0)
    }
    fn redraw(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }
    fn schedule_save(&self) {
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_SAVE, 560, None);
        }
    }
    fn toast(&mut self, text: impl Into<String>, warn: bool) {
        self.toasts.push((
            text.into(),
            warn,
            Instant::now() + Duration::from_millis(3600),
        ));
        if self.toasts.len() > 3 {
            self.toasts.remove(0);
        }
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_TOAST, 200, None);
        }
        self.redraw();
    }
    fn save_state(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_SAVE);
        }
        self.state.open_files = self.docs.iter().map(|d| d.path.clone()).collect();
        self.state.active_file = self.doc().map(|d| d.path.clone());
        if !self.state.settings.remember_positions {
            self.state
                .positions
                .retain(|k, _| self.docs.iter().any(|d| &d.key == k));
        }
        prune_positions(&mut self.state.positions);
        if let Err(e) = save_persisted_state(&self.paths.data_dir, &self.state) {
            if !self.pending_position_error {
                self.toast(format!("保存阅读记录失败：{e}"), true);
            }
            self.pending_position_error = true;
        } else {
            self.pending_position_error = false;
        }
    }
    fn save_bounds(&mut self) {
        self.capture_bounds();
        let _ = save_window_bounds(&self.paths.data_dir, &self.bounds);
        if let Some(o) = &self.overlay {
            let _ = save_overlay_bounds(&self.paths.data_dir, &o.bounds);
        }
    }
    fn capture_bounds(&mut self) {
        unsafe {
            if IsIconic(self.hwnd).as_bool() {
                return;
            }
            self.bounds.maximized = IsZoomed(self.hwnd).as_bool();
            if self.bounds.maximized {
                return;
            }
            let mut outer = RECT::default();
            let mut inner = RECT::default();
            if GetWindowRect(self.hwnd, &mut outer).is_ok()
                && GetClientRect(self.hwnd, &mut inner).is_ok()
            {
                self.bounds = WindowBounds {
                    x: outer.left,
                    y: outer.top,
                    width: (inner.right - inner.left).max(1) as u32,
                    height: (inner.bottom - inner.top).max(1) as u32,
                    maximized: false,
                };
            }
        }
    }
    fn resize(&mut self) {
        let mut r = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut r);
        }
        if r.right <= 0 || r.bottom <= 0 {
            return;
        }
        let next_dpi = (unsafe { GetDpiForWindow(self.hwnd) }).max(96) as f32 / 96.0;
        if (self.dpi - next_dpi).abs() > 0.001 {
            self.atlas.clear();
            self.dpi = next_dpi;
        }
        let nw = r.right as f32 / self.dpi;
        let nh = r.bottom as f32 / self.dpi;
        if (self.w - nw).abs() > 0.01 {
            self.needs_layout = true;
        }
        self.w = nw;
        self.h = nh;
        if let Some(t) = &self.target {
            unsafe {
                t.SetDpi(96.0 * self.dpi, 96.0 * self.dpi);
                let _ = t.Resize(&D2D_SIZE_U {
                    width: r.right as u32,
                    height: r.bottom as u32,
                });
            }
        }
        self.capture_bounds();
        self.ensure_laid();
        self.position_inputs();
        self.redraw();
    }
    fn ensure_target(&mut self) -> bool {
        if self.target.is_some() {
            return true;
        }
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            dpiX: 96.0 * self.dpi,
            dpiY: 96.0 * self.dpi,
            ..Default::default()
        };
        let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd: self.hwnd,
            pixelSize: D2D_SIZE_U {
                width: (self.w * self.dpi).round().max(1.0) as u32,
                height: (self.h * self.dpi).round().max(1.0) as u32,
            },
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        self.target = unsafe { self.factory.CreateHwndRenderTarget(&props, &hwnd_props) }.ok();
        self.target.is_some()
    }
    fn saved_anchor(&self) -> Option<Anchor> {
        self.doc()
            .and_then(|d| self.state.positions.get(&d.key))
            .and_then(|p| p.anchor)
    }
    fn ensure_laid(&mut self) {
        if !self.needs_layout || !self.ensure_target() {
            return;
        }
        let geo = self.geom();
        self.laid = if let (Some(parsed), Some(doc), Some(target)) = (
            &self.parsed,
            self.active.and_then(|i| self.docs.get(i)),
            &self.target,
        ) {
            build_layout(
                &self.text,
                target,
                &mut self.images,
                &parsed.blocks,
                &dirname(&doc.path),
                geo.content_width,
                self.state.settings.font_size,
                DocPalette::main_reader(),
                18.0,
                106.0,
            )
        } else {
            LaidOutDoc::default()
        };
        self.needs_layout = false;
        self.restore_main_position();
    }
    fn restore_main_position(&mut self) {
        let max = self.max_scroll();
        self.main_scroll = self
            .doc()
            .and_then(|d| self.state.positions.get(&d.key))
            .map(|p| {
                p.anchor
                    .and_then(|a| self.laid.resolve_anchor(a))
                    .unwrap_or(p.ratio.clamp(0.0, 1.0) * max)
            })
            .unwrap_or(0.0)
            .clamp(0.0, max);
    }
    fn store_position(&mut self, key: String, anchor: Anchor, top: f32, ratio: f32) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        self.state.positions.insert(
            key,
            ReadingPosition {
                top,
                anchor: Some(anchor),
                ratio,
                font_size: self.state.settings.font_size,
                width: self.state.settings.content_width,
                updated_at: now,
            },
        );
        self.schedule_save();
    }
    fn scroll_main(&mut self, scroll: f32) {
        if self.editing() {
            return;
        }
        let Some(key) = self.active_key() else {
            return;
        };
        let max = self.max_scroll();
        let next = scroll.clamp(0.0, max);
        if (next - self.main_scroll).abs() < 0.01 {
            return;
        }
        self.main_scroll = next;
        self.annotation_at = None;
        let anchor = self.laid.capture_anchor(next);
        self.store_position(
            key.clone(),
            anchor,
            next,
            if max > 0.0 { next / max } else { 0.0 },
        );
        if let Some(o) = &mut self.overlay {
            o.sync_same_doc_anchor(
                &key,
                anchor,
                &self.text,
                &self.factory,
                self.stroke.as_ref(),
                self.parsed.as_ref(),
                &self.state.settings,
            );
        }
        self.redraw();
    }
    fn accept_overlay_position(&mut self, key: String, anchor: Anchor) {
        // A position belongs to the file that produced it, never to whichever tab happens to be active.
        let active = self.doc().is_some_and(|d| d.key == key);
        let old = self.state.positions.get(&key);
        let max = self.max_scroll();
        let top = if active {
            self.laid
                .resolve_anchor(anchor)
                .unwrap_or(self.main_scroll)
                .clamp(0.0, max)
        } else {
            old.map_or(0.0, |p| p.top)
        };
        let ratio = if active && max > 0.0 {
            top / max
        } else {
            old.map_or(0.0, |p| p.ratio)
        };
        if old.is_some_and(|p| p.anchor == Some(anchor) && (p.top - top).abs() < 0.1) {
            return;
        }
        self.store_position(key, anchor, top, ratio);
        if active {
            self.main_scroll = top;
            self.redraw();
        }
    }
    fn flush_overlay(&mut self) {
        if let Some((key, anchor)) = self
            .overlay
            .as_ref()
            .and_then(|o| o.current_dirty_anchor(&self.state.settings))
        {
            self.accept_overlay_position(key, anchor);
        }
    }
    fn open_paths(&mut self, paths: impl IntoIterator<Item = String>, add_recent: bool) {
        let mut target = None;
        let mut failures = Vec::new();
        for p in paths {
            let key = path_key(&p);
            let index = if let Some(i) = self.docs.iter().position(|d| d.key == key) {
                i
            } else {
                match read_text_file(&p) {
                    Ok(file) => {
                        let doc = OpenDoc::from(file);
                        if let Some(i) = self.docs.iter().position(|d| d.key == doc.key) {
                            i
                        } else {
                            self.docs.push(doc);
                            self.docs.len() - 1
                        }
                    }
                    Err(e) => {
                        failures.push(format!("{}：{e}", basename(&p)));
                        continue;
                    }
                }
            };
            if add_recent {
                let d = &self.docs[index];
                self.state.recent.retain(|r| path_key(r) != d.key);
                self.state.recent.insert(0, d.path.clone());
                self.state.recent.truncate(MAX_RECENT);
            }
            target = Some(index);
        }
        if let Some(index) = target {
            self.activate(Some(index));
            self.schedule_save();
        }
        if failures.len() == 1 {
            self.toast(format!("无法打开 {}", failures[0]), true);
        } else if !failures.is_empty() {
            self.toast(format!("{} 个文件无法打开", failures.len()), true);
        }
        self.redraw();
    }
    fn activate(&mut self, index: Option<usize>) {
        if self.active == index {
            return;
        }
        self.flush_overlay();
        self.capture_draft();
        self.clear_selection();
        self.close_find();
        self.active = index;
        self.sidebar_scroll = 0.0;
        self.reparse(true);
        self.restore_editor();
        self.schedule_save();
    }
    fn reparse(&mut self, switched: bool) {
        self.images.clear();
        self.parsed = self.doc().map(|d| {
            parse_document(
                &d.content,
                d.kind,
                is_prose_text(&d.path),
                self.state.settings.render_html,
            )
        });
        self.needs_layout = true;
        self.ensure_laid();
        self.read_marks();
        self.sync_document(switched);
        if self.find_open {
            self.run_find(false);
        }
        self.redraw();
    }
    fn sync_document(&mut self, switched: bool) {
        let doc = self.doc().map(|d| OverlaySnapshot {
            doc_key: d.key.clone(),
            doc_name: d.name.clone(),
            doc_path: d.path.clone(),
            doc_kind: d.kind,
        });
        let anchor = self.saved_anchor().or_else(|| {
            self.doc()
                .map(|_| self.laid.capture_anchor(self.main_scroll))
        });
        if let Some(o) = &mut self.overlay {
            o.sync_document(
                &self.text,
                &self.factory,
                self.stroke.as_ref(),
                doc,
                self.parsed.as_ref(),
                anchor,
                &self.state.settings,
                switched,
            );
        }
        self.arm_frames();
    }
    fn close_document(&mut self, index: usize) {
        let Some(d) = self.docs.get(index) else {
            return;
        };
        let key = d.key.clone();
        let name = d.name.clone();
        if self.active == Some(index) {
            self.capture_draft();
        }
        if self
            .drafts
            .get(&key)
            .is_some_and(|x| normalize_lines(&x.text) != normalize_lines(&self.docs[index].content))
            && !platform::prompt_discard_draft(self.hwnd, &name)
        {
            return;
        }
        self.drafts.remove(&key);
        if self.active == Some(index) {
            self.flush_overlay();
            self.close_find();
            self.clear_selection();
            self.active = None;
            self.docs.remove(index);
            if self.docs.is_empty() {
                self.reparse(true);
                self.restore_editor();
            } else {
                self.activate(Some(index.min(self.docs.len() - 1)));
            }
        } else {
            self.docs.remove(index);
            self.active = self.active.map(|i| if index < i { i - 1 } else { i });
        }
        if !self.state.settings.remember_positions {
            self.state.positions.remove(&key);
        }
        self.schedule_save();
        self.redraw();
    }
    fn check_doc(&mut self, index: usize, force: bool) {
        let Some(d) = self.docs.get(index) else {
            return;
        };
        if self.drafts.contains_key(&d.key) {
            return;
        }
        let stat = file_stat(&d.path);
        if !stat.exists {
            if !d.missing {
                self.docs[index].missing = true;
                self.redraw();
            }
            return;
        }
        if !force && !d.missing && stat.modified == d.modified && stat.size == d.size {
            return;
        }
        match read_text_file(&d.path) {
            Ok(f) => {
                if self.active == Some(index) {
                    self.flush_overlay();
                    self.clear_selection();
                }
                self.docs[index] = f.into();
                if self.active == Some(index) {
                    self.reparse(false);
                }
                if force {
                    self.toast("已重新载入当前文件", false);
                }
            }
            Err(e) if force => self.toast(format!("重新载入失败：{e}"), true),
            _ => {}
        }
    }

    fn read_marks(&mut self) {
        self.marks.clear();
        self.mark_read_failed = false;
        let (Some(key), Some(parsed)) = (self.active_key(), self.parsed.as_ref()) else {
            return;
        };
        let list = match load_marks(&self.paths.data_dir, &key) {
            Ok(v) => v,
            Err(e) => {
                self.mark_read_failed = true;
                self.toast(format!("批注无法读取：{e}"), true);
                return;
            }
        };
        if list.is_empty() {
            return;
        }
        let units: Vec<_> = parsed.text_blocks.iter().map(|b| b.text.clone()).collect();
        self.marks = list
            .into_iter()
            .map(|m| {
                let hits = m
                    .quotes
                    .iter()
                    .filter_map(|q| locate_quote(&units, q))
                    .collect();
                (m, hits)
            })
            .collect();
    }
    fn clear_selection(&mut self) {
        self.selection.clear();
        self.select_from = None;
        self.select_base.clear();
        self.annotation_at = None;
        self.mark_id = None;
        self.note_open = false;
        unsafe {
            if !self.child_note.0.is_null() {
                let _ = ShowWindow(self.child_note, SW_HIDE);
            }
        }
    }
    fn selected_text(&self) -> String {
        self.parsed
            .as_ref()
            .map(|d| {
                self.selection
                    .iter()
                    .filter_map(|s| {
                        d.text_blocks
                            .get(s.block)
                            .map(|b| utf16_slice(&b.text, s.start, s.end))
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default()
    }
    fn update_mark(&mut self, action: &Hit) {
        let (Some(key), Some(parsed)) = (self.active_key(), self.parsed.as_ref()) else {
            return;
        };
        if self.mark_read_failed {
            self.toast("请先解决批注文件读取问题，原批注未改动", true);
            return;
        }
        let existing = self
            .mark_id
            .as_ref()
            .and_then(|id| self.marks.iter().find(|(m, _)| &m.id == id))
            .map(|(m, _)| m.clone());
        if *action == Hit::AnnotationNote && !self.note_open {
            if self.ensure_input(ID_NOTE) {
                self.note_open = true;
                set_text(
                    self.child_note,
                    existing.as_ref().map(|m| m.note.as_str()).unwrap_or(""),
                );
                self.position_inputs();
                unsafe {
                    SetFocus(Some(self.child_note)).ok();
                }
            }
            return;
        }
        let units: Vec<_> = parsed.text_blocks.iter().map(|b| b.text.clone()).collect();
        let mut mark = existing.unwrap_or_else(|| Mark {
            id: new_mark_id(),
            quotes: self
                .selection
                .iter()
                .filter_map(|s| quote_slice(&units, *s))
                .collect(),
            line: false,
            highlight: false,
            note: String::new(),
        });
        let mut list: Vec<_> = self
            .marks
            .iter()
            .filter(|(m, _)| m.id != mark.id)
            .map(|(m, _)| m.clone())
            .collect();
        match action {
            Hit::AnnotationLine => mark.line = !mark.line,
            Hit::AnnotationHighlight => mark.highlight = !mark.highlight,
            Hit::AnnotationNote => mark.note = window_text(self.child_note).trim().to_owned(),
            Hit::AnnotationDelete => {}
            _ => return,
        }
        if *action != Hit::AnnotationDelete
            && !mark.quotes.is_empty()
            && (mark.line || mark.highlight || !mark.note.is_empty())
        {
            list.push(mark);
        }
        match save_marks(&self.paths.data_dir, &key, &list) {
            Ok(()) => {
                self.clear_selection();
                self.read_marks();
                unsafe {
                    SetFocus(Some(self.hwnd)).ok();
                }
            }
            Err(e) => self.toast(format!("批注未保存：{e}"), true),
        }
        self.redraw();
    }

    fn ensure_input(&mut self, id: usize) -> bool {
        let current = match id {
            ID_FIND => self.child_find,
            ID_EDITOR => self.child_edit,
            _ => self.child_note,
        };
        if !current.0.is_null() {
            return true;
        }
        let multi = id != ID_FIND;
        let style = WS_CHILD
            | WS_TABSTOP
            | WINDOW_STYLE(
                ES_LEFT as u32
                    | ES_AUTOVSCROLL as u32
                    | if multi {
                        ES_MULTILINE as u32 | ES_WANTRETURN as u32
                    } else {
                        ES_AUTOHSCROLL as u32
                    },
            )
            | if multi { WS_VSCROLL } else { WINDOW_STYLE(0) };
        let hinst = unsafe { GetModuleHandleW(None).ok().map(Into::into) };
        let control = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("EDIT"),
                w!(""),
                style,
                0,
                0,
                0,
                0,
                Some(self.hwnd),
                Some(HMENU(id as *mut _)),
                hinst,
                None,
            )
        }
        .unwrap_or_default();
        if control.0.is_null() {
            self.toast("无法创建文字输入框", true);
            return false;
        }
        match id {
            ID_FIND => self.child_find = control,
            ID_EDITOR => self.child_edit = control,
            _ => self.child_note = control,
        };
        unsafe {
            send(
                control,
                EDIT_LIMIT,
                if id == ID_EDITOR {
                    MAX_FILE_BYTES as usize
                } else {
                    4096
                },
                0,
            );
        }
        self.font_stamp = (0.0, 0.0);
        true
    }
    fn position_inputs(&mut self) {
        let geo = self.geom();
        let stamp = (self.dpi, self.state.settings.font_size);
        if self.font_stamp != stamp {
            let previous = self.font;
            let name = to_wide(&self.text.mono_font);
            self.font = unsafe {
                CreateFontW(
                    -(self.state.settings.font_size * self.dpi).round() as i32,
                    0,
                    0,
                    0,
                    400,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    CLEARTYPE_QUALITY,
                    0,
                    PCWSTR(name.as_ptr()),
                )
            };
            for control in [self.child_find, self.child_edit, self.child_note] {
                if !control.0.is_null() {
                    unsafe {
                        send(control, WM_SETFONT, self.font.0 as usize, 1);
                    }
                }
            }
            if !previous.0.is_null() {
                unsafe {
                    let _ = DeleteObject(previous.into());
                }
            }
            self.font_stamp = stamp;
        }
        let show_find = self.find_open && !self.settings_open;
        let show_editor = self.editing() && !self.settings_open;
        let note = self.annotation_at.map(|(x, y)| {
            let left = (x - 130.0).clamp(
                geo.reader.left + 6.0,
                (geo.reader.right - 276.0).max(geo.reader.left + 6.0),
            );
            let top = if y + 115.0 < geo.reader.bottom {
                y + 17.0
            } else {
                (y - 143.0).max(geo.reader.top + 10.0)
            };
            D2D_RECT_F {
                left,
                top,
                right: left + 260.0,
                bottom: top + 78.0,
            }
        });
        unsafe {
            position_control(self.child_find, geo.find_input, self.dpi, show_find);
            position_control(self.child_edit, geo.editor, self.dpi, show_editor);
            position_control(
                self.child_note,
                note.unwrap_or_default(),
                self.dpi,
                self.note_open && !self.settings_open,
            );
        }
    }
    fn open_find(&mut self) {
        if self.doc().is_none()
            || self.editing()
            || self.settings_open
            || !self.ensure_input(ID_FIND)
        {
            return;
        }
        self.find_open = true;
        self.position_inputs();
        self.restore_main_position();
        unsafe {
            SetFocus(Some(self.child_find)).ok();
            send(self.child_find, EDIT_SEL_SET, 0, -1);
        }
        self.redraw();
    }
    fn close_find(&mut self) {
        if !self.find_open {
            return;
        }
        self.find_open = false;
        self.find_hits.clear();
        self.find_current = None;
        set_text(self.child_find, "");
        self.position_inputs();
        self.redraw();
    }
    fn run_find(&mut self, jump: bool) {
        if !self.find_open {
            return;
        }
        let query = window_text(self.child_find);
        self.find_hits = self
            .parsed
            .as_ref()
            .map(|p| search_document(p, &query))
            .unwrap_or_default();
        self.find_current = (!self.find_hits.is_empty()).then_some(0);
        if jump {
            self.reveal_match();
        }
        self.redraw();
    }
    fn reveal_match(&mut self) {
        let Some(m) = self.find_current.and_then(|i| self.find_hits.get(i)) else {
            return;
        };
        let item = self
            .laid
            .text_range_rects(m.text_block_id, m.start_u16, m.end_u16)
            .first()
            .copied();
        if let Some(r) = item {
            let v = self.geom().reader;
            let h = v.bottom - v.top;
            if r.top < self.main_scroll + 8.0 || r.bottom > self.main_scroll + h - 8.0 {
                self.scroll_main(r.top - h * 0.4);
            }
        }
    }
    fn next_match(&mut self, delta: isize) {
        if self.find_hits.is_empty() {
            return;
        }
        self.find_current = Some(
            (self.find_current.unwrap_or(0) as isize + delta)
                .rem_euclid(self.find_hits.len() as isize) as usize,
        );
        self.reveal_match();
        self.redraw();
    }
    fn capture_draft(&mut self) {
        let Some(key) = self.active_key() else {
            return;
        };
        if let Some(d) = self.drafts.get_mut(&key) {
            d.text = normalize_lines(&window_text(self.child_edit));
            unsafe {
                send(
                    self.child_edit,
                    EDIT_SEL_GET,
                    &mut d.sel_start as *mut _ as usize,
                    &mut d.sel_end as *mut _ as isize,
                );
                d.first_line = send(self.child_edit, EDIT_FIRST_VISIBLE_LINE, 0, 0).0 as i32;
            }
        }
    }
    fn restore_editor(&mut self) {
        self.editor_dirty = false;
        if let Some(d) = self.active_key().and_then(|k| self.drafts.get(&k)) {
            let text = d.text.replace('\n', "\r\n");
            set_text(self.child_edit, &text);
            unsafe {
                send(
                    self.child_edit,
                    EDIT_SEL_SET,
                    d.sel_start as usize,
                    d.sel_end as isize,
                );
                send(self.child_edit, EDIT_SCROLL_CARET, 0, 0);
                let current = send(self.child_edit, EDIT_FIRST_VISIBLE_LINE, 0, 0).0;
                send(
                    self.child_edit,
                    EDIT_LINE_SCROLL,
                    0,
                    d.first_line as isize - current,
                );
            }
            self.editor_dirty = self
                .doc()
                .is_some_and(|f| normalize_lines(&f.content) != d.text);
        } else if !self.child_edit.0.is_null() {
            set_text(self.child_edit, "");
        }
        self.position_inputs();
    }
    fn toggle_editor(&mut self) {
        let Some(key) = self.active_key() else {
            return;
        };
        if self.settings_open {
            return;
        }
        if self.drafts.contains_key(&key) {
            self.capture_draft();
            let d = self.doc().unwrap();
            let draft = &self.drafts[&key];
            let dirty = normalize_lines(&d.content) != draft.text;
            if dirty && !platform::prompt_discard_draft(self.hwnd, &d.name) {
                return;
            }
            let first = unsafe {
                send(
                    self.child_edit,
                    EDIT_LINE_INDEX,
                    draft.first_line as usize,
                    0,
                )
                .0
                .max(0) as usize
            };
            let crlf = draft.text.replace('\n', "\r\n");
            let offset = utf16_to_byte_index(&crlf, first).unwrap_or(0);
            let line = crlf[..offset].bytes().filter(|&b| b == b'\n').count();
            let byte = source_line_byte(&d.content, line);
            let idx = self
                .parsed
                .as_ref()
                .map(|p| block_for_source_offset(p, byte))
                .unwrap_or(0);
            self.drafts.remove(&key);
            self.restore_editor();
            if let Some(y) = self.laid.resolve_anchor(Anchor { i: idx, f: 0.0 }) {
                self.scroll_main(y);
            }
            unsafe {
                SetFocus(Some(self.hwnd)).ok();
            }
        } else if self.ensure_input(ID_EDITOR) {
            let d = self.doc().unwrap();
            let a = self.laid.capture_anchor(self.main_scroll);
            let source = self
                .parsed
                .as_ref()
                .and_then(|p| p.blocks.get(a.i))
                .and_then(|b| b.source_range());
            let position = source.map_or(0, |r| {
                let byte = (r.start + ((r.end - r.start) as f32 * a.f.clamp(0.0, 1.0)) as usize)
                    .min(d.content.len());
                let mut boundary = byte;
                while !d.content.is_char_boundary(boundary) {
                    boundary -= 1;
                }
                normalize_lines(&d.content[..boundary])
                    .replace('\n', "\r\n")
                    .encode_utf16()
                    .count()
            });
            let draft = Draft {
                text: normalize_lines(&d.content),
                revision: d.revision.clone(),
                sel_start: position as u32,
                sel_end: position as u32,
                first_line: 0,
            };
            self.clear_selection();
            self.close_find();
            self.drafts.insert(key, draft);
            self.restore_editor();
            unsafe {
                let line = send(self.child_edit, EDIT_LINE_FROM_CHAR, position, 0).0;
                let first = send(self.child_edit, EDIT_FIRST_VISIBLE_LINE, 0, 0).0;
                send(self.child_edit, EDIT_LINE_SCROLL, 0, line - first);
                SetFocus(Some(self.child_edit)).ok();
            }
        }
        self.redraw();
    }
    fn save_editor(&mut self) {
        self.capture_draft();
        let (Some(key), Some(index)) = (self.active_key(), self.active) else {
            return;
        };
        let Some(draft) = self.drafts.get_mut(&key) else {
            return;
        };
        if normalize_lines(&self.docs[index].content) == draft.text {
            return;
        }
        match save_document(&self.docs[index].path, &draft.revision, &draft.text) {
            Ok(f) => {
                draft.revision = f.revision.clone();
                self.docs[index] = f.into();
                self.editor_dirty = false;
                self.reparse(false);
                self.toast("已保存原文", false);
            }
            Err(e) => self.toast(e, true),
        }
    }
    fn toggle_settings(&mut self) {
        self.settings_open = !self.settings_open;
        if self.settings_open {
            self.settings_scroll = 0.0;
            self.clear_selection();
        } else {
            self.finish_recording(None);
        }
        self.hovered = None;
        self.pressed = None;
        self.position_inputs();
        unsafe {
            SetFocus(Some(self.hwnd)).ok();
        }
        self.redraw();
    }
    fn apply_hotkeys(&mut self) {
        if let Some(manager) = &self.hotkeys {
            self.hotkey_errors = manager.apply_bindings(
                &effective_hotkeys(&self.state.settings),
                self.overlay_visible(),
            );
        }
    }
    fn finish_recording(&mut self, value: Option<String>) {
        if let Some((action, _)) = self.recording.take() {
            self.recording_menu = false;
            if let Some(value) = value {
                self.state
                    .settings
                    .hotkey_enabled
                    .set(action, !value.is_empty());
                self.state.settings.hotkeys.set(action, value);
                self.apply_hotkeys();
                self.schedule_save();
            }
            if let Some(manager) = &self.hotkeys {
                manager.set_suspended(false);
            }
            self.redraw();
        }
    }
    fn recording_key(&mut self, msg: u32, vk: u32, lparam: LPARAM) -> bool {
        let Some((action, preview)) = &mut self.recording else {
            return false;
        };
        let action = *action;
        let scan = ((lparam.0 >> 16) & 0xff) as u32;
        let ext = lparam.0 & (1 << 24) != 0;
        let (ctrl, alt, shift, win) =
            (down(0x11), down(0x12), down(0x10), down(0x5b) || down(0x5c));
        let result = if msg == WM_KEYUP || msg == WM_SYSKEYUP {
            if vk == 0x5d && self.recording_menu {
                record_hotkey_key_up(vk, scan, ext, ctrl, alt, shift, win, true, action)
            } else {
                return true;
            }
        } else {
            if lparam.0 & (1 << 30) != 0 {
                return true;
            }
            let result = record_hotkey_key(
                vk,
                scan,
                ext,
                ctrl,
                alt,
                shift,
                win,
                self.recording_menu,
                action,
            );
            if vk == 0x5d {
                self.recording_menu = true;
            }
            result
        };
        match result {
            RecordOutcome::Pending(p) => {
                *preview = p;
                self.redraw();
            }
            RecordOutcome::Done(s) => self.finish_recording(Some(s)),
            RecordOutcome::Clear => self.finish_recording(Some(String::new())),
            RecordOutcome::Cancel => self.finish_recording(None),
            RecordOutcome::Error(s) => {
                self.local_hotkey_error = Some((action, s));
                self.finish_recording(None);
            }
        }
        true
    }
    fn font_size(&mut self, value: f32) {
        let value = value.round().clamp(FONT_MIN, FONT_MAX);
        if self.state.settings.font_size == value {
            return;
        }
        self.state.settings.font_size = value;
        self.needs_layout = true;
        self.ensure_laid();
        self.position_inputs();
        self.schedule_save();
        self.redraw();
    }
    fn settings_action(&mut self, hit: SettingsHit) {
        match hit {
            SettingsHit::Close | SettingsHit::Backdrop => self.toggle_settings(),
            SettingsHit::CloseAction(v) => self.state.settings.close_action = v,
            SettingsHit::ToggleRestore => {
                self.state.settings.restore_last_session = !self.state.settings.restore_last_session
            }
            SettingsHit::ToggleRemember => {
                self.state.settings.remember_positions = !self.state.settings.remember_positions
            }
            SettingsHit::ResetFont => self.font_size(16.0),
            SettingsHit::ContentWidth(v) => {
                self.state.settings.content_width = v;
                self.needs_layout = true;
                self.ensure_laid();
                self.position_inputs();
            }
            SettingsHit::ToggleRenderHtml => {
                self.flush_overlay();
                self.clear_selection();
                self.state.settings.render_html = !self.state.settings.render_html;
                self.reparse(false);
            }
            SettingsHit::OverlayToggle => self.toggle_overlay(),
            SettingsHit::ToggleOverlayBlur => {
                self.state.settings.overlay_blur = !self.state.settings.overlay_blur;
                self.overlay_style();
            }
            SettingsHit::OverlayFont(v) => {
                self.state.settings.overlay_font_size = v;
                self.overlay_style();
            }
            SettingsHit::OverlayView(v) => {
                self.flush_overlay();
                self.state.settings.overlay_view = v;
                self.overlay_style();
            }
            SettingsHit::CardSplit(v) => {
                self.flush_overlay();
                self.state.settings.overlay_card_split = v;
                self.overlay_style();
            }
            SettingsHit::ToggleAutoAdvance => {
                self.state.settings.overlay_auto_advance = !self.state.settings.overlay_auto_advance
            }
            SettingsHit::HotkeyRecord(action) => {
                self.finish_recording(None);
                self.local_hotkey_error = None;
                self.recording = Some((action, String::new()));
                if let Some(manager) = &self.hotkeys {
                    manager.set_suspended(true);
                }
            }
            SettingsHit::HotkeyToggle(action) => {
                let s = &mut self.state.settings.hotkey_enabled;
                s.set(action, !*s.get(action));
                self.apply_hotkeys();
                self.overlay_style();
            }
            SettingsHit::ResetOverlayHotkeys => {
                self.local_hotkey_error = None;
                for a in HotkeyAction::OVERLAY_ACTIONS {
                    self.state
                        .settings
                        .hotkeys
                        .set(a, a.default_binding().to_owned());
                    self.state.settings.hotkey_enabled.set(a, true);
                }
                self.apply_hotkeys();
                self.overlay_style();
            }
            SettingsHit::ToggleAutoReload => {
                self.state.settings.auto_reload = !self.state.settings.auto_reload
            }
            SettingsHit::OpenDataDir => platform::open_folder_in_explorer(&self.paths.data_dir),
            SettingsHit::KnobFont { .. } | SettingsHit::KnobOpacity { .. } => {}
        }
        self.schedule_save();
        self.redraw();
    }
    fn knob(&mut self, hit: &Hit, x: f32, y: f32) -> bool {
        match hit {
            Hit::SettingsItem(SettingsHit::KnobFont { cx, cy }) => self.font_size(
                knob_value_from_point(*cx, *cy, x, y, FONT_MIN as i32, FONT_MAX as i32, 1) as f32,
            ),
            Hit::SettingsItem(SettingsHit::KnobOpacity { cx, cy }) => {
                self.opacity(knob_value_from_point(*cx, *cy, x, y, 0, 100, 5) as f32 / 100.0)
            }
            _ => return false,
        }
        true
    }
    fn opacity(&mut self, alpha: f32) {
        let alpha = alpha.clamp(0.0, 1.0);
        if (alpha - self.state.settings.overlay_opacity).abs() > 0.001 {
            self.state.settings.overlay_opacity = alpha;
            self.overlay_style();
            self.schedule_save();
            self.redraw();
        }
    }
    fn overlay_visible(&self) -> bool {
        self.overlay.as_ref().is_some_and(|o| o.visible)
    }
    fn ensure_overlay(&mut self) -> bool {
        if self.overlay.is_some() {
            return true;
        }
        match OverlayController::create(
            self.hwnd,
            load_overlay_bounds(&self.paths.data_dir),
            &self.state.settings,
        ) {
            Ok(o) => {
                self.overlay = Some(o);
                self.sync_document(true);
                true
            }
            Err(e) => {
                self.toast(e, true);
                false
            }
        }
    }
    fn overlay_style(&mut self) {
        if let Some(o) = &mut self.overlay {
            o.sync_style(
                &self.text,
                &self.factory,
                self.stroke.as_ref(),
                self.parsed.as_ref(),
                &self.state.settings,
            );
        }
        self.arm_frames();
        self.redraw();
    }
    fn overlay_visibility_changed(&mut self) {
        if let Some(k) = &self.hotkeys {
            k.set_overlay_visible(self.overlay_visible());
        }
        if !self.overlay_visible() {
            if let Some(o) = &self.overlay {
                let _ = save_overlay_bounds(&self.paths.data_dir, &o.bounds);
            }
        }
        self.arm_frames();
        self.redraw();
    }
    fn toggle_overlay(&mut self) {
        if !self.ensure_overlay() {
            return;
        }
        let (changed, pos) = self.overlay.as_mut().unwrap().toggle_pinned(
            &self.text,
            &self.factory,
            self.stroke.as_ref(),
            &self.state.settings,
        );
        if let Some((key, anchor)) = pos {
            self.accept_overlay_position(key, anchor);
        }
        if changed {
            self.overlay_visibility_changed();
        }
    }
    fn overlay_event(&mut self, id: usize, data: isize) {
        if let Some(o) = &mut self.overlay {
            match id {
                OVERLAY_EVT_WHEEL => {
                    let p = o.handle_wheel(
                        data as i32,
                        &self.text,
                        &self.factory,
                        self.stroke.as_ref(),
                        &self.state.settings,
                    );
                    if let Some((k, a)) = p {
                        self.accept_overlay_position(k, a);
                    }
                }
                OVERLAY_EVT_BOUNDS => o.handle_bounds_changed(
                    &self.text,
                    &self.factory,
                    self.stroke.as_ref(),
                    self.parsed.as_ref(),
                    &self.state.settings,
                ),
                _ => {}
            }
        }
    }
    fn hotkey(&mut self, action: HotkeyAction, pressed: bool) {
        if self.recording.is_some() {
            return;
        }
        match action {
            HotkeyAction::ShowMain if pressed => {
                platform::show_main_window(self.hwnd);
                self.resize();
            }
            HotkeyAction::Peek => {
                if !pressed && self.overlay.is_none() {
                    return;
                }
                if !self.ensure_overlay() {
                    return;
                }
                let (changed, pos) = self.overlay.as_mut().unwrap().handle_peek_key(
                    pressed,
                    &self.text,
                    &self.factory,
                    self.stroke.as_ref(),
                    &self.state.settings,
                );
                if let Some((k, a)) = pos {
                    self.accept_overlay_position(k, a);
                }
                if changed {
                    self.overlay_visibility_changed();
                }
            }
            HotkeyAction::Adjust if pressed => {
                if self.ensure_overlay() {
                    let changed = self.overlay.as_mut().unwrap().handle_adjust_key(
                        &self.text,
                        &self.factory,
                        self.stroke.as_ref(),
                        &self.state.settings,
                    );
                    if changed {
                        self.overlay_visibility_changed();
                    }
                }
            }
            HotkeyAction::ToggleView if pressed && self.overlay_visible() => {
                let v = if self.state.settings.overlay_view == PeekView::Card {
                    PeekView::Scroll
                } else {
                    PeekView::Card
                };
                self.settings_action(SettingsHit::OverlayView(v));
            }
            action => {
                if let Some(o) = &mut self.overlay {
                    let p = o.handle_nav(
                        action,
                        pressed,
                        &self.text,
                        &self.factory,
                        self.stroke.as_ref(),
                        &self.state.settings,
                    );
                    if let Some((k, a)) = p {
                        self.accept_overlay_position(k, a);
                    }
                }
            }
        }
        self.arm_frames();
    }
    fn arm_frames(&mut self) {
        let active = self.anim.has_active()
            || self
                .overlay
                .as_ref()
                .is_some_and(OverlayController::needs_tick);
        if active && !self.frame_armed {
            unsafe {
                SetTimer(Some(self.hwnd), TIMER_FRAME, 16, None);
            }
            self.frame_armed = true;
        } else if !active && self.frame_armed {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_FRAME);
            }
            self.frame_armed = false;
        }
    }
    fn timer(&mut self, id: usize) {
        match id {
            TIMER_FRAME => {
                if self.anim.has_active() {
                    self.anim.tick();
                    self.redraw();
                }
                if let Some(o) = &mut self.overlay {
                    let p = o.tick(
                        &self.text,
                        &self.factory,
                        self.stroke.as_ref(),
                        &self.state.settings,
                    );
                    if let Some((k, a)) = p {
                        self.accept_overlay_position(k, a);
                    }
                }
                self.arm_frames();
            }
            TIMER_SAVE => self.save_state(),
            TIMER_RELOAD => {
                let image_generation = crate::image_bytes::generation();
                if image_generation != self.image_generation {
                    self.image_generation = image_generation;
                    self.flush_overlay();
                    self.needs_layout = true;
                    self.ensure_laid();
                    self.sync_document(false);
                    self.redraw();
                }
                if self.state.settings.auto_reload
                    && (self.overlay_visible()
                        || (unsafe {
                            IsWindowVisible(self.hwnd).as_bool() && !IsIconic(self.hwnd).as_bool()
                        }))
                {
                    if let Some(i) = self.active {
                        self.check_doc(i, false);
                    }
                }
            }
            TIMER_FIND => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), TIMER_FIND);
                }
                self.run_find(true);
            }
            TIMER_TOAST => {
                let n = self.toasts.len();
                self.toasts.retain(|(_, _, t)| *t > Instant::now());
                let copied = self.copied.is_some_and(|(_, t)| t <= Instant::now());
                if copied {
                    self.copied = None;
                }
                if n != self.toasts.len() || copied {
                    self.redraw();
                }
                if self.toasts.is_empty() && self.copied.is_none() {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_TOAST);
                    }
                }
            }
            _ => {}
        }
    }
    fn paint(&mut self) {
        if !self.ensure_target() {
            return;
        }
        self.ensure_laid();
        let target = self.target.as_ref().unwrap();
        let rt: &ID2D1RenderTarget = target;
        let geo = self.geom();
        let current_copy = if rect_contains(geo.reader, self.pointer.0, self.pointer.1) {
            self.laid
                .hit_test_code_copy(
                    self.pointer.0 - geo.content_x,
                    self.pointer.1 - geo.reader.top + self.main_scroll,
                )
                .map(|b| b.block_index)
        } else {
            None
        };
        let extras = DocRenderExtras {
            marks: &self.marks,
            selection: &self.selection,
            find_matches: &self.find_hits,
            find_current: self.find_current,
            hovered_copy_block: current_copy,
            copied_block: self.copied.map(|(i, _)| i),
        };
        let toasts: Vec<_> = self
            .toasts
            .iter()
            .map(|(s, w, _)| (s.clone(), *w))
            .collect();
        let find_status = if let Some(i) = self.find_current {
            format!("{} / {}", i + 1, self.find_hits.len())
        } else if self.find_open && !window_text(self.child_find).trim().is_empty() {
            "无匹配".to_owned()
        } else {
            String::new()
        };
        let editing = self.editing();
        let overlay_visible = self.overlay_visible();
        let maximized = unsafe { IsZoomed(self.hwnd).as_bool() };
        let grabbing_knob = match &self.pressed {
            Some(Hit::SettingsItem(SettingsHit::KnobFont { .. })) => Some(1),
            Some(Hit::SettingsItem(SettingsHit::KnobOpacity { .. })) => Some(2),
            _ => None,
        };
        let scene = Scene {
            settings: &self.state.settings,
            paths: &self.paths,
            docs: &self.docs,
            active: self.active,
            recent: &self.state.recent,
            parsed: self.parsed.as_ref(),
            laid: &self.laid,
            extras: Some(&extras),
            main_scroll: self.main_scroll,
            sidebar_scroll: self.sidebar_scroll,
            settings_scroll: self.settings_scroll,
            settings_open: self.settings_open,
            editing,
            dirty: self.editor_dirty,
            find_open: self.find_open,
            find_status: &find_status,
            toasts: &toasts,
            hotkey_errors: &self.hotkey_errors,
            recording: self.recording.clone(),
            local_hk_err: self.local_hotkey_error.clone(),
            hovered: self.hovered.as_ref(),
            pressed: self.pressed.as_ref(),
            grabbing_knob,
            annotation_at: self.annotation_at,
            annotation_existing: self.mark_id.is_some(),
            maximized,
            overlay_visible,
        };
        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&COL_BG));
        }
        let out = view::draw(
            rt,
            &self.factory,
            self.stroke.as_ref(),
            &self.text,
            &mut self.atlas,
            &mut self.anim,
            self.dpi,
            self.w,
            self.h,
            &scene,
        );
        self.hits = out.hits;
        self.sidebar_max = out.sidebar_max;
        self.settings_max = out.settings_max;
        if unsafe { rt.EndDraw(None, None) }.is_err() {
            self.target = None;
            self.atlas.clear();
            self.images.clear();
            self.needs_layout = true;
            self.redraw();
        }
        self.arm_frames();
    }
    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        self.hits
            .iter()
            .rev()
            .find(|(r, _)| rect_contains(*r, x, y))
            .map(|(_, h)| h.clone())
    }
    fn open_dialog(&mut self) {
        let files = platform::open_file_dialog(self.hwnd);
        self.open_paths(files, true);
    }
    fn action(&mut self, hit: Hit) {
        match hit {
            Hit::Sidebar => {
                self.state.settings.sidebar_collapsed = !self.state.settings.sidebar_collapsed;
                self.needs_layout = true;
                self.ensure_laid();
                self.position_inputs();
                self.schedule_save();
            }
            Hit::Open => self.open_dialog(),
            Hit::Edit => self.toggle_editor(),
            Hit::Save => self.save_editor(),
            Hit::Find => {
                if self.find_open {
                    self.close_find();
                } else {
                    self.open_find();
                }
            }
            Hit::FontMinus => self.font_size(self.state.settings.font_size - 1.0),
            Hit::FontReset => self.font_size(16.0),
            Hit::FontPlus => self.font_size(self.state.settings.font_size + 1.0),
            Hit::Settings => self.toggle_settings(),
            Hit::Overlay => self.toggle_overlay(),
            Hit::Minimize => unsafe {
                let _ = ShowWindow(self.hwnd, SW_MINIMIZE);
            },
            Hit::Maximize => {
                unsafe {
                    let _ = ShowWindow(
                        self.hwnd,
                        if IsZoomed(self.hwnd).as_bool() {
                            SW_RESTORE
                        } else {
                            SW_MAXIMIZE
                        },
                    );
                }
                self.resize();
            }
            Hit::Close => self.request_close(false),
            Hit::Files | Hit::Outline => {
                self.state.settings.sidebar_tab = if hit == Hit::Files {
                    SidebarTab::Files
                } else {
                    SidebarTab::Outline
                };
                self.sidebar_scroll = 0.0;
                self.schedule_save();
            }
            Hit::Doc(i) => self.activate(Some(i)),
            Hit::CloseDoc(i) => self.close_document(i),
            Hit::Recent(i) => {
                if let Some(p) = self.state.recent.get(i).cloned() {
                    self.open_paths([p], true);
                }
            }
            Hit::RemoveRecent(i) => {
                if i < self.state.recent.len() {
                    self.state.recent.remove(i);
                    self.schedule_save();
                }
            }
            Hit::ClearRecent => {
                self.state.recent.clear();
                self.schedule_save();
            }
            Hit::Heading(i) => {
                let y = self
                    .parsed
                    .as_ref()
                    .and_then(|p| p.outline.get(i))
                    .and_then(|h| self.laid.heading_y_by_id(&h.id));
                if let Some(y) = y {
                    self.scroll_main(y);
                }
            }
            Hit::FindPrev => self.next_match(-1),
            Hit::FindNext => self.next_match(1),
            Hit::FindClose => self.close_find(),
            Hit::AnnotationCopy => {
                if !platform::copy_text_to_clipboard(self.hwnd, &self.selected_text()) {
                    self.toast("未能复制选区，请重试", true);
                }
            }
            Hit::AnnotationLine
            | Hit::AnnotationHighlight
            | Hit::AnnotationNote
            | Hit::AnnotationDelete => self.update_mark(&hit),
            Hit::SettingsItem(h) => self.settings_action(h),
            Hit::Progress => {}
        }
        self.redraw();
    }
    fn wheel(&mut self, x: f32, y: f32, delta: f32) {
        let steps = delta / 120.0;
        if self.settings_open {
            match self.hit_at(x, y) {
                Some(Hit::SettingsItem(SettingsHit::KnobFont { .. })) => {
                    self.font_size(self.state.settings.font_size + steps.signum())
                }
                Some(Hit::SettingsItem(SettingsHit::KnobOpacity { .. })) => {
                    self.opacity(self.state.settings.overlay_opacity + 0.05 * steps.signum())
                }
                _ => {
                    self.settings_scroll =
                        (self.settings_scroll - steps * 74.0).clamp(0.0, self.settings_max);
                    self.redraw();
                }
            }
        } else if rect_contains(self.geom().sidebar, x, y) && !self.state.settings.sidebar_collapsed
        {
            self.sidebar_scroll = (self.sidebar_scroll - steps * 78.0).clamp(0.0, self.sidebar_max);
            self.redraw();
        } else if down(0x11) {
            self.font_size(self.state.settings.font_size + steps.signum());
        } else {
            self.scroll_main(self.main_scroll - steps * 84.0);
        }
    }
    fn text_hit(&self, x: f32, y: f32, nearest: bool) -> Option<TextHit> {
        let g = self.geom();
        let (dx, dy) = (x - g.content_x, y - g.reader.top + self.main_scroll);
        if nearest {
            self.laid.hit_test_nearest(dx, dy)
        } else {
            self.laid.hit_test(dx, dy)
        }
    }
    fn drag_select(&mut self, x: f32, y: f32) {
        let Some(from) = self.select_from.clone() else {
            return;
        };
        let r = self.geom().reader;
        if y < r.top {
            self.scroll_main(self.main_scroll - 22.0);
        } else if y > r.bottom {
            self.scroll_main(self.main_scroll + 22.0);
        }
        let Some(to) = self.text_hit(x, y.clamp(r.top + 1.0, r.bottom - 1.0), true) else {
            return;
        };
        let Some(p) = &self.parsed else {
            return;
        };
        let a = (from.text_block_id, from.offset_u16);
        let b = (to.text_block_id, to.offset_u16);
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        let mut slices = self.select_base.clone();
        for i in a.0..=b.0 {
            let Some(tb) = p.text_blocks.get(i) else {
                continue;
            };
            let start = if i == a.0 { a.1 } else { 0 };
            let end = if i == b.0 { b.1 } else { tb.utf16_len };
            if end > start {
                slices.push(Slice {
                    block: i,
                    start,
                    end,
                });
            }
        }
        self.selection = sorted_slices(&slices);
        self.redraw();
    }
    fn seek(&mut self, x: f32) {
        let r = self.geom().progress;
        self.scroll_main(
            ((x - r.left) / (r.right - r.left).max(1.0)).clamp(0.0, 1.0) * self.max_scroll(),
        );
    }
    fn seek_scrollbar(&mut self, y: f32) {
        let r = self.geom().reader;
        let h = (r.bottom - r.top - 8.0).max(1.0);
        let thumb =
            (h * (r.bottom - r.top) / self.laid.total_height.max(h)).clamp(24.0_f32.min(h), h);
        self.scroll_main(
            ((y - r.top - 4.0 - thumb * 0.5) / (h - thumb).max(1.0)).clamp(0.0, 1.0)
                * self.max_scroll(),
        );
    }
    fn mouse_down(&mut self, x: f32, y: f32) {
        self.pointer = (x, y);
        if let Some(h) = self.hit_at(x, y) {
            if self.recording.is_some() {
                self.finish_recording(None);
            }
            self.pressed = Some(h.clone());
            unsafe {
                SetCapture(self.hwnd);
            }
            if h == Hit::Progress {
                self.seek(x);
            } else {
                self.knob(&h, x, y);
            }
            self.redraw();
            return;
        }
        if self.settings_open || self.editing() {
            return;
        }
        let g = self.geom();
        if rect_contains(g.reader, x, y) {
            if x >= g.reader.right - 12.0 && self.max_scroll() > 0.0 {
                self.scrollbar_drag = true;
                self.seek_scrollbar(y);
                unsafe {
                    SetCapture(self.hwnd);
                }
                return;
            }
            if let Some(btn) = self
                .laid
                .hit_test_code_copy(x - g.content_x, y - g.reader.top + self.main_scroll)
            {
                if platform::copy_text_to_clipboard(self.hwnd, &btn.code) {
                    self.copied = Some((
                        btn.block_index,
                        Instant::now() + Duration::from_millis(1500),
                    ));
                    unsafe {
                        SetTimer(Some(self.hwnd), TIMER_TOAST, 200, None);
                    }
                    self.redraw();
                }
                return;
            }
            let base = if down(0x11) {
                self.selection.clone()
            } else {
                Vec::new()
            };
            self.clear_selection();
            self.selection = base.clone();
            self.select_base = base;
            self.select_from = self.text_hit(x, y, false);
            self.select_start = (x, y);
            if self.select_from.is_some() {
                unsafe {
                    SetFocus(Some(self.hwnd)).ok();
                    SetCapture(self.hwnd);
                }
            }
            self.redraw();
        }
    }
    fn mouse_move(&mut self, x: f32, y: f32) {
        self.pointer = (x, y);
        self.hovered = self.hit_at(x, y);
        if let Some(h) = self.pressed.clone() {
            if h == Hit::Progress {
                self.seek(x);
            } else {
                self.knob(&h, x, y);
            }
        } else if self.scrollbar_drag {
            self.seek_scrollbar(y);
        } else if self.select_from.is_some() {
            self.drag_select(x, y);
        }
        self.redraw();
    }
    fn mouse_up(&mut self, x: f32, y: f32) {
        let hit = self.pressed.take();
        self.scrollbar_drag = false;
        unsafe {
            let _ = ReleaseCapture();
        }
        if let Some(h) = hit {
            if h == Hit::Progress {
                self.seek(x);
            } else if self.hit_at(x, y) == Some(h.clone()) {
                self.action(h);
            }
        } else if let Some(from) = self.select_from.clone() {
            let moved = (x - self.select_start.0).hypot(y - self.select_start.1) > 3.0;
            if moved {
                self.drag_select(x, y);
            } else if down(0x11) {
                self.selection = self.select_base.clone();
                if let Some(text) = self
                    .parsed
                    .as_ref()
                    .and_then(|p| p.text_blocks.get(from.text_block_id))
                {
                    if let Some((start, end)) = word_at(&text.text, from.offset_u16) {
                        self.selection.push(Slice {
                            block: from.text_block_id,
                            start,
                            end,
                        });
                        self.selection = sorted_slices(&self.selection);
                    }
                }
            } else if let Some(url) = from.link_url.clone() {
                self.select_from = None;
                self.follow_link(&url);
                self.redraw();
                return;
            } else {
                if let Some((m, slices)) = self.marks.iter().rev().find(|(_, ss)| {
                    ss.iter().any(|s| {
                        s.block == from.text_block_id
                            && s.start <= from.offset_u16
                            && from.offset_u16 < s.end
                    })
                }) {
                    self.selection = slices.clone();
                    self.mark_id = Some(m.id.clone());
                }
            }
            if !self.selection.is_empty() {
                self.annotation_at = Some((x, y));
            }
        }
        self.select_from = None;
        self.redraw();
    }
    fn follow_link(&mut self, url: &str) {
        let (file, heading) = url.split_once('#').unwrap_or((url, ""));
        let hash = decode_percent(heading);
        if file.is_empty() {
            if let Some(y) = self.laid.heading_y_by_id(&hash) {
                self.scroll_main(y);
            } else {
                self.toast("找不到对应的标题", true);
            }
            return;
        }
        let lower = url.to_ascii_lowercase();
        if ["http:", "https:", "mailto:"]
            .iter()
            .any(|p| lower.starts_with(p))
        {
            if let Err(e) = platform::open_external_url(url) {
                self.toast(e, true);
            }
            return;
        }
        let Some(d) = self.doc() else {
            return;
        };
        let relative = file.split('?').next().unwrap_or(file);
        let relative = relative.strip_prefix("file:///").unwrap_or(relative);
        let relative = decode_percent(relative);
        if let Some((prefix, _)) = relative.split_once(':') {
            if prefix.len() != 1 {
                self.toast("不支持此类链接", true);
                return;
            }
        }
        let full = resolve_rel_path(&dirname(&d.path), &relative);
        let ext = ext_of(&full);
        if !(ext.is_empty()
            || MARKDOWN_EXT.contains(&ext.as_str())
            || TEXT_EXT.contains(&ext.as_str()))
        {
            self.toast("暂不支持在阅读器中打开此类文件", true);
            return;
        }
        self.open_paths([full], true);
        if !hash.is_empty() {
            if let Some(y) = self.laid.heading_y_by_id(&hash) {
                self.scroll_main(y);
            }
        }
    }
    fn key(&mut self, hwnd: HWND, msg: u32, vk: u32, lp: LPARAM) -> bool {
        if self.recording_key(msg, vk, lp) {
            return true;
        }
        if msg != WM_KEYDOWN {
            return false;
        }
        let ctrl = down(0x11);
        let shift = down(0x10);
        if hwnd == self.child_note && self.note_open {
            if vk == 0x0d && ctrl {
                self.update_mark(&Hit::AnnotationNote);
                return true;
            }
            if vk == 0x1b {
                self.clear_selection();
                self.redraw();
                return true;
            }
            return false;
        }
        if vk == 0x1b {
            if self.settings_open {
                self.toggle_settings();
                return true;
            }
            if self.find_open {
                self.close_find();
                unsafe {
                    SetFocus(Some(self.hwnd)).ok();
                }
                return true;
            }
            if !self.selection.is_empty() {
                self.clear_selection();
                self.redraw();
                return true;
            }
        }
        if self.settings_open {
            if ctrl && vk == 0xbc {
                self.toggle_settings();
                return true;
            }
            return false;
        }
        if (vk == 0x72 || (self.find_open && hwnd == self.child_find && vk == 0x0d))
            && !self.editing()
        {
            if !self.find_open {
                self.open_find();
            } else {
                self.next_match(if shift { -1 } else { 1 });
            }
            return true;
        }
        if ctrl {
            match vk {
                0x4f => self.open_dialog(),
                0x45 => self.toggle_editor(),
                0x53 => self.save_editor(),
                0x46 => self.open_find(),
                0x42 => self.action(Hit::Sidebar),
                0x57 => {
                    if let Some(i) = self.active {
                        self.close_document(i);
                    }
                }
                0x52 => {
                    if let Some(i) = self.active {
                        self.check_doc(i, true);
                    }
                }
                0xbc => self.toggle_settings(),
                0x30 | 0x60 => self.font_size(16.0),
                0xbb | 0x6b => self.font_size(self.state.settings.font_size + 1.0),
                0xbd | 0x6d => self.font_size(self.state.settings.font_size - 1.0),
                0x09 => {
                    if self.docs.len() > 1 {
                        let i = self.active.unwrap_or(0) as isize;
                        self.activate(Some(
                            (i + if shift { -1 } else { 1 }).rem_euclid(self.docs.len() as isize)
                                as usize,
                        ));
                    }
                }
                0x43 if hwnd == self.hwnd && !self.selection.is_empty() => {
                    self.action(Hit::AnnotationCopy)
                }
                0x41 if hwnd == self.hwnd && !self.editing() => {
                    if let Some(p) = &self.parsed {
                        self.selection = p
                            .text_blocks
                            .iter()
                            .enumerate()
                            .map(|(block, b)| Slice {
                                block,
                                start: 0,
                                end: b.utf16_len,
                            })
                            .collect();
                        self.redraw();
                    }
                }
                _ => return false,
            }
            return true;
        }
        if hwnd != self.hwnd || self.editing() {
            return false;
        }
        let r = self.geom().reader;
        let page = (r.bottom - r.top - 48.0).max(48.0);
        let y = match vk {
            0x26 => self.main_scroll - 44.0,
            0x28 => self.main_scroll + 44.0,
            0x21 => self.main_scroll - page,
            0x22 => self.main_scroll + page,
            0x20 => self.main_scroll + if shift { -page } else { page },
            0x24 => 0.0,
            0x23 => self.max_scroll(),
            _ => return false,
        };
        self.scroll_main(y);
        true
    }
    fn request_close(&mut self, forced: bool) {
        if self.exiting {
            return;
        }
        let tray_ok = self.tray.as_ref().is_some_and(TrayIcon::is_active);
        if !forced && tray_ok {
            let choice = match self.state.settings.close_action {
                CloseAction::Ask => platform::prompt_close_action(self.hwnd),
                CloseAction::Tray => ClosePromptChoice::Tray,
                CloseAction::Exit => ClosePromptChoice::Exit,
            };
            match choice {
                ClosePromptChoice::Cancel => return,
                ClosePromptChoice::Tray => {
                    self.state.settings.close_action = CloseAction::Tray;
                    if self.settings_open {
                        self.toggle_settings();
                    }
                    self.flush_overlay();
                    self.save_state();
                    self.save_bounds();
                    platform::hide_window(self.hwnd);
                    return;
                }
                ClosePromptChoice::Exit => self.state.settings.close_action = CloseAction::Exit,
            }
        }
        self.capture_draft();
        for doc in &self.docs {
            if self
                .drafts
                .get(&doc.key)
                .is_some_and(|d| d.text != normalize_lines(&doc.content))
            {
                platform::show_main_window(self.hwnd);
                if !platform::prompt_discard_draft(self.hwnd, &doc.name) {
                    return;
                }
            }
        }
        self.exiting = true;
        self.flush_overlay();
        self.save_state();
        self.save_bounds();
        self.overlay.take();
        self.tray.take();
        self.hotkeys.take();
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn normalize_lines(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}
fn source_line_byte(s: &str, n: usize) -> usize {
    if n == 0 {
        return 0;
    }
    let mut breaks = 0;
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\r' || bytes[i] == b'\n' {
            if bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
                i += 1;
            }
            breaks += 1;
            if breaks == n {
                return i + 1;
            }
        }
        i += 1;
    }
    bytes.len()
}
fn decode_percent(s: &str) -> String {
    let b = s.as_bytes();
    let mut v = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(hex) = std::str::from_utf8(&b[i + 1..i + 3]) {
                if let Ok(c) = u8::from_str_radix(hex, 16) {
                    v.push(c);
                    i += 3;
                    continue;
                }
            }
        }
        v.push(b[i]);
        i += 1;
    }
    String::from_utf8(v).unwrap_or_else(|_| s.to_owned())
}
fn word_at(text: &str, pos: usize) -> Option<(usize, usize)> {
    let mut chars = Vec::new();
    let mut s = 0;
    for c in text.chars() {
        chars.push((c, s));
        s += c.len_utf16();
    }
    let i = chars.partition_point(|x| x.1 <= pos).saturating_sub(1);
    let &(c, offset) = chars.get(i)?;
    if c.is_whitespace() {
        return None;
    }
    if !c.is_alphanumeric() || !c.is_ascii() {
        return Some((offset, offset + c.len_utf16()));
    }
    let mut left = i;
    let mut right = i + 1;
    while left > 0 && chars[left - 1].0.is_ascii_alphanumeric() {
        left -= 1;
    }
    while right < chars.len() && chars[right].0.is_ascii_alphanumeric() {
        right += 1;
    }
    Some((chars[left].1, chars.get(right).map_or(s, |x| x.1)))
}
fn down(vk: i32) -> bool {
    unsafe { GetKeyState(vk) < 0 }
}
fn set_text(hwnd: HWND, text: &str) {
    if !hwnd.0.is_null() {
        let w = to_wide(text);
        unsafe {
            let _ = SetWindowTextW(hwnd, PCWSTR(w.as_ptr()));
        }
    }
}
fn window_text(hwnd: HWND) -> String {
    if hwnd.0.is_null() {
        return String::new();
    }
    unsafe {
        let count = GetWindowTextLengthW(hwnd);
        if count <= 0 {
            return String::new();
        }
        let mut text = vec![0u16; count as usize + 1];
        let n = GetWindowTextW(hwnd, &mut text).max(0) as usize;
        String::from_utf16_lossy(&text[..n])
    }
}
unsafe fn send(hwnd: HWND, msg: u32, w: usize, l: isize) -> LRESULT {
    SendMessageW(hwnd, msg, Some(WPARAM(w)), Some(LPARAM(l)))
}
unsafe fn position_control(hwnd: HWND, r: D2D_RECT_F, dpi: f32, show: bool) {
    if hwnd.0.is_null() {
        return;
    }
    if show {
        let _ = SetWindowPos(
            hwnd,
            None,
            (r.left * dpi).round() as i32,
            (r.top * dpi).round() as i32,
            ((r.right - r.left) * dpi).round().max(1.0) as i32,
            ((r.bottom - r.top) * dpi).round().max(1.0) as i32,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    } else {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
}
fn point(lp: LPARAM) -> POINT {
    POINT {
        x: lp.0 as i16 as i32,
        y: (lp.0 >> 16) as i16 as i32,
    }
}
fn default_bounds() -> WindowBounds {
    let a = platform::primary_work_area();
    let w = (a.right - a.left - 28).clamp(400, 1200);
    let h = (a.bottom - a.top - 28).clamp(300, 800);
    WindowBounds {
        x: a.left + (a.right - a.left - w) / 2,
        y: a.top + (a.bottom - a.top - h) / 2,
        width: w as u32,
        height: h as u32,
        maximized: false,
    }
}

unsafe extern "system" fn main_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_NCCALCSIZE {
        return LRESULT(0);
    }
    if msg == WM_DESTROY {
        PostQuitMessage(0);
        return LRESULT(0);
    }
    let data = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<App>;
    if data.is_null() {
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    let Ok(mut a) = (&*data).try_borrow_mut() else {
        return DefWindowProcW(hwnd, msg, wp, lp);
    };
    match msg {
        WM_INITIALIZE => a.initialize(),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(hwnd, &mut ps);
            a.paint();
            EndPaint(hwnd, &ps);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_SIZE => {
            if wp.0 != SIZE_MINIMIZED as usize {
                a.resize();
            }
        }
        WM_MOVE | WM_EXITSIZEMOVE => a.capture_bounds(),
        WM_DPICHANGED => {
            if let Some(r) = (lp.0 as *const RECT).as_ref() {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            a.resize();
        }
        WM_GETMINMAXINFO => {
            let area = platform::primary_work_area();
            let monitor = windows::Win32::Graphics::Gdi::MonitorFromWindow(
                hwnd,
                windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTONEAREST,
            );
            let mut info = windows::Win32::Graphics::Gdi::MONITORINFO {
                cbSize: size_of::<windows::Win32::Graphics::Gdi::MONITORINFO>() as u32,
                ..Default::default()
            };
            let w = if windows::Win32::Graphics::Gdi::GetMonitorInfoW(monitor, &mut info).as_bool()
            {
                info.rcWork
            } else {
                area
            };
            let full = if info.rcMonitor.right > info.rcMonitor.left {
                info.rcMonitor
            } else {
                area
            };
            let m = &mut *(lp.0 as *mut MINMAXINFO);
            m.ptMaxPosition = POINT {
                x: w.left - full.left,
                y: w.top - full.top,
            };
            m.ptMaxSize = POINT {
                x: w.right - w.left,
                y: w.bottom - w.top,
            };
            m.ptMinTrackSize = POINT {
                x: (760.0 * a.dpi) as i32,
                y: (520.0 * a.dpi) as i32,
            };
        }
        WM_NCHITTEST => {
            let p = point(lp);
            let mut r = RECT::default();
            let _ = GetWindowRect(hwnd, &mut r);
            let x = (p.x - r.left) as f32 / a.dpi;
            let y = (p.y - r.top) as f32 / a.dpi;
            if !IsZoomed(hwnd).as_bool() {
                let (l, t, r, b) = (x < 6.0, y < 6.0, x > a.w - 6.0, y > a.h - 6.0);
                let edge = match (l, t, r, b) {
                    (true, true, _, _) => HTTOPLEFT,
                    (_, true, true, _) => HTTOPRIGHT,
                    (true, _, _, true) => HTBOTTOMLEFT,
                    (_, _, true, true) => HTBOTTOMRIGHT,
                    (true, _, _, _) => HTLEFT,
                    (_, true, _, _) => HTTOP,
                    (_, _, true, _) => HTRIGHT,
                    (_, _, _, true) => HTBOTTOM,
                    _ => HTCLIENT,
                };
                if edge != HTCLIENT {
                    return LRESULT(edge as isize);
                }
            }
            return LRESULT(
                if !a.settings_open && y < 74.0 && a.hit_at(x, y).is_none() {
                    HTCAPTION
                } else {
                    HTCLIENT
                } as isize,
            );
        }
        WM_CLOSE => a.request_close(false),
        WM_TIMER => a.timer(wp.0),
        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP => {
            let p = point(lp);
            let (x, y) = (p.x as f32 / a.dpi, p.y as f32 / a.dpi);
            match msg {
                WM_MOUSEMOVE => a.mouse_move(x, y),
                WM_LBUTTONDOWN => a.mouse_down(x, y),
                _ => a.mouse_up(x, y),
            }
        }
        WM_MOUSEWHEEL => {
            let mut p = point(lp);
            let _ = windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut p);
            let (x, y) = (p.x as f32 / a.dpi, p.y as f32 / a.dpi);
            a.wheel(x, y, (wp.0 >> 16) as i16 as f32);
        }
        WM_CAPTURECHANGED => {
            a.select_from = None;
            a.pressed = None;
            a.scrollbar_drag = false;
            a.redraw();
        }
        WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP => {
            // Key messages delivered via the message loop are filtered before TranslateMessage.
            if !a.key(hwnd, msg, wp.0 as u32, lp) {
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
        }
        WM_COMMAND => {
            let (id, notify) = (wp.0 & 0xffff, (wp.0 >> 16) & 0xffff);
            if notify == EN_CHANGE as usize {
                if id == ID_FIND && a.find_open {
                    SetTimer(Some(hwnd), TIMER_FIND, 90, None);
                }
                if id == ID_EDITOR && a.editing() {
                    a.editor_dirty = true;
                    a.redraw();
                }
            }
        }
        WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => {
            let hdc = HDC(wp.0 as *mut _);
            SetTextColor(hdc, COLORREF(0x001d2023));
            SetBkColor(hdc, platform::colorref_bg());
            return LRESULT(a.background.0 as isize);
        }
        WM_ACTIVATE => {
            if (wp.0 & 0xffff) == WA_INACTIVE as usize {
                a.finish_recording(None);
            } else if a.state.settings.auto_reload {
                for i in 0..a.docs.len() {
                    a.check_doc(i, false);
                }
            }
        }
        WM_CONTEXTMENU => {
            if !a.selection.is_empty() && !a.settings_open && !a.editing() {
                let ptr = a.pointer;
                a.annotation_at = Some(ptr);
                a.redraw();
            }
        }
        WM_DROPFILES => {
            let drop = HDROP(wp.0 as *mut _);
            let n = DragQueryFileW(drop, u32::MAX, None);
            let mut paths = Vec::new();
            for i in 0..n {
                let size = DragQueryFileW(drop, i, None);
                let mut name = vec![0u16; size as usize + 1];
                let count = DragQueryFileW(drop, i, Some(&mut name));
                if count > 0 {
                    paths.push(String::from_utf16_lossy(&name[..count as usize]));
                }
            }
            DragFinish(drop);
            a.open_paths(paths, true);
        }
        WM_COPYDATA => {
            let Some(data) = (lp.0 as *const COPYDATASTRUCT).as_ref() else {
                return LRESULT(0);
            };
            if data.dwData == platform::COPYDATA_OPEN_FILE
                && !data.lpData.is_null()
                && (1..=131072).contains(&data.cbData)
            {
                let b = std::slice::from_raw_parts(data.lpData as *const u8, data.cbData as usize);
                if let Ok(path) = std::str::from_utf8(b) {
                    a.open_paths([path.to_owned()], true);
                }
            } else if data.dwData != platform::COPYDATA_WAKE_MAIN {
                return LRESULT(0);
            }
            platform::show_main_window(hwnd);
            a.resize();
            return LRESULT(1);
        }
        platform::WM_APP_TRAY => {
            if lp.0 as u32 == WM_LBUTTONUP {
                platform::show_main_window(hwnd);
                a.resize();
            } else if lp.0 as u32 == WM_RBUTTONUP {
                match a.tray.as_ref().and_then(TrayIcon::show_context_menu) {
                    Some(platform::TRAY_CMD_SHOW) => {
                        platform::show_main_window(hwnd);
                        a.resize();
                    }
                    Some(platform::TRAY_CMD_OVERLAY) => a.toggle_overlay(),
                    Some(platform::TRAY_CMD_QUIT) => a.request_close(true),
                    _ => {}
                }
            }
        }
        WM_APP_HOTKEY => {
            if let Some(&action) = HotkeyAction::ALL.get(wp.0) {
                a.hotkey(action, lp.0 != 0);
            }
        }
        WM_APP_OVERLAY_SYNC => a.overlay_event(wp.0, lp.0),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

pub fn run() -> Result<(), String> {
    let startup = platform::extract_startup_file();
    let hidden = startup.is_none() && platform::has_background_flag();
    let Some(_instance) = platform::acquire_single_instance(startup.as_deref(), hidden) else {
        return Ok(());
    };
    platform::init_com();
    let paths = resolve_app_paths();
    let bounds = load_window_bounds(&paths.data_dir)
        .filter(|b| {
            b.width >= 400
                && b.height >= 300
                && b.width < 15000
                && b.height < 15000
                && platform::is_rect_on_any_monitor(b.x, b.y)
        })
        .unwrap_or_else(default_bounds);
    let cls = to_wide(MAIN_CLASS_NAME);
    unsafe {
        let hinst = GetModuleHandleW(None).map_err(|e| e.to_string())?;
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(main_proc),
            hInstance: hinst.into(),
            hIcon: platform::load_app_icon(false),
            hIconSm: platform::load_app_icon(true),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: PCWSTR(cls.as_ptr()),
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 {
            return Err(format!(
                "无法注册主窗口：{}",
                windows::core::Error::from_thread()
            ));
        }
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW,
            PCWSTR(cls.as_ptr()),
            w!("拟物阅读"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            bounds.x,
            bounds.y,
            bounds.width as i32,
            bounds.height as i32,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .map_err(|e| e.to_string())?;
        let app = Box::new(RefCell::new(App::new(
            hwnd, paths, bounds, startup, hidden,
        )?));
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&*app) as *const RefCell<App> as isize);
        DragAcceptFiles(hwnd, true);
        PostMessageW(Some(hwnd), WM_INITIALIZE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())?;
        let mut msg = MSG::default();
        loop {
            let result = GetMessageW(&mut msg, None, 0, 0).0;
            if result <= 0 {
                break;
            }
            let mut consumed = false;
            if matches!(
                msg.message,
                WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP
            ) {
                if let Ok(mut a) = app.try_borrow_mut() {
                    if msg.hwnd == hwnd
                        || msg.hwnd == a.child_edit
                        || msg.hwnd == a.child_find
                        || msg.hwnd == a.child_note
                    {
                        consumed = a.key(msg.hwnd, msg.message, msg.wParam.0 as u32, msg.lParam);
                    }
                }
            }
            if !consumed {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        drop(app);
        windows::Win32::System::Com::CoUninitialize();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_overlay_switch_preserves_positions_and_restores_session() {
        let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let root = dir.path();
        let a = root.join("甲.md");
        let b = root.join("乙.md");
        for (p, label) in [(&a, "甲"), (&b, "乙")] {
            use base64::Engine as _;
            let png = tiny_skia::Pixmap::new(8, 8).unwrap().encode_png().unwrap();
            let embed = base64::engine::general_purpose::STANDARD.encode(png);
            let body = (1..=25)
                .map(|i| format!("## {label} 第 {i} 节\n\n这里是{label}文件的正文。\n\n"))
                .collect::<String>();
            std::fs::write(p, format!("{body}行内 $E=mc^2$。\n\n$$\n\\int_0^1 x^2\\,dx=\\frac{{1}}{{3}}\n$$\n\n![图](data:image/png;base64,{embed})\n")).unwrap();
        }
        let (a, b) = (a.to_str().unwrap(), b.to_str().unwrap());
        let paths = AppPaths {
            data_dir: root.join("data"),
            portable: true,
            portable_failed: false,
        };
        platform::init_com();
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("test"),
                WS_POPUP,
                0,
                0,
                920,
                520,
                None,
                None,
                None,
                None,
            )
        }
        .unwrap();
        let mut app = App::new(hwnd, paths, default_bounds(), None, false).unwrap();
        app.resize();
        app.state.settings.overlay_auto_advance = false;
        app.open_paths([a.to_owned(), b.to_owned()], true);
        app.activate(Some(0));
        assert_eq!(
            app.laid
                .decors
                .iter()
                .filter(|d| matches!(d, crate::layout::DecorItem::Image { .. }))
                .count(),
            3,
            "inline math, display math and embedded PNG must draw as native bitmaps"
        );
        app.toggle_overlay();
        assert!(app.overlay_visible());
        // Move via the same action path as the real global shortcut, then switch without hiding.
        for _ in 0..6 {
            app.hotkey(HotkeyAction::NextSection, true);
        }
        let key_a = path_key(a);
        let key_b = path_key(b);
        let anchor_a = app.state.positions[&key_a].anchor.unwrap();
        assert!(anchor_a.i > 0);
        app.activate(Some(1));
        let overlay = app.overlay.as_ref().unwrap();
        assert!(overlay.visible);
        assert_eq!(overlay.current_doc.as_ref().unwrap().doc_key, key_b);
        assert_eq!(overlay.current_anchor(&app.state.settings).unwrap().1.i, 0);
        for _ in 0..3 {
            app.hotkey(HotkeyAction::NextSection, true);
        }
        let anchor_b = app.state.positions[&key_b].anchor.unwrap();
        assert_ne!(anchor_a, anchor_b);
        app.activate(Some(0));
        assert_eq!(
            app.overlay
                .as_ref()
                .unwrap()
                .current_anchor(&app.state.settings)
                .unwrap(),
            (key_a.clone(), anchor_a)
        );
        assert_eq!(app.state.positions[&key_b].anchor, Some(anchor_b));
        app.toggle_overlay();
        app.toggle_overlay();
        assert_eq!(
            app.overlay
                .as_ref()
                .unwrap()
                .current_anchor(&app.state.settings)
                .unwrap(),
            (key_a.clone(), anchor_a)
        );
        app.save_state();
        let persisted = load_persisted_state(&app.paths.data_dir);
        assert_eq!(persisted.positions[&key_a].anchor, Some(anchor_a));
        assert_eq!(persisted.positions[&key_b].anchor, Some(anchor_b));
        assert_eq!(persisted.active_file.as_deref().map(path_key), Some(key_a));
        drop(app);
        unsafe {
            let _ = DestroyWindow(hwnd);
            windows::Win32::System::Com::CoUninitialize();
        }
    }
}
