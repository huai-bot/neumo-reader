//! State, document and annotation compatibility with the original reader.
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
    time::{SystemTime, UNIX_EPOCH},
};

pub const FONT_MIN: f32 = 12.0;
pub const FONT_MAX: f32 = 32.0;
pub const OVERLAY_FONT_MIN: f32 = 12.0;
pub const OVERLAY_FONT_MAX: f32 = 24.0;
pub const MAX_RECENT: usize = 12;
pub const MAX_POSITIONS: usize = 300;
pub const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;

macro_rules! string_enum {
    ($name:ident, $default:ident, $( $variant:ident => $value:literal ),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum $name { $( #[serde(rename = $value)] $variant ),+ }
        impl Default for $name { fn default() -> Self { Self::$default } }
    };
}
string_enum!(CloseAction, Ask, Ask => "ask", Tray => "tray", Exit => "exit");
string_enum!(ContentWidth, Medium, Narrow => "narrow", Medium => "medium", Wide => "wide", Full => "full");
string_enum!(SidebarTab, Files, Files => "files", Outline => "outline");
string_enum!(PeekView, Card, Card => "card", Scroll => "scroll");
string_enum!(CardSplit, Step, Step => "step", Section => "section");
impl ContentWidth {
    /// `None` means unrestricted width (the original frontend's `none`).
    pub fn max_px(self) -> Option<f32> {
        match self {
            Self::Narrow => Some(640.0),
            Self::Medium => Some(780.0),
            Self::Wide => Some(960.0),
            Self::Full => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HotkeyAction {
    ShowMain,
    Peek,
    Adjust,
    ScrollUp,
    ScrollDown,
    PageUp,
    PageDown,
    PrevSection,
    NextSection,
    ToggleView,
}
pub const OVERLAY_ACTIONS: [HotkeyAction; 9] = HotkeyAction::OVERLAY_ACTIONS;
impl HotkeyAction {
    /// This order is also the `WPARAM` action index used by the native manager.
    pub const ALL: [Self; 10] = [
        Self::ShowMain,
        Self::Peek,
        Self::Adjust,
        Self::ScrollUp,
        Self::ScrollDown,
        Self::PageUp,
        Self::PageDown,
        Self::PrevSection,
        Self::NextSection,
        Self::ToggleView,
    ];
    pub const OVERLAY_ACTIONS: [Self; 9] = [
        Self::Peek,
        Self::Adjust,
        Self::ScrollUp,
        Self::ScrollDown,
        Self::PageUp,
        Self::PageDown,
        Self::PrevSection,
        Self::NextSection,
        Self::ToggleView,
    ];
    pub fn id(self) -> &'static str {
        match self {
            Self::ShowMain => "showMain",
            Self::Peek => "peek",
            Self::Adjust => "adjust",
            Self::ScrollUp => "scrollUp",
            Self::ScrollDown => "scrollDown",
            Self::PageUp => "pageUp",
            Self::PageDown => "pageDown",
            Self::PrevSection => "prevSection",
            Self::NextSection => "nextSection",
            Self::ToggleView => "toggleView",
        }
    }
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.id() == id)
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::ShowMain => "显示主窗口",
            Self::Peek => "偷看 / 固定",
            Self::Adjust => "调整模式",
            Self::ScrollUp => "向上滚动",
            Self::ScrollDown => "向下滚动",
            Self::PageUp => "上一页",
            Self::PageDown => "下一页",
            Self::PrevSection => "上一节 / 上一步",
            Self::NextSection => "下一节 / 下一步",
            Self::ToggleView => "切换全文 / 卡片",
        }
    }
    pub fn desc(self) -> Option<&'static str> {
        match self {
            Self::Peek => Some("按住显示、松开隐藏；轻按固定 / 取消固定"),
            Self::Adjust => Some("可以用鼠标拖动位置、拖右下角缩放"),
            Self::ScrollUp | Self::ScrollDown => Some("按住连续滚动"),
            _ => None,
        }
    }
    pub fn is_global(self) -> bool {
        matches!(self, Self::ShowMain | Self::Peek | Self::Adjust)
    }
    pub fn default_binding(self) -> &'static str {
        match self {
            Self::ShowMain => "Ctrl+Alt+KeyR",
            Self::Peek => "Alt+Backquote",
            Self::Adjust => "Alt+Shift+Backquote",
            Self::ScrollUp => "Alt+ArrowUp",
            Self::ScrollDown => "Alt+ArrowDown",
            Self::PageUp => "Alt+PageUp",
            Self::PageDown => "Alt+PageDown",
            Self::PrevSection => "Alt+BracketLeft",
            Self::NextSection => "Alt+BracketRight",
            Self::ToggleView => "Alt+Backslash",
        }
    }
    pub fn index(self) -> usize {
        Self::ALL.iter().position(|a| *a == self).unwrap_or(0)
    }
}

macro_rules! hotkey_fields {
    ($name:ident, $ty:ty, $default:expr) => {
        #[derive(Debug, Clone, PartialEq, Serialize)]
        #[serde(rename_all = "camelCase")]
        pub struct $name {
            pub show_main: $ty,
            pub peek: $ty,
            pub adjust: $ty,
            pub scroll_up: $ty,
            pub scroll_down: $ty,
            pub page_up: $ty,
            pub page_down: $ty,
            pub prev_section: $ty,
            pub next_section: $ty,
            pub toggle_view: $ty,
        }
        impl $name {
            pub fn get(&self, action: HotkeyAction) -> &$ty {
                match action {
                    HotkeyAction::ShowMain => &self.show_main,
                    HotkeyAction::Peek => &self.peek,
                    HotkeyAction::Adjust => &self.adjust,
                    HotkeyAction::ScrollUp => &self.scroll_up,
                    HotkeyAction::ScrollDown => &self.scroll_down,
                    HotkeyAction::PageUp => &self.page_up,
                    HotkeyAction::PageDown => &self.page_down,
                    HotkeyAction::PrevSection => &self.prev_section,
                    HotkeyAction::NextSection => &self.next_section,
                    HotkeyAction::ToggleView => &self.toggle_view,
                }
            }
            pub fn set(&mut self, action: HotkeyAction, value: $ty) {
                *match action {
                    HotkeyAction::ShowMain => &mut self.show_main,
                    HotkeyAction::Peek => &mut self.peek,
                    HotkeyAction::Adjust => &mut self.adjust,
                    HotkeyAction::ScrollUp => &mut self.scroll_up,
                    HotkeyAction::ScrollDown => &mut self.scroll_down,
                    HotkeyAction::PageUp => &mut self.page_up,
                    HotkeyAction::PageDown => &mut self.page_down,
                    HotkeyAction::PrevSection => &mut self.prev_section,
                    HotkeyAction::NextSection => &mut self.next_section,
                    HotkeyAction::ToggleView => &mut self.toggle_view,
                } = value;
            }
        }
        impl Default for $name {
            fn default() -> Self {
                let value = $default;
                Self {
                    show_main: value(HotkeyAction::ShowMain),
                    peek: value(HotkeyAction::Peek),
                    adjust: value(HotkeyAction::Adjust),
                    scroll_up: value(HotkeyAction::ScrollUp),
                    scroll_down: value(HotkeyAction::ScrollDown),
                    page_up: value(HotkeyAction::PageUp),
                    page_down: value(HotkeyAction::PageDown),
                    prev_section: value(HotkeyAction::PrevSection),
                    next_section: value(HotkeyAction::NextSection),
                    toggle_view: value(HotkeyAction::ToggleView),
                }
            }
        }
    };
}
hotkey_fields!(Hotkeys, String, |a: HotkeyAction| a
    .default_binding()
    .to_owned());
hotkey_fields!(HotkeyEnabled, bool, |_: HotkeyAction| true);
impl<'de> Deserialize<'de> for Hotkeys {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(d)?;
        let mut out = Self::default();
        for a in HotkeyAction::ALL {
            if let Some(s) = v.get(a.id()).and_then(Value::as_str) {
                out.set(a, s.to_owned());
            }
        }
        Ok(out)
    }
}
impl<'de> Deserialize<'de> for HotkeyEnabled {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(d)?;
        let mut out = Self::default();
        for a in HotkeyAction::ALL {
            if let Some(b) = v.get(a.id()).and_then(Value::as_bool) {
                out.set(a, b);
            }
        }
        Ok(out)
    }
}
pub fn effective_hotkeys(settings: &Settings) -> HashMap<HotkeyAction, String> {
    HotkeyAction::ALL
        .into_iter()
        .map(|a| {
            (
                a,
                if *settings.hotkey_enabled.get(a) {
                    settings.hotkeys.get(a).clone()
                } else {
                    String::new()
                },
            )
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub close_action: CloseAction,
    pub restore_last_session: bool,
    pub remember_positions: bool,
    pub auto_reload: bool,
    pub render_html: bool,
    pub font_size: f32,
    pub content_width: ContentWidth,
    pub sidebar_collapsed: bool,
    pub sidebar_tab: SidebarTab,
    pub overlay_opacity: f32,
    pub overlay_blur: bool,
    pub overlay_font_size: f32,
    pub hotkeys: Hotkeys,
    pub hotkey_enabled: HotkeyEnabled,
    pub overlay_view: PeekView,
    pub overlay_card_split: CardSplit,
    pub overlay_auto_advance: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            close_action: CloseAction::Ask,
            restore_last_session: true,
            remember_positions: true,
            auto_reload: true,
            render_html: false,
            font_size: 16.0,
            content_width: ContentWidth::Medium,
            sidebar_collapsed: false,
            sidebar_tab: SidebarTab::Files,
            overlay_opacity: 0.9,
            overlay_blur: true,
            overlay_font_size: 16.0,
            hotkeys: Hotkeys::default(),
            hotkey_enabled: HotkeyEnabled::default(),
            overlay_view: PeekView::Card,
            overlay_card_split: CardSplit::Step,
            overlay_auto_advance: true,
        }
    }
}
fn number(v: &Value, name: &str, default: f32) -> f32 {
    v.get(name)
        .and_then(Value::as_f64)
        .filter(|x| x.is_finite())
        .map(|x| x as f32)
        .filter(|x| x.is_finite())
        .unwrap_or(default)
}
fn boolean(v: &Value, name: &str, default: bool) -> bool {
    v.get(name).and_then(Value::as_bool).unwrap_or(default)
}
fn enum_value<T: serde::de::DeserializeOwned + Default>(v: &Value, name: &str) -> T {
    v.get(name)
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default()
}
impl Settings {
    fn from_value(v: &Value) -> Self {
        let d = Self::default();
        Self {
            close_action: enum_value(v, "closeAction"),
            restore_last_session: boolean(v, "restoreLastSession", d.restore_last_session),
            remember_positions: boolean(v, "rememberPositions", d.remember_positions),
            auto_reload: boolean(v, "autoReload", d.auto_reload),
            render_html: boolean(v, "renderHtml", d.render_html),
            font_size: number(v, "fontSize", d.font_size)
                .round()
                .clamp(FONT_MIN, FONT_MAX),
            content_width: enum_value(v, "contentWidth"),
            sidebar_collapsed: boolean(v, "sidebarCollapsed", d.sidebar_collapsed),
            sidebar_tab: enum_value(v, "sidebarTab"),
            overlay_opacity: number(v, "overlayOpacity", d.overlay_opacity).clamp(0.0, 1.0),
            overlay_blur: boolean(v, "overlayBlur", d.overlay_blur),
            overlay_font_size: number(v, "overlayFontSize", d.overlay_font_size)
                .round()
                .clamp(OVERLAY_FONT_MIN, OVERLAY_FONT_MAX),
            hotkeys: enum_value(v, "hotkeys"),
            hotkey_enabled: enum_value(v, "hotkeyEnabled"),
            overlay_view: enum_value(v, "overlayView"),
            overlay_card_split: enum_value(v, "overlayCardSplit"),
            overlay_auto_advance: boolean(v, "overlayAutoAdvance", d.overlay_auto_advance),
        }
    }
}
impl<'de> Deserialize<'de> for Settings {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Self::from_value(&Value::deserialize(d)?))
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Anchor {
    pub i: usize,
    pub f: f32,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadingPosition {
    pub top: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<Anchor>,
    pub ratio: f32,
    pub font_size: f32,
    pub width: ContentWidth,
    pub updated_at: u64,
}
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedState {
    pub version: u32,
    pub settings: Settings,
    pub open_files: Vec<String>,
    pub active_file: Option<String>,
    pub recent: Vec<String>,
    pub positions: HashMap<String, ReadingPosition>,
}
impl Default for PersistedState {
    fn default() -> Self {
        Self {
            version: 1,
            settings: Settings::default(),
            open_files: Vec::new(),
            active_file: None,
            recent: Vec::new(),
            positions: HashMap::new(),
        }
    }
}
fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}
fn state_from_value(v: &Value) -> PersistedState {
    let settings = Settings::from_value(v.get("settings").unwrap_or(&Value::Null));
    let mut positions = HashMap::new();
    if let Some(map) = v.get("positions").and_then(Value::as_object) {
        for (key, p) in map {
            let Some(top) = p
                .get("top")
                .and_then(Value::as_f64)
                .filter(|n| n.is_finite() && (*n as f32).is_finite())
            else {
                continue;
            };
            let Some(ratio) = p
                .get("ratio")
                .and_then(Value::as_f64)
                .filter(|n| n.is_finite() && (*n as f32).is_finite())
            else {
                continue;
            };
            let anchor = p.get("anchor").and_then(|a| {
                let i = a.get("i")?.as_u64().and_then(|n| usize::try_from(n).ok())?;
                let f = a
                    .get("f")?
                    .as_f64()
                    .filter(|n| n.is_finite() && (*n as f32).is_finite())?
                    as f32;
                Some(Anchor { i, f })
            });
            let width = p
                .get("width")
                .and_then(|w| serde_json::from_value(w.clone()).ok())
                .unwrap_or(settings.content_width);
            positions.insert(
                key.clone(),
                ReadingPosition {
                    top: top as f32,
                    anchor,
                    ratio: ratio as f32,
                    font_size: number(p, "fontSize", settings.font_size),
                    width,
                    updated_at: p.get("updatedAt").and_then(Value::as_u64).unwrap_or(0),
                },
            );
        }
    }
    prune_positions(&mut positions);
    PersistedState {
        version: 1,
        settings,
        open_files: strings(v.get("openFiles")),
        active_file: v
            .get("activeFile")
            .and_then(Value::as_str)
            .map(str::to_owned),
        recent: strings(v.get("recent"))
            .into_iter()
            .take(MAX_RECENT)
            .collect(),
        positions,
    }
}
impl<'de> Deserialize<'de> for PersistedState {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(state_from_value(&Value::deserialize(d)?))
    }
}
pub fn parse_state_json(raw: Option<&str>) -> PersistedState {
    raw.and_then(|s| serde_json::from_str::<Value>(s).ok())
        .map(|v| state_from_value(&v))
        .unwrap_or_default()
}
pub fn prune_positions(map: &mut HashMap<String, ReadingPosition>) {
    prune_positions_to(map, MAX_POSITIONS);
}
pub fn prune_positions_to(map: &mut HashMap<String, ReadingPosition>, max: usize) {
    if map.len() <= max {
        return;
    }
    let mut entries: Vec<_> = map.iter().map(|(k, p)| (k.clone(), p.updated_at)).collect();
    entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    for (key, _) in entries.into_iter().skip(max) {
        map.remove(&key);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub maximized: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverlayBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}
#[derive(Debug, Clone)]
pub struct AppPaths {
    pub data_dir: PathBuf,
    pub portable: bool,
    pub portable_failed: bool,
}
pub fn resolve_app_paths() -> AppPaths {
    let mut portable_failed = false;
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
    {
        if ["portable.flag", "portable"]
            .iter()
            .any(|m| dir.join(m).is_file())
        {
            let data = dir.join("data");
            let probe = data.join(".write-test");
            let writable = fs::create_dir_all(&data)
                .and_then(|_| fs::write(&probe, b"ok"))
                .and_then(|_| fs::remove_file(&probe))
                .is_ok();
            if writable {
                return AppPaths {
                    data_dir: dunce::canonicalize(&data).unwrap_or(data),
                    portable: true,
                    portable_failed: false,
                };
            }
            portable_failed = true;
        }
    }
    let roaming = std::env::var_os("APPDATA")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(|p| PathBuf::from(p).join("AppData").join("Roaming"))
        })
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let data_dir = roaming.join("com.masu.neumo-reader");
    if !data_dir.join("state.json").exists() {
        let old = roaming.join("com.masu.floral-reader");
        if old.join("state.json").is_file() && fs::create_dir_all(&data_dir).is_ok() {
            if fs::copy(old.join("state.json"), data_dir.join("state.json")).is_ok()
                && old.join("window.json").is_file()
            {
                let _ = fs::copy(old.join("window.json"), data_dir.join("window.json"));
            }
        }
    }
    let _ = fs::create_dir_all(&data_dir);
    AppPaths {
        data_dir,
        portable: false,
        portable_failed,
    }
}
// Serialize writes to the original fixed temporary filename, including annotation writes.
static ATOMIC_WRITE_LOCK: Mutex<()> = Mutex::new(());
#[cfg(windows)]
fn replace_file_windows(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
    }
    let from: Vec<u16> = from.as_os_str().encode_wide().chain(Some(0)).collect();
    let to: Vec<u16> = to.as_os_str().encode_wide().chain(Some(0)).collect();
    // MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH; never delete the old file first.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0x1 | 0x8) } != 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let _guard = ATOMIC_WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("json.tmp");
    let result = (|| -> std::io::Result<()> {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        match fs::rename(&tmp, path) {
            Ok(()) => Ok(()),
            #[cfg(windows)]
            Err(e)
                if path.exists()
                    && (e.kind() == ErrorKind::PermissionDenied
                        || e.kind() == ErrorKind::AlreadyExists
                        || matches!(e.raw_os_error(), Some(5 | 32 | 80 | 183))) =>
            {
                replace_file_windows(&tmp, path)
            }
            Err(e) => Err(e),
        }
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result.map_err(|e| e.to_string())
}
fn json_path(path: &Path, filename: &str) -> PathBuf {
    if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("json"))
    {
        path.to_path_buf()
    } else {
        path.join(filename)
    }
}
pub fn load_persisted_state(path: &Path) -> PersistedState {
    let raw = fs::read_to_string(json_path(path, "state.json")).ok();
    parse_state_json(raw.as_deref())
}
pub fn save_persisted_state(path: &Path, state: &PersistedState) -> Result<(), String> {
    let mut state = state.clone();
    state.version = 1;
    state.recent.truncate(MAX_RECENT);
    prune_positions(&mut state.positions);
    let bytes = serde_json::to_vec_pretty(&state).map_err(|e| e.to_string())?;
    write_atomic(&json_path(path, "state.json"), &bytes)
}
pub fn load_window_bounds(path: &Path) -> Option<WindowBounds> {
    fs::read(json_path(path, "window.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<WindowBounds>(&b).ok())
        .filter(|b| b.width >= 400 && b.height >= 300)
}
pub fn save_window_bounds(path: &Path, bounds: &WindowBounds) -> Result<(), String> {
    write_atomic(
        &json_path(path, "window.json"),
        &serde_json::to_vec_pretty(bounds).map_err(|e| e.to_string())?,
    )
}
pub fn load_overlay_bounds(path: &Path) -> Option<OverlayBounds> {
    fs::read(json_path(path, "overlay.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<OverlayBounds>(&b).ok())
        .filter(|b| b.width > 0 && b.height > 0)
}
pub fn save_overlay_bounds(path: &Path, bounds: &OverlayBounds) -> Result<(), String> {
    write_atomic(
        &json_path(path, "overlay.json"),
        &serde_json::to_vec_pretty(bounds).map_err(|e| e.to_string())?,
    )
}

pub fn path_key(p: &str) -> String {
    p.replace('\\', "/").trim_end_matches('/').to_lowercase()
}
pub fn basename(p: &str) -> String {
    p.rsplit(['/', '\\']).next().unwrap_or("").to_owned()
}
pub fn dirname(p: &str) -> String {
    p.rfind(['/', '\\'])
        .map(|i| p[..i].to_owned())
        .unwrap_or_default()
}
pub fn ext_of(p: &str) -> String {
    let name = basename(p);
    name.rfind('.')
        .filter(|i| *i > 0)
        .map(|i| name[i + 1..].to_lowercase())
        .unwrap_or_default()
}
fn windows_path(p: &str) -> bool {
    let b = p.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'/' | b'\\'))
        || p.starts_with("\\\\")
}
pub fn resolve_rel_path(base_dir: &str, rel: &str) -> String {
    let win = windows_path(base_dir) || windows_path(rel);
    let target = rel.replace('\\', "/");
    let b = target.as_bytes();
    let absolute = target.starts_with('/')
        || (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'/');
    let combined = if absolute {
        target
    } else {
        format!("{}/{}", base_dir.replace('\\', "/"), target)
    };
    let unc = combined.starts_with("//");
    let mut out: Vec<&str> = Vec::new();
    for (i, part) in combined.split('/').enumerate() {
        if part == "." || (part.is_empty() && i > 0 && !(unc && i == 1)) {
            continue;
        }
        if part == ".." {
            let last = out.last().copied();
            let drive = last.is_some_and(|s| {
                s.len() == 2 && s.as_bytes()[0].is_ascii_alphabetic() && s.ends_with(':')
            });
            if out.len() > 1 || last.is_some_and(|s| !s.is_empty() && !drive) {
                out.pop();
            }
        } else {
            out.push(part);
        }
    }
    let resolved = out.join("/");
    if win {
        resolved.replace('/', "\\")
    } else {
        resolved
    }
}
string_enum!(DocKind, Text, Markdown => "markdown", Text => "text");
pub const MARKDOWN_EXT: [&str; 5] = ["md", "markdown", "mdown", "mkd", "mdx"];
pub const TEXT_EXT: [&str; 15] = [
    "txt", "text", "log", "cfg", "ini", "conf", "json", "yaml", "yml", "toml", "csv", "tsv", "xml",
    "rst", "org",
];
pub fn doc_kind(path: &str) -> DocKind {
    if MARKDOWN_EXT.contains(&ext_of(path).as_str()) {
        DocKind::Markdown
    } else {
        DocKind::Text
    }
}
pub fn is_prose_text(path: &str) -> bool {
    matches!(ext_of(path).as_str(), "txt" | "text" | "")
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextFile {
    pub path: String,
    pub name: String,
    pub content: String,
    pub modified: f64,
    pub size: u64,
    pub encoding: String,
    pub revision: String,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenDoc {
    pub key: String,
    pub path: String,
    pub name: String,
    pub content: String,
    pub modified: f64,
    pub size: u64,
    pub encoding: String,
    pub revision: String,
    pub kind: DocKind,
    pub missing: bool,
}
impl From<TextFile> for OpenDoc {
    fn from(file: TextFile) -> Self {
        let key = path_key(&file.path);
        let kind = doc_kind(&file.path);
        Self {
            key,
            kind,
            missing: false,
            path: file.path,
            name: file.name,
            content: file.content,
            modified: file.modified,
            size: file.size,
            encoding: file.encoding,
            revision: file.revision,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileStat {
    pub exists: bool,
    pub modified: f64,
    pub size: u64,
}
fn modified_ms(meta: &fs::Metadata) -> f64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or(0.0)
}
fn io_msg(e: std::io::Error) -> String {
    match e.kind() {
        ErrorKind::NotFound => "文件不存在".into(),
        ErrorKind::PermissionDenied => "没有读取权限".into(),
        _ => e.to_string(),
    }
}
pub fn revision(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn decode(bytes: &[u8]) -> Result<(String, &'static str), String> {
    if let Some((encoding, bom)) = encoding_rs::Encoding::for_bom(bytes) {
        let (text, _) = encoding.decode_without_bom_handling(&bytes[bom..]);
        return Ok((text.into_owned(), encoding.name()));
    }
    let head = &bytes[..bytes.len().min(8192)];
    if head.iter().filter(|b| **b == 0).count() > head.len() / 64 + 1 {
        return Err("这不是文本文件".into());
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => Ok((text.to_owned(), "UTF-8")),
        Err(_) => {
            let (text, _, _) = encoding_rs::GB18030.decode(bytes);
            Ok((text.into_owned(), "GB18030"))
        }
    }
}
fn read_limited(path: &Path) -> Result<Vec<u8>, String> {
    let file = fs::File::open(path).map_err(io_msg)?;
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(io_msg)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        Err("文件过大（超过 64 MB）".into())
    } else {
        Ok(bytes)
    }
}
pub fn read_text_file(path: &str) -> Result<TextFile, String> {
    let p = dunce::canonicalize(Path::new(path)).unwrap_or_else(|_| PathBuf::from(path));
    let meta = fs::metadata(&p).map_err(io_msg)?;
    if meta.is_dir() {
        return Err("这是一个文件夹".into());
    }
    if !meta.is_file() {
        return Err("这不是文本文件".into());
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err("文件过大（超过 64 MB）".into());
    }
    let bytes = read_limited(&p)?;
    let (content, encoding) = decode(&bytes)?;
    Ok(TextFile {
        path: p.to_string_lossy().into_owned(),
        name: p
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        content,
        modified: modified_ms(&meta),
        size: bytes.len() as u64,
        encoding: encoding.to_owned(),
        revision: revision(&bytes),
    })
}
pub fn file_stat(path: &str) -> FileStat {
    match fs::metadata(path) {
        Ok(meta) if meta.is_file() => FileStat {
            exists: true,
            modified: modified_ms(&meta),
            size: meta.len(),
        },
        _ => FileStat {
            exists: false,
            modified: 0.0,
            size: 0,
        },
    }
}
fn encode_like(original: &[u8], input: &str) -> Result<(String, Vec<u8>, &'static str), String> {
    use encoding_rs::{Encoding, GB18030, UTF_16BE, UTF_16LE, UTF_8};
    let (old, name) = decode(original)?;
    let (encoding, bom) =
        Encoding::for_bom(original).unwrap_or((if name == "GB18030" { GB18030 } else { UTF_8 }, 0));
    if encoding
        .decode_without_bom_handling_and_without_replacement(&original[bom..])
        .is_none()
    {
        return Err("原文件包含无法解码的字符，为避免丢字，未写入文件。".into());
    }
    let crlf = old.matches("\r\n").count();
    let lf = old.bytes().filter(|b| *b == b'\n').count() - crlf;
    let cr = old.bytes().filter(|b| *b == b'\r').count() - crlf;
    let newline = if crlf > 0 && crlf >= lf && crlf >= cr {
        "\r\n"
    } else if cr > lf {
        "\r"
    } else {
        "\n"
    };
    let content = input
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', newline);
    let mut bytes = original[..bom].to_vec();
    if encoding == UTF_16LE || encoding == UTF_16BE {
        for unit in content.encode_utf16() {
            bytes.extend_from_slice(&if encoding == UTF_16LE {
                unit.to_le_bytes()
            } else {
                unit.to_be_bytes()
            });
        }
    } else if encoding == UTF_8 {
        bytes.extend_from_slice(content.as_bytes());
    } else {
        let (encoded, _, lossy) = encoding.encode(&content);
        if lossy {
            return Err("原编码无法保存这些字符，草稿已保留。".into());
        }
        // Verify the encoder's actual bytes, not just its replacement flag.
        let decoded = encoding.decode_without_bom_handling_and_without_replacement(&encoded);
        if decoded.as_deref() != Some(content.as_str()) {
            return Err("原编码无法保存这些字符，草稿已保留。".into());
        }
        bytes.extend_from_slice(&encoded);
    }
    Ok((content, bytes, name))
}
pub fn save_document(path: &str, expected_revision: &str, input: &str) -> Result<TextFile, String> {
    let conflict = "原文件已被其他程序修改。草稿已保留，请先复制修改，再重新打开原文件。";
    let p = dunce::canonicalize(Path::new(path)).unwrap_or_else(|_| PathBuf::from(path));
    let meta = fs::metadata(&p).map_err(|_| "原文件不可用，草稿已保留。".to_owned())?;
    if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
        return Err(conflict.into());
    }
    if meta.permissions().readonly() {
        return Err("文件是只读的，草稿已保留。".into());
    }
    let original = read_limited(&p)?;
    if revision(&original) != expected_revision {
        return Err(conflict.into());
    }
    let (content, bytes, encoding) = encode_like(&original, input)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err("保存后会超过 64 MB，草稿已保留。".into());
    }
    let parent = p
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    temp.as_file()
        .set_permissions(meta.permissions())
        .map_err(|e| e.to_string())?;
    temp.write_all(&bytes)
        .and_then(|_| temp.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    if read_limited(&p).map_err(|_| conflict.to_owned())? != original {
        return Err(conflict.into());
    }
    let saved = temp.persist(&p).map_err(|e| e.to_string())?;
    let meta = saved.metadata().map_err(|e| e.to_string())?;
    Ok(TextFile {
        path: p.to_string_lossy().into_owned(),
        name: p
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        content,
        modified: modified_ms(&meta),
        size: meta.len(),
        encoding: encoding.into(),
        revision: revision(&bytes),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Slice {
    pub block: usize,
    pub start: usize,
    pub end: usize,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quote {
    pub block: usize,
    pub start: usize,
    pub text: String,
    pub before: String,
    pub after: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mark {
    pub id: String,
    pub quotes: Vec<Quote>,
    pub line: bool,
    pub highlight: bool,
    pub note: String,
}
fn annotation_file(data_dir: &Path, doc_key: &str) -> PathBuf {
    data_dir
        .join("annotations")
        .join(format!("{}.json", revision(path_key(doc_key).as_bytes())))
}
pub fn load_marks(data_dir: &Path, doc_key: &str) -> Result<Vec<Mark>, String> {
    match fs::read(annotation_file(data_dir, doc_key)) {
        Ok(bytes) => {
            let marks: Vec<Mark> =
                serde_json::from_slice(&bytes).map_err(|_| "批注文件格式不正确".to_owned())?;
            if marks
                .iter()
                .any(|m| m.quotes.is_empty() || m.quotes.iter().any(|q| q.text.is_empty()))
            {
                return Err("批注文件格式不正确".into());
            }
            Ok(marks)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.to_string()),
    }
}
pub fn save_marks(data_dir: &Path, doc_key: &str, marks: &[Mark]) -> Result<(), String> {
    if marks
        .iter()
        .any(|m| m.quotes.is_empty() || m.quotes.iter().any(|q| q.text.is_empty()))
    {
        return Err("批注文件格式不正确".into());
    }
    write_atomic(
        &annotation_file(data_dir, doc_key),
        &serde_json::to_vec(marks).map_err(|e| e.to_string())?,
    )
}
pub fn sorted_slices(slices: &[Slice]) -> Vec<Slice> {
    let mut ordered = slices.to_vec();
    ordered.sort_by_key(|s| (s.block, s.start));
    let mut out: Vec<Slice> = Vec::new();
    for slice in ordered {
        if let Some(last) = out.last_mut() {
            if last.block == slice.block && last.end >= slice.start {
                last.end = last.end.max(slice.end);
                continue;
            }
        }
        out.push(slice);
    }
    out
}
/// Convert a byte boundary to the frontend's UTF-16 code-unit offset.
pub fn byte_to_utf16_index(text: &str, byte: usize) -> Option<usize> {
    if byte > text.len() || !text.is_char_boundary(byte) {
        None
    } else {
        Some(text[..byte].encode_utf16().count())
    }
}
/// Returns `None` when the index lies between a surrogate pair (not a UTF-8 boundary).
pub fn utf16_to_byte_index(text: &str, index: usize) -> Option<usize> {
    let mut units = 0;
    for (byte, ch) in text.char_indices() {
        if units == index {
            return Some(byte);
        }
        units += ch.len_utf16();
        if units > index {
            return None;
        }
    }
    if units == index {
        Some(text.len())
    } else {
        None
    }
}
pub fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}
/// Exact code-unit slicing, including potentially unpaired surrogates.
pub fn utf16_slice_units(text: &str, start: usize, end: usize) -> Vec<u16> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let start = start.min(units.len());
    let end = end.min(units.len()).max(start);
    units[start..end].to_vec()
}
/// Rust strings cannot contain unpaired surrogates; only a split surrogate is replaced.
pub fn utf16_slice(text: &str, start: usize, end: usize) -> String {
    String::from_utf16_lossy(&utf16_slice_units(text, start, end))
}
pub fn quote_slice(block_texts: &[String], slice: Slice) -> Option<Quote> {
    let text = block_texts.get(slice.block)?;
    let len = utf16_len(text);
    if slice.start >= slice.end || slice.end > len {
        return None;
    }
    Some(Quote {
        block: slice.block,
        start: slice.start,
        text: utf16_slice(text, slice.start, slice.end),
        before: utf16_slice(text, slice.start.saturating_sub(24), slice.start),
        after: utf16_slice(text, slice.end, slice.end.saturating_add(24)),
    })
}
pub fn locate_quote(block_texts: &[String], quote: &Quote) -> Option<Slice> {
    let text: Vec<u16> = quote.text.encode_utf16().collect();
    let before: Vec<u16> = quote.before.encode_utf16().collect();
    let after: Vec<u16> = quote.after.encode_utf16().collect();
    if text.is_empty() {
        return None;
    }
    if let Some(original) = block_texts.get(quote.block) {
        let candidate: Vec<u16> = original.encode_utf16().collect();
        if let Some(end) = quote.start.checked_add(text.len()) {
            if end <= candidate.len()
                && candidate[quote.start..end] == text
                && candidate[quote.start.saturating_sub(24)..quote.start] == before
                && candidate[end..end.saturating_add(24).min(candidate.len())] == after
            {
                return Some(Slice {
                    block: quote.block,
                    start: quote.start,
                    end,
                });
            }
        }
    }
    let mut best = None;
    let mut score: Option<usize> = None;
    for (block, source) in block_texts.iter().enumerate() {
        let candidate: Vec<u16> = source.encode_utf16().collect();
        let mut offset = 0usize;
        while offset
            .checked_add(text.len())
            .is_some_and(|end| end <= candidate.len())
        {
            let end = offset + text.len();
            if candidate[offset..end] != text {
                offset += 1;
                continue;
            }
            let mut left = 0;
            let mut right = 0;
            while left < before.len()
                && left < offset
                && candidate[offset - left - 1] == before[before.len() - left - 1]
            {
                left += 1;
            }
            while right < after.len()
                && end + right < candidate.len()
                && candidate[end + right] == after[right]
            {
                right += 1;
            }
            let rank = left + right;
            if score.map_or(true, |s| rank > s) {
                score = Some(rank);
                best = Some(Slice {
                    block,
                    start: offset,
                    end,
                });
            } else if score == Some(rank) {
                best = None;
            }
            offset = end; // Original JS indexOf advances by quote.text.length, not one unit.
        }
    }
    best
}
pub fn new_mark_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    thread_local! { static THREAD_TOKEN: u8 = const { 0 }; }
    let mut hash = Sha256::new();
    hash.update(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
            .to_le_bytes(),
    );
    hash.update(std::process::id().to_le_bytes());
    hash.update(COUNTER.fetch_add(1, Ordering::Relaxed).to_le_bytes());
    hash.update(format!("{:?}", std::thread::current().id()).as_bytes());
    THREAD_TOKEN.with(|token| hash.update((token as *const u8 as usize).to_le_bytes()));
    let stack_token = 0u8;
    hash.update((&stack_token as *const u8 as usize).to_le_bytes());
    let digest = hash.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!("{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7], bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15])
}

fn split_hotkey(acc: &str) -> (Vec<&str>, &str) {
    let mut parts: Vec<&str> = acc.split('+').filter(|s| !s.is_empty()).collect();
    let key = parts.pop().unwrap_or("");
    (parts, key)
}
fn modifier_label(m: &str) -> &str {
    match m {
        "Super" => "Win",
        "Menu" => "菜单键",
        _ => m,
    }
}
fn key_label(key: &str) -> String {
    match key {
        "Backquote" => "`",
        "Minus" => "-",
        "Equal" => "=",
        "BracketLeft" => "[",
        "BracketRight" => "]",
        "Backslash" => "\\",
        "Semicolon" => ";",
        "Quote" => "'",
        "Comma" => ",",
        "Period" => ".",
        "Slash" => "/",
        "ArrowUp" => "↑",
        "ArrowDown" => "↓",
        "ArrowLeft" => "←",
        "ArrowRight" => "→",
        "PageUp" => "PgUp",
        "PageDown" => "PgDn",
        "Delete" => "Del",
        "Insert" => "Ins",
        "ScrollLock" => "ScrLk",
        "ContextMenu" => "菜单键",
        "Numpad0" => "Num0/Ins",
        "Numpad1" => "Num1/End",
        "Numpad2" => "Num2/↓",
        "Numpad3" => "Num3/PgDn",
        "Numpad4" => "Num4/←",
        "Numpad5" => "Num5",
        "Numpad6" => "Num6/→",
        "Numpad7" => "Num7/Home",
        "Numpad8" => "Num8/↑",
        "Numpad9" => "Num9/PgUp",
        "NumpadAdd" => "Num+",
        "NumpadSubtract" => "Num-",
        "NumpadMultiply" => "Num*",
        "NumpadDivide" => "Num/",
        "NumpadDecimal" => "Num./Del",
        "NumpadEnter" => "NumEnter",
        _ => {
            return key
                .strip_prefix("Key")
                .or_else(|| key.strip_prefix("Digit"))
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    key.strip_prefix("Numpad")
                        .map(|s| format!("Num{s}"))
                        .unwrap_or_else(|| key.to_owned())
                })
        }
    }
    .to_owned()
}
pub fn format_hotkey(acc: &str) -> String {
    if acc.is_empty() {
        return "未设置".into();
    }
    let (mods, key) = split_hotkey(acc);
    let mut labels: Vec<String> = mods
        .into_iter()
        .map(|m| modifier_label(m).to_owned())
        .collect();
    labels.push(key_label(key));
    labels.join(" ")
}
pub fn format_pair(a: &str, b: &str) -> String {
    if a.is_empty() && b.is_empty() {
        return String::new();
    }
    if a.is_empty() || b.is_empty() {
        return format_hotkey(if a.is_empty() { b } else { a });
    }
    let (am, ak) = split_hotkey(a);
    let (bm, bk) = split_hotkey(b);
    if am == bm {
        let mut labels: Vec<String> = am
            .into_iter()
            .map(|m| modifier_label(m).to_owned())
            .collect();
        labels.push(format!("{}/{}", key_label(ak), key_label(bk)));
        labels.join(" ")
    } else {
        format!("{} / {}", format_hotkey(a), format_hotkey(b))
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordOutcome {
    Pending(String),
    Done(String),
    Error(String),
    Cancel,
    Clear,
}
/// Physical key decoding shared with the low-level keyboard hook. NumLock is irrelevant.
pub fn physical_key_name(vk: u32, scan_code: u32, is_extended: bool) -> Option<String> {
    let scan = scan_code & 0xff;
    if !is_extended {
        let keypad = match scan {
            0x52 => Some("Numpad0"),
            0x4f => Some("Numpad1"),
            0x50 => Some("Numpad2"),
            0x51 => Some("Numpad3"),
            0x4b => Some("Numpad4"),
            0x4c => Some("Numpad5"),
            0x4d => Some("Numpad6"),
            0x47 => Some("Numpad7"),
            0x48 => Some("Numpad8"),
            0x49 => Some("Numpad9"),
            0x53 => Some("NumpadDecimal"),
            0x37 if vk == 0x6a => Some("NumpadMultiply"),
            0x4a => Some("NumpadSubtract"),
            0x4e => Some("NumpadAdd"),
            _ => None,
        };
        if let Some(key) = keypad {
            return Some(key.to_owned());
        }
    } else if vk == 0x0d {
        return Some("NumpadEnter".into());
    }
    if (0x41..=0x5a).contains(&vk) {
        return Some(format!("Key{}", char::from_u32(vk)?));
    }
    if (0x30..=0x39).contains(&vk) {
        return Some(format!("Digit{}", char::from_u32(vk)?));
    }
    if (0x70..=0x87).contains(&vk) {
        return Some(format!("F{}", vk - 0x6f));
    }
    if (0x60..=0x69).contains(&vk) {
        return Some(format!("Numpad{}", vk - 0x60));
    }
    Some(
        match vk {
            0x6a => "NumpadMultiply",
            0x6b => "NumpadAdd",
            0x6d => "NumpadSubtract",
            0x6e => "NumpadDecimal",
            0x6f => "NumpadDivide",
            0x26 => "ArrowUp",
            0x28 => "ArrowDown",
            0x25 => "ArrowLeft",
            0x27 => "ArrowRight",
            0x21 => "PageUp",
            0x22 => "PageDown",
            0x24 => "Home",
            0x23 => "End",
            0x2d => "Insert",
            0x2e => "Delete",
            0xc0 => "Backquote",
            0xbd => "Minus",
            0xbb => "Equal",
            0xdb => "BracketLeft",
            0xdd => "BracketRight",
            0xdc => "Backslash",
            0xba => "Semicolon",
            0xde => "Quote",
            0xbc => "Comma",
            0xbe => "Period",
            0xbf => "Slash",
            0x20 => "Space",
            0x0d => "Enter",
            0x09 => "Tab",
            0x08 => "Backspace",
            0x1b => "Escape",
            0x13 => "Pause",
            0x91 => "ScrollLock",
            0x5d => "ContextMenu",
            _ => return None,
        }
        .to_owned(),
    )
}
pub fn is_reserved_hotkey(value: &str) -> bool {
    matches!(
        value,
        "Alt+Tab"
            | "Alt+F4"
            | "Alt+Space"
            | "Alt+Escape"
            | "Ctrl+Escape"
            | "Ctrl+Alt+Delete"
            | "Ctrl+Shift+Escape"
    )
}
pub fn safe_bare_key(key: &str) -> bool {
    matches!(key, "Pause" | "ScrollLock" | "Insert" | "ContextMenu")
        || key.starts_with("Numpad")
        || key
            .strip_prefix('F')
            .and_then(|s| s.parse::<u32>().ok())
            .is_some_and(|n| (1..=24).contains(&n))
}
/// VK_APPS with `menu_held=false`: first press (Pending). With `true`: standalone release (Done).
/// A recorder tracks VK_APPS locally; use `record_hotkey_key_up` for real key-up messages.
#[allow(clippy::too_many_arguments)]
pub fn record_hotkey_key(
    vk: u32,
    scan_code: u32,
    is_extended: bool,
    ctrl: bool,
    alt: bool,
    shift: bool,
    win: bool,
    menu_held: bool,
    action: HotkeyAction,
) -> RecordOutcome {
    let mut mods = Vec::new();
    if ctrl {
        mods.push("Ctrl");
    }
    if alt {
        mods.push("Alt");
    }
    if shift {
        mods.push("Shift");
    }
    if win {
        mods.push("Super");
    }
    if menu_held && vk != 0x5d {
        mods.push("Menu");
    }
    if matches!(vk, 0x10..=0x12 | 0xa0..=0xa5 | 0x5b | 0x5c) {
        return RecordOutcome::Pending(if mods.is_empty() {
            String::new()
        } else {
            format!(
                "{} …",
                mods.iter()
                    .map(|m| modifier_label(m))
                    .collect::<Vec<_>>()
                    .join(" ")
            )
        });
    }
    let Some(key) = physical_key_name(vk, scan_code, is_extended) else {
        return RecordOutcome::Error("不支持这个按键，请换一个组合键".into());
    };
    if mods.is_empty() && vk != 0x5d {
        if key == "Escape" {
            return RecordOutcome::Cancel;
        }
        if key == "Backspace" || key == "Delete" {
            return RecordOutcome::Clear;
        }
    }
    let value = mods
        .into_iter()
        .chain(Some(key.as_str()))
        .collect::<Vec<_>>()
        .join("+");
    if is_reserved_hotkey(&value) {
        return RecordOutcome::Error("这是系统保留的组合键，请换一个".into());
    }
    if action.is_global() && !value.contains('+') && !safe_bare_key(&key) {
        return RecordOutcome::Error(
            "请配合 Ctrl / Alt / Shift / 菜单键使用，避免和游戏按键冲突（功能键除外）".into(),
        );
    }
    if vk == 0x5d && !menu_held {
        RecordOutcome::Pending(format!("{} …", format_hotkey(&value)))
    } else {
        RecordOutcome::Done(value)
    }
}
#[allow(clippy::too_many_arguments)]
pub fn record_hotkey_key_up(
    vk: u32,
    scan_code: u32,
    is_extended: bool,
    ctrl: bool,
    alt: bool,
    shift: bool,
    win: bool,
    menu_held: bool,
    action: HotkeyAction,
) -> RecordOutcome {
    if vk == 0x5d && menu_held {
        record_hotkey_key(
            vk,
            scan_code,
            is_extended,
            ctrl,
            alt,
            shift,
            win,
            true,
            action,
        )
    } else {
        RecordOutcome::Pending(String::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn state_is_field_tolerant() {
        let s = parse_state_json(Some(
            r#"{"settings":{"fontSize":99,"overlayOpacity":-1,"hotkeys":{"peek":"","adjust":4},"hotkeyEnabled":{"peek":false,"adjust":"bad"}},"openFiles":["a",42,"b"]}"#,
        ));
        assert_eq!(s.settings.font_size, 32.0);
        assert_eq!(s.settings.overlay_opacity, 0.0);
        assert_eq!(s.settings.hotkeys.peek, "");
        assert_eq!(s.settings.hotkeys.adjust, "Alt+Shift+Backquote");
        assert!(!s.settings.hotkey_enabled.peek);
        assert!(s.settings.hotkey_enabled.adjust);
        assert_eq!(s.open_files, ["a", "b"]);
        assert_eq!(
            serde_json::to_value(&s.settings).unwrap()["closeAction"],
            "ask"
        );
    }
    #[test]
    fn annotations_use_utf16_and_unique_context() {
        let blocks = vec!["前😀中文后".to_owned()];
        let slice = Slice {
            block: 0,
            start: 3,
            end: 5,
        };
        let quote = quote_slice(&blocks, slice).unwrap();
        assert_eq!(quote.text, "中文");
        assert_eq!(locate_quote(&blocks, &quote), Some(slice));
        assert_eq!(
            locate_quote(
                &["甲中文乙 甲中文乙".into()],
                &Quote {
                    block: 99,
                    start: 0,
                    text: "中文".into(),
                    before: "甲".into(),
                    after: "乙".into()
                }
            ),
            None
        );
        assert_eq!(utf16_to_byte_index("😀", 1), None);
    }
    #[test]
    fn physical_keypad_and_formatting() {
        assert_eq!(
            physical_key_name(0x28, 0x50, false).as_deref(),
            Some("Numpad2")
        );
        assert_eq!(
            physical_key_name(0x28, 0x50, true).as_deref(),
            Some("ArrowDown")
        );
        assert_eq!(
            physical_key_name(0x0d, 0x1c, true).as_deref(),
            Some("NumpadEnter")
        );
        assert_eq!(format_hotkey("Menu+ArrowDown"), "菜单键 ↓");
        assert_eq!(format_hotkey("Ctrl+Period"), "Ctrl .");
        assert_eq!(format_pair("Menu+ArrowUp", "Menu+ArrowDown"), "菜单键 ↑/↓");
    }
    #[test]
    fn save_preserves_encoding_and_conflicts() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("sample.txt");
        let original = "中文\r\n原文";
        let gb = encoding_rs::GB18030.encode(original).0.into_owned();
        for bytes in [
            original.as_bytes().to_vec(),
            [b"\xef\xbb\xbf".as_slice(), original.as_bytes()].concat(),
            gb,
            [
                vec![255, 254],
                original.encode_utf16().flat_map(u16::to_le_bytes).collect(),
            ]
            .concat(),
            [
                vec![254, 255],
                original.encode_utf16().flat_map(u16::to_be_bytes).collect(),
            ]
            .concat(),
        ] {
            fs::write(&p, &bytes).unwrap();
            let saved =
                save_document(p.to_str().unwrap(), &revision(&bytes), "中文\n改写").unwrap();
            let output = fs::read(&p).unwrap();
            assert_eq!(decode(&output).unwrap().0, "中文\r\n改写");
            assert_eq!(
                encoding_rs::Encoding::for_bom(&bytes),
                encoding_rs::Encoding::for_bom(&output)
            );
            fs::write(&p, b"external").unwrap();
            assert!(save_document(p.to_str().unwrap(), &saved.revision, "stale").is_err());
            assert_eq!(fs::read(&p).unwrap(), b"external");
        }
    }
}
