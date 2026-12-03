//! Native hotkeys: registration and the low-level hook share one dedicated message thread.
//! The hook never locks a cross-thread mutex, waits, or calls application code.
use crate::state::{is_reserved_hotkey, safe_bare_key, HotkeyAction};
use std::collections::HashMap;
pub const WM_APP_HOTKEY: u32 = 0x8001;

const CTRL: u32 = 1;
const ALT: u32 = 2;
const SHIFT: u32 = 4;
const SUPER: u32 = 8;
const MENU: u32 = 16;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Binding {
    action: HotkeyAction,
    mods: u32,
    key: String,
    vk: u32,
    hook_only: bool,
    canonical: String,
}
fn key_vk(key: &str) -> Option<u32> {
    let bytes = key.as_bytes();
    if bytes.len() == 4 && key.starts_with("Key") && bytes[3].is_ascii_uppercase() {
        return Some(bytes[3] as u32);
    }
    if bytes.len() == 6 && key.starts_with("Digit") && bytes[5].is_ascii_digit() {
        return Some(bytes[5] as u32);
    }
    if bytes.len() == 7 && key.starts_with("Numpad") && bytes[6].is_ascii_digit() {
        return Some(0x60 + (bytes[6] - b'0') as u32);
    }
    if let Some(n) = key.strip_prefix('F').and_then(|s| s.parse::<u32>().ok()) {
        if (1..=24).contains(&n) && key == format!("F{n}") {
            return Some(0x6f + n);
        }
    }
    Some(match key {
        "NumpadAdd" => 0x6b,
        "NumpadSubtract" => 0x6d,
        "NumpadMultiply" => 0x6a,
        "NumpadDivide" => 0x6f,
        "NumpadDecimal" => 0x6e,
        "NumpadEnter" => 0x0d,
        "ArrowUp" => 0x26,
        "ArrowDown" => 0x28,
        "ArrowLeft" => 0x25,
        "ArrowRight" => 0x27,
        "PageUp" => 0x21,
        "PageDown" => 0x22,
        "Home" => 0x24,
        "End" => 0x23,
        "Insert" => 0x2d,
        "Delete" => 0x2e,
        "Backquote" => 0xc0,
        "Minus" => 0xbd,
        "Equal" => 0xbb,
        "BracketLeft" => 0xdb,
        "BracketRight" => 0xdd,
        "Backslash" => 0xdc,
        "Semicolon" => 0xba,
        "Quote" => 0xde,
        "Comma" => 0xbc,
        "Period" => 0xbe,
        "Slash" => 0xbf,
        "Space" => 0x20,
        "Enter" => 0x0d,
        "Tab" => 0x09,
        "Backspace" => 0x08,
        "Escape" => 0x1b,
        "Pause" => 0x13,
        "ScrollLock" => 0x91,
        "ContextMenu" => 0x5d,
        _ => return None,
    })
}
fn parse_binding(action: HotkeyAction, raw: &str) -> Result<Option<Binding>, String> {
    if raw.is_empty() {
        return Ok(None);
    }
    let parts: Vec<_> = raw.split('+').collect();
    if parts.iter().any(|s| s.is_empty()) {
        return Err("快捷键格式不正确".into());
    }
    let key = *parts.last().ok_or("快捷键格式不正确")?;
    let vk = key_vk(key).ok_or("不支持这个按键，请换一个组合键")?;
    let mut mods = 0;
    for name in &parts[..parts.len() - 1] {
        let bit = match *name {
            "Ctrl" => CTRL,
            "Alt" => ALT,
            "Shift" => SHIFT,
            "Super" => SUPER,
            "Menu" => MENU,
            _ => return Err("快捷键格式不正确".into()),
        };
        if mods & bit != 0 {
            return Err("快捷键格式不正确".into());
        }
        mods |= bit;
    }
    if key == "ContextMenu" && mods & MENU != 0 {
        return Err("菜单键不能同时作为修饰键和主键".into());
    }
    let mut canonical = Vec::new();
    for (bit, name) in [
        (CTRL, "Ctrl"),
        (ALT, "Alt"),
        (SHIFT, "Shift"),
        (SUPER, "Super"),
        (MENU, "Menu"),
    ] {
        if mods & bit != 0 {
            canonical.push(name);
        }
    }
    canonical.push(key);
    let canonical = canonical.join("+");
    if is_reserved_hotkey(&canonical) {
        return Err("这是系统保留的组合键，请换一个".into());
    }
    if action.is_global() && mods == 0 && !safe_bare_key(key) {
        return Err(
            "请配合 Ctrl / Alt / Shift / 菜单键使用，避免和游戏按键冲突（功能键除外）".into(),
        );
    }
    Ok(Some(Binding {
        action,
        mods,
        key: key.to_owned(),
        vk,
        hook_only: mods & MENU != 0 || key == "ContextMenu" || key.starts_with("Numpad"),
        canonical,
    }))
}
fn validate_bindings(
    effective: &HashMap<HotkeyAction, String>,
) -> (Vec<Binding>, HashMap<HotkeyAction, String>) {
    let mut bindings: Vec<Binding> = Vec::new();
    let mut errors = HashMap::new();
    for action in HotkeyAction::ALL {
        match parse_binding(
            action,
            effective.get(&action).map(String::as_str).unwrap_or(""),
        ) {
            Ok(Some(binding)) => bindings.push(binding),
            Ok(None) => {}
            Err(error) => {
                errors.insert(action, error);
            }
        }
    }
    for i in 0..bindings.len() {
        for j in i + 1..bindings.len() {
            if bindings[i].canonical == bindings[j].canonical {
                errors
                    .entry(bindings[i].action)
                    .or_insert_with(|| format!("与「{}」重复", bindings[j].action.label()));
                errors
                    .entry(bindings[j].action)
                    .or_insert_with(|| format!("与「{}」重复", bindings[i].action.label()));
            }
        }
    }
    bindings.retain(|b| !errors.contains_key(&b.action));
    (bindings, errors)
}

#[cfg(windows)]
mod native {
    use super::*;
    use crate::state::physical_key_name;
    use std::{
        cell::RefCell,
        collections::HashSet,
        ffi::c_void,
        sync::{
            atomic::{AtomicBool, Ordering},
            mpsc, Mutex,
        },
        thread::{self, JoinHandle},
        time::Duration,
    };
    use windows::{
        core::PCWSTR,
        Win32::{
            Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM},
            System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
            UI::{
                Input::KeyboardAndMouse::{
                    GetAsyncKeyState, RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS,
                    MOD_NOREPEAT,
                },
                WindowsAndMessaging::{
                    CallNextHookEx, DispatchMessageW, GetMessageW, PeekMessageW, PostMessageW,
                    PostThreadMessageW, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx,
                    HHOOK, KBDLLHOOKSTRUCT, LLKHF_EXTENDED, MSG, PM_NOREMOVE, WH_KEYBOARD_LL,
                    WM_HOTKEY, WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
                },
            },
        },
    };
    const WM_COMMANDS: u32 = 0x8002;
    const HOTKEY_ID_BASE: i32 = 0x4e00;
    const REGISTER_ERROR: &str = "注册失败，可能已被其他程序占用";
    type Errors = HashMap<HotkeyAction, String>;
    enum Command {
        Apply(HashMap<HotkeyAction, String>, bool, mpsc::Sender<Errors>),
        Overlay(bool),
        Suspend(bool),
    }
    /// Owned physical identity remains stable even if NumLock or modifier state changes.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    struct Physical {
        scan: u32,
        extended: bool,
        fallback_vk: u32,
    }
    impl Physical {
        fn of(event: &KBDLLHOOKSTRUCT) -> Self {
            Self {
                scan: event.scanCode & 0xff,
                extended: event.flags.contains(LLKHF_EXTENDED),
                fallback_vk: if event.scanCode == 0 { event.vkCode } else { 0 },
            }
        }
    }
    #[derive(Clone, Copy)]
    struct Press {
        physical: Physical,
        released: bool,
    }
    struct LiveBinding {
        binding: Binding,
        registered: bool,
        enabled: bool,
    }
    struct ThreadState {
        target_hwnd: isize,
        bindings: Vec<LiveBinding>,
        errors: Errors,
        overlay_visible: bool,
        suspended: bool,
        // Hook-thread-local state: no cross-thread lock in the callback.
        keys: [bool; 256],
        down: HashSet<Physical>,
        consumed: HashSet<Physical>,
        active: HashMap<HotkeyAction, Physical>,
        pending_system: HashMap<HotkeyAction, Press>,
        pending_menu: Option<(HotkeyAction, Physical)>,
        menu_used: bool,
        menu_swallowed: bool,
    }
    thread_local! { static STATE: RefCell<Option<ThreadState>> = const { RefCell::new(None) }; }
    impl ThreadState {
        fn new(target_hwnd: isize) -> Self {
            let mut keys = [false; 256];
            for vk in [0xa0usize, 0xa1, 0xa2, 0xa3, 0xa4, 0xa5, 0x5b, 0x5c, 0x5d] {
                keys[vk] = unsafe { GetAsyncKeyState(vk as i32) } < 0;
            }
            Self {
                target_hwnd,
                bindings: Vec::new(),
                errors: HashMap::new(),
                overlay_visible: false,
                suspended: false,
                keys,
                down: HashSet::new(),
                consumed: HashSet::new(),
                active: HashMap::new(),
                pending_system: HashMap::new(),
                pending_menu: None,
                menu_used: false,
                menu_swallowed: false,
            }
        }
        fn post(&self, action: HotkeyAction, pressed: bool) {
            // PostMessage queues only; the application's window procedure runs on its own thread.
            let _ = unsafe {
                PostMessageW(
                    Some(HWND(self.target_hwnd as *mut c_void)),
                    WM_APP_HOTKEY,
                    WPARAM(action.index()),
                    LPARAM(if pressed { 1 } else { 0 }),
                )
            };
        }
        fn mods(&self) -> u32 {
            let mut mods = 0;
            if self.keys[0xa2] || self.keys[0xa3] {
                mods |= CTRL;
            }
            if self.keys[0xa4] || self.keys[0xa5] {
                mods |= ALT;
            }
            if self.keys[0xa0] || self.keys[0xa1] {
                mods |= SHIFT;
            }
            if self.keys[0x5b] || self.keys[0x5c] {
                mods |= SUPER;
            }
            if self.keys[0x5d] {
                mods |= MENU;
            }
            mods
        }
        fn update_key(&mut self, event: &KBDLLHOOKSTRUCT, pressed: bool) {
            let vk = match event.vkCode {
                0x10 => {
                    if event.scanCode & 0xff == 0x36 {
                        0xa1
                    } else {
                        0xa0
                    }
                }
                0x11 => {
                    if event.flags.contains(LLKHF_EXTENDED) {
                        0xa3
                    } else {
                        0xa2
                    }
                }
                0x12 => {
                    if event.flags.contains(LLKHF_EXTENDED) {
                        0xa5
                    } else {
                        0xa4
                    }
                }
                vk => vk,
            };
            if let Some(state) = self.keys.get_mut(vk as usize) {
                *state = pressed;
            }
        }
        fn release_all(&mut self) {
            for (action, _) in self.active.drain().collect::<Vec<_>>() {
                self.post(action, false);
            }
            self.pending_system.clear();
            self.pending_menu = None;
            self.consumed.clear();
            self.menu_swallowed = false;
            self.menu_used = false;
        }
        fn unregister_all(&mut self) {
            for live in &mut self.bindings {
                if live.registered {
                    let _ = unsafe {
                        UnregisterHotKey(None, HOTKEY_ID_BASE + live.binding.action.index() as i32)
                    };
                    live.registered = false;
                }
                live.enabled = false;
            }
        }
        fn apply(&mut self, effective: &HashMap<HotkeyAction, String>, visible: bool) -> Errors {
            self.release_all();
            self.unregister_all();
            let (bindings, errors) = validate_bindings(effective);
            self.errors = errors;
            self.bindings = bindings
                .into_iter()
                .map(|binding| LiveBinding {
                    binding,
                    registered: false,
                    enabled: false,
                })
                .collect();
            self.overlay_visible = visible;
            self.reconcile();
            self.errors.clone()
        }
        fn reconcile(&mut self) {
            let mut release = Vec::new();
            for live in &mut self.bindings {
                let desired =
                    !self.suspended && (live.binding.action.is_global() || self.overlay_visible);
                if !desired {
                    if live.registered {
                        let _ = unsafe {
                            UnregisterHotKey(
                                None,
                                HOTKEY_ID_BASE + live.binding.action.index() as i32,
                            )
                        };
                        live.registered = false;
                    }
                    live.enabled = false;
                    release.push(live.binding.action);
                    continue;
                }
                if live.binding.hook_only {
                    live.enabled = true;
                    continue;
                }
                if !live.registered {
                    let mut mods = MOD_NOREPEAT.0;
                    if live.binding.mods & ALT != 0 {
                        mods |= 0x1;
                    }
                    if live.binding.mods & CTRL != 0 {
                        mods |= 0x2;
                    }
                    if live.binding.mods & SHIFT != 0 {
                        mods |= 0x4;
                    }
                    if live.binding.mods & SUPER != 0 {
                        mods |= 0x8;
                    }
                    match unsafe {
                        RegisterHotKey(
                            None,
                            HOTKEY_ID_BASE + live.binding.action.index() as i32,
                            HOT_KEY_MODIFIERS(mods),
                            live.binding.vk,
                        )
                    } {
                        Ok(()) => {
                            live.registered = true;
                            self.errors.remove(&live.binding.action);
                        }
                        Err(_) => {
                            self.errors
                                .insert(live.binding.action, REGISTER_ERROR.into());
                        }
                    }
                }
                live.enabled = live.registered;
            }
            for action in release {
                if self.active.remove(&action).is_some() {
                    self.post(action, false);
                }
                self.pending_system.remove(&action);
                if self.pending_menu.is_some_and(|(a, _)| a == action) {
                    self.pending_menu = None;
                }
            }
            let menu_enabled = self.bindings.iter().any(|l| {
                l.enabled && (l.binding.mods & MENU != 0 || l.binding.key == "ContextMenu")
            });
            if !menu_enabled {
                self.menu_swallowed = false;
                self.pending_menu = None;
            }
            if self.suspended || !self.overlay_visible {
                // No navigation-key interception is allowed while the overlay is hidden.
                let active_physical: HashSet<_> = self.active.values().copied().collect();
                self.consumed.retain(|p| active_physical.contains(p));
            }
        }
        fn overlay(&mut self, visible: bool) {
            if self.overlay_visible != visible {
                self.overlay_visible = visible;
                self.reconcile();
            }
        }
        fn suspend(&mut self, suspended: bool) {
            if self.suspended == suspended {
                return;
            }
            self.suspended = suspended;
            if suspended {
                self.release_all();
            }
            self.reconcile();
        }
        fn hotkey(&mut self, id: usize) {
            let Some(index) = id.checked_sub(HOTKEY_ID_BASE as usize) else {
                return;
            };
            let Some(action) = HotkeyAction::ALL.get(index).copied() else {
                return;
            };
            let Some(binding_mods) = self
                .bindings
                .iter()
                .find(|l| l.binding.action == action && l.enabled && l.registered)
                .map(|l| l.binding.mods)
            else {
                return;
            };
            if self.suspended || (!action.is_global() && !self.overlay_visible) {
                return;
            }
            if self.active.contains_key(&action) {
                return;
            }
            // The low-level hook is normally called before the queued WM_HOTKEY is dispatched.
            // A very quick release may arrive first: preserve both edges, never leave Peek stuck.
            let press = self.pending_system.remove(&action);
            if let Some(press) = press {
                self.post(action, true);
                if press.released
                    || !self.down.contains(&press.physical)
                    || self.mods() & binding_mods != binding_mods
                {
                    self.post(action, false);
                } else {
                    self.active.insert(action, press.physical);
                }
            } else {
                // RegisterHotKey uses virtual keys: a NumLock-off Numpad2 can also generate
                // VK_DOWN. No matching physical observation means it must NOT trigger ArrowDown.
                // The same rule rejects synthetic WM_HOTKEY messages and stale reconfiguration.
                return;
            }
        }
        fn keyboard(&mut self, event: &KBDLLHOOKSTRUCT, pressed: bool) -> bool {
            let physical = Physical::of(event);
            let was_down = self.down.contains(&physical);
            if pressed {
                self.down.insert(physical);
            } else {
                self.down.remove(&physical);
            }
            self.update_key(event, pressed);
            if self.suspended {
                return false;
            }
            let key = physical_key_name(
                event.vkCode,
                event.scanCode,
                event.flags.contains(LLKHF_EXTENDED),
            );
            let mods = self.mods();
            if !pressed {
                for pending in self.pending_system.values_mut() {
                    if pending.physical == physical {
                        pending.released = true;
                    }
                }
                let released: Vec<_> = self
                    .active
                    .iter()
                    .filter_map(|(a, p)| {
                        let binding = self.bindings.iter().find(|l| l.binding.action == *a);
                        let missing_modifier =
                            binding.is_some_and(|l| mods & l.binding.mods != l.binding.mods);
                        if *p == physical || missing_modifier {
                            Some(*a)
                        } else {
                            None
                        }
                    })
                    .collect();
                for action in released {
                    self.active.remove(&action);
                    self.post(action, false);
                }
                let consumed = self.consumed.remove(&physical);
                if event.vkCode == 0x5d {
                    let swallow = self.menu_swallowed || consumed;
                    if !self.menu_used {
                        if let Some((action, _)) = self.pending_menu.take() {
                            if self
                                .bindings
                                .iter()
                                .any(|l| l.enabled && l.binding.action == action)
                            {
                                self.post(action, true);
                                self.post(action, false);
                            }
                        }
                    }
                    self.pending_menu = None;
                    self.menu_used = false;
                    self.menu_swallowed = false;
                    return swallow;
                }
                return consumed;
            }
            if was_down {
                return self.consumed.contains(&physical)
                    || (event.vkCode == 0x5d && self.menu_swallowed);
            }
            if event.vkCode == 0x5d {
                self.menu_used = false;
                self.pending_menu = None;
                let menu_combinations = self
                    .bindings
                    .iter()
                    .any(|l| l.enabled && l.binding.mods & MENU != 0);
                let standalone = self
                    .bindings
                    .iter()
                    .find(|l| {
                        l.enabled
                            && l.binding.key == "ContextMenu"
                            && l.binding.mods == (mods & !MENU)
                    })
                    .map(|l| l.binding.action);
                self.menu_swallowed = menu_combinations || standalone.is_some();
                if self.menu_swallowed {
                    self.consumed.insert(physical);
                }
                if let Some(action) = standalone {
                    if menu_combinations {
                        self.pending_menu = Some((action, physical));
                    } else {
                        self.post(action, true);
                        self.active.insert(action, physical);
                    }
                }
                return self.menu_swallowed;
            }
            let Some(key) = key else {
                return false;
            };
            // Pressing another non-modifier while Menu is held disqualifies a standalone Menu tap,
            // even when the other key has no registered binding.
            if self.keys[0x5d] {
                self.menu_used = true;
                self.pending_menu = None;
            }
            let matching = self
                .bindings
                .iter()
                .find(|l| l.enabled && l.binding.key == key && l.binding.mods == mods)
                .map(|l| (l.binding.action, l.binding.hook_only));
            let Some((action, hook_only)) = matching else {
                return false;
            };
            if hook_only {
                self.consumed.insert(physical);
                if !self.active.contains_key(&action) {
                    self.active.insert(action, physical);
                    self.post(action, true);
                }
                true
            } else {
                // RegisterHotKey owns press delivery and occupancy detection. The hook merely
                // records the physical identity so its eventual release can be forwarded.
                self.pending_system.insert(
                    action,
                    Press {
                        physical,
                        released: false,
                    },
                );
                false
            }
        }
    }
    unsafe extern "system" fn keyboard_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if code >= 0 && lp.0 != 0 {
            let message = wp.0 as u32;
            let pressed = match message {
                WM_KEYDOWN | WM_SYSKEYDOWN => Some(true),
                WM_KEYUP | WM_SYSKEYUP => Some(false),
                _ => None,
            };
            if let Some(pressed) = pressed {
                let event = &*(lp.0 as *const KBDLLHOOKSTRUCT);
                let swallow = STATE.with(|slot| {
                    // Reentrant Windows callbacks must not panic across the FFI boundary.
                    slot.try_borrow_mut()
                        .ok()
                        .and_then(|mut s| s.as_mut().map(|s| s.keyboard(event, pressed)))
                        .unwrap_or(false)
                });
                if swallow {
                    return LRESULT(1);
                }
            }
        }
        CallNextHookEx(None, code, wp, lp)
    }
    fn with_state(f: impl FnOnce(&mut ThreadState)) {
        STATE.with(|slot| {
            if let Some(state) = slot.borrow_mut().as_mut() {
                f(state);
            }
        });
    }
    fn run_thread(
        target: isize,
        receiver: mpsc::Receiver<Command>,
        ready: mpsc::Sender<Result<u32, String>>,
    ) {
        let id = unsafe { GetCurrentThreadId() };
        let mut msg = MSG::default();
        // Force creation of this thread's message queue before publishing its id.
        unsafe {
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
        }
        STATE.with(|slot| *slot.borrow_mut() = Some(ThreadState::new(target)));
        let module = unsafe { GetModuleHandleW(PCWSTR::null()) }
            .ok()
            .map(|m| HINSTANCE(m.0));
        let hook: HHOOK =
            match unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook), module, 0) } {
                Ok(hook) => hook,
                Err(error) => {
                    STATE.with(|slot| *slot.borrow_mut() = None);
                    let _ = ready.send(Err(format!("无法启动键盘钩子：{error}")));
                    return;
                }
            };
        if ready.send(Ok(id)).is_err() {
            unsafe {
                let _ = UnhookWindowsHookEx(hook);
            }
            STATE.with(|slot| *slot.borrow_mut() = None);
            return;
        }
        loop {
            let status = unsafe { GetMessageW(&mut msg, None, 0, 0) }.0;
            if status <= 0 {
                break;
            }
            if msg.message == WM_COMMANDS {
                while let Ok(command) = receiver.try_recv() {
                    with_state(|s| match command {
                        Command::Apply(bindings, visible, reply) => {
                            let _ = reply.send(s.apply(&bindings, visible));
                        }
                        Command::Overlay(visible) => s.overlay(visible),
                        Command::Suspend(suspended) => s.suspend(suspended),
                    });
                }
            } else if msg.message == WM_HOTKEY {
                with_state(|s| s.hotkey(msg.wParam.0));
            } else {
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
        with_state(|s| {
            s.release_all();
            s.unregister_all();
        });
        unsafe {
            let _ = UnhookWindowsHookEx(hook);
        }
        STATE.with(|slot| *slot.borrow_mut() = None);
        // Drop queued reply senders, unblocking any caller waiting during shutdown.
        drop(receiver);
    }
    pub struct HotkeyManager {
        thread_id: u32,
        sender: mpsc::Sender<Command>,
        join: Mutex<Option<JoinHandle<()>>>,
        stopped: AtomicBool,
        // Serialize configure/send with shutdown so a command cannot be queued behind WM_QUIT.
        commands: Mutex<()>,
    }
    impl HotkeyManager {
        pub fn start(target_hwnd: isize) -> Result<Self, String> {
            if target_hwnd == 0 {
                return Err("热键目标窗口无效".into());
            }
            let (sender, receiver) = mpsc::channel();
            let (ready_tx, ready_rx) = mpsc::channel();
            let join = thread::Builder::new()
                .name("neumo-hotkeys".into())
                .spawn(move || run_thread(target_hwnd, receiver, ready_tx))
                .map_err(|e| e.to_string())?;
            match ready_rx.recv() {
                Ok(Ok(thread_id)) => Ok(Self {
                    thread_id,
                    sender,
                    join: Mutex::new(Some(join)),
                    stopped: AtomicBool::new(false),
                    commands: Mutex::new(()),
                }),
                Ok(Err(error)) => {
                    let _ = join.join();
                    Err(error)
                }
                Err(_) => {
                    let _ = join.join();
                    Err("热键线程启动失败".into())
                }
            }
        }
        fn send(&self, command: Command) -> Result<(), String> {
            let _guard = self.commands.lock().unwrap_or_else(|e| e.into_inner());
            if self.stopped.load(Ordering::Acquire) {
                return Err("热键管理器已停止".into());
            }
            self.sender
                .send(command)
                .map_err(|_| "热键线程已停止".to_owned())?;
            unsafe { PostThreadMessageW(self.thread_id, WM_COMMANDS, WPARAM(0), LPARAM(0)) }
                .map_err(|e| format!("无法通知热键线程：{e}"))
        }
        pub fn apply_bindings(
            &self,
            effective: &HashMap<HotkeyAction, String>,
            overlay_visible: bool,
        ) -> Errors {
            let (reply_tx, reply_rx) = mpsc::channel();
            let result = self.send(Command::Apply(effective.clone(), overlay_visible, reply_tx));
            let failure = match result {
                Ok(()) => match reply_rx.recv_timeout(Duration::from_secs(10)) {
                    Ok(errors) => return errors,
                    Err(mpsc::RecvTimeoutError::Timeout) => "热键线程暂未响应".to_owned(),
                    Err(mpsc::RecvTimeoutError::Disconnected) => "热键线程已停止".to_owned(),
                },
                Err(error) => error,
            };
            HotkeyAction::ALL
                .into_iter()
                .filter(|a| effective.get(a).is_some_and(|s| !s.is_empty()))
                .map(|a| (a, failure.clone()))
                .collect()
        }
        pub fn set_overlay_visible(&self, overlay_visible: bool) {
            let _ = self.send(Command::Overlay(overlay_visible));
        }
        pub fn set_suspended(&self, suspended: bool) {
            let _ = self.send(Command::Suspend(suspended));
        }
        pub fn shutdown(&self) {
            {
                let _guard = self.commands.lock().unwrap_or_else(|e| e.into_inner());
                if self.stopped.swap(true, Ordering::AcqRel) {
                    return;
                }
                unsafe {
                    let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
                }
            }
            if let Some(join) = self.join.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let _ = join.join();
            }
        }
    }
    impl Drop for HotkeyManager {
        fn drop(&mut self) {
            self.shutdown();
        }
    }
}
#[cfg(windows)]
pub use native::HotkeyManager;

#[cfg(not(windows))]
pub struct HotkeyManager;
#[cfg(not(windows))]
impl HotkeyManager {
    pub fn start(_target_hwnd: isize) -> Result<Self, String> {
        Err("原生全局热键仅支持 Windows".into())
    }
    pub fn apply_bindings(
        &self,
        effective: &HashMap<HotkeyAction, String>,
        _overlay_visible: bool,
    ) -> HashMap<HotkeyAction, String> {
        let (_, mut errors) = validate_bindings(effective);
        for action in HotkeyAction::ALL {
            if effective.get(&action).is_some_and(|s| !s.is_empty()) {
                errors
                    .entry(action)
                    .or_insert_with(|| "原生全局热键仅支持 Windows".into());
            }
        }
        errors
    }
    pub fn set_overlay_visible(&self, _overlay_visible: bool) {}
    pub fn set_suspended(&self, _suspended: bool) {}
    pub fn shutdown(&self) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn standard_and_physical_bindings_are_separate() {
        assert!(
            !parse_binding(HotkeyAction::ShowMain, "Alt+Ctrl+KeyR")
                .unwrap()
                .unwrap()
                .hook_only
        );
        assert!(
            parse_binding(HotkeyAction::Peek, "Menu+ArrowDown")
                .unwrap()
                .unwrap()
                .hook_only
        );
        assert!(
            parse_binding(HotkeyAction::Peek, "NumpadEnter")
                .unwrap()
                .unwrap()
                .hook_only
        );
        assert!(
            parse_binding(HotkeyAction::Peek, "ContextMenu")
                .unwrap()
                .unwrap()
                .hook_only
        );
        assert!(parse_binding(HotkeyAction::Peek, "Alt+Tab").is_err());
    }
    #[test]
    fn duplicates_ignore_modifier_order() {
        let map = [
            (HotkeyAction::ScrollUp, "Ctrl+Alt+ArrowUp".to_owned()),
            (HotkeyAction::ScrollDown, "Alt+Ctrl+ArrowUp".to_owned()),
        ]
        .into_iter()
        .collect();
        let (bindings, errors) = validate_bindings(&map);
        assert!(bindings.is_empty());
        assert_eq!(errors[&HotkeyAction::ScrollDown], "与「向上滚动」重复");
    }
}
