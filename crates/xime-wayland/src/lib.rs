pub mod im_v1;
pub mod im_v2;

pub mod scale;
pub mod voice_layer;

pub use im_v2::{
    Error as ErrorV2, InputMethodData, InputMethodState, Result as ResultV2, WaylandConnectionV2,
    ZwpInputMethodManagerV2, ZwpInputMethodV2,
};

pub use im_v1::{
    Error as ErrorV1, InputMethodV1Data, InputMethodV1State, Result as ResultV1,
    WaylandConnectionV1,
};
use tracing::info;

use std::os::unix::io::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

use wayland_backend::client::Backend;
use wayland_client::globals::registry_queue_init;
use wayland_client::Connection;
use xime_ui::{CandidateItem, PanelTheme};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyEvent {
    pub serial: u32,
    pub time: u32,
    pub key: u32,
    pub pressed: bool,
    /// 合成器发来的是自动重复（`wl_keyboard` 的 `Repeated`，state=2）。
    ///
    /// 必须原样转发：`zwp_input_method_context_v1.key` 的 state 参数要求
    /// 「与 wl_keyboard::key 事件一致」。把 Repeated 压成 pressed(1)，部分
    /// 客户端会当成「同一个键又按了一次」而忽略，表现为长按不连续。
    pub repeated: bool,
}

impl KeyEvent {
    /// 转发给应用时的 wl_keyboard state：0 released / 1 pressed / 2 repeated。
    pub fn forward_state(&self) -> u32 {
        if self.repeated {
            2
        } else if self.pressed {
            1
        } else {
            0
        }
    }
}

/// 指针点击事件（候选栏 / 面板 surface 局部坐标）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PointerEvent {
    pub serial: u32,
    pub time: u32,
    pub x: i32,
    pub y: i32,
    /// true = 按下，false = 释放。
    pub pressed: bool,
    /// wl_pointer button code（BTN_LEFT = 272）。
    pub button: u32,
    /// 点击是否发生在菜单面板 surface 上。
    pub on_menu: bool,
    /// 点击是否发生在语音悬浮层 surface 上（悬浮层只读，点击 = 停止听写）。
    pub on_voice: bool,
}

/// Common backend interface shared by the v1 (KWin) and v2 (GNOME/wlroots)
/// input method implementations.
pub trait ImBackend {
    fn dispatch_events(&mut self) -> Result<(), String>;
    fn is_active(&self) -> bool;
    fn pop_key_events(&self) -> Vec<KeyEvent>;
    fn pop_pointer_events(&self) -> Vec<PointerEvent>;
    fn get_modifiers(&self) -> (u32, u32, u32, u32);
    fn get_keymap_pending(&self) -> Option<(OwnedFd, usize)>;
    /// 合成器通告的按键重复参数 `(rate 次/秒, delay 毫秒)`。
    ///
    /// grab 期间合成器不再自动重复，由 daemon 按这两个值重投按下事件。
    fn repeat_info(&self) -> (i32, i32) {
        (25, 600)
    }
    fn forward_key(&self, serial: u32, time: u32, key: u32, state: u32);
    /// 把修饰键状态转发给应用。
    ///
    /// v1（grab_keyboard 模型）**必须**调用：`key` 只携带按键本身，修饰位
    /// 全靠本请求通知。漏掉它会让终端里 Ctrl+C/Ctrl+X/Ctrl+Z 全部失效——
    /// 应用收到的是一个不带 Ctrl 的孤立字符（2026-10-26 实锤）。
    ///
    /// v2（text-input-v3）由合成器自己维护修饰状态，无需转发：默认空实现。
    fn forward_modifiers(
        &self,
        _serial: u32,
        _mods_depressed: u32,
        _mods_latched: u32,
        _mods_locked: u32,
        _group: u32,
    ) {
    }
    fn commit_string(&self, text: &str);
    fn set_preedit(&self, text: &str, cursor: i32);
    fn clear_preedit(&self);
    fn flush(&self) -> Result<(), String>;
    /// 是否因「一个 seat 只能挂一个输入法」而抢不到槽位。
    ///
    /// 只有 v2 会出现：`cosmic-osk`（COSMIC 1.9+）之类先绑定的客户端占着
    /// `zwp_input_method_manager_v2` 时，后来者每次 `get_input_method` 都
    /// 立刻收到 `unavailable`。daemon 用它给用户一条能照着做的提示，
    /// v1（KWin）恒为 false。
    fn slot_unavailable(&self) -> bool {
        false
    }
    fn show_candidate_window(
        &mut self,
        candidates: &[CandidateItem],
        highlighted_index: usize,
        theme: &PanelTheme,
    ) -> Result<(), String>;
    /// 候选栏自然宽度（内容 + 菜单按钮），用于命中测试。
    fn candidate_width(&mut self, _candidates: &[CandidateItem], _theme: &PanelTheme) -> u32 {
        200
    }
    fn hide_candidate_window(&mut self);
    /// 打开面板页面（菜单/列表/网格）。数据由 daemon 注入（daemon 持有
    /// 权威状态，进页时 reload 一次），渲染随下一次 show_candidate_window 生效。
    fn show_panel(
        &mut self,
        page: xime_ui::PanelPage,
        list: &xime_ui::PanelList,
        grid: &xime_ui::PanelGrid,
    ) -> Result<(), String>;
    fn hide_panel(&mut self);
    fn show_root_window(&mut self, key: char, root: &str, theme: &PanelTheme)
        -> Result<(), String>;
    fn hide_root_window(&mut self);
    /// 是否支持独立定位的语音悬浮层（v1 输入面板 set_toplevel 可钉在
    /// 屏幕底部居中；v2 的 popup surface 只能跟随光标，不支持）。
    fn supports_voice_overlay(&self) -> bool {
        false
    }
    /// 语音悬浮层整幅重绘（固定尺寸半透明频谱面板）。不支持的后端返回
    /// Err，daemon 据此回落候选栏实时反馈。
    fn show_voice_overlay(
        &mut self,
        _view: &xime_ui::voice::VoiceView,
        _theme: &PanelTheme,
    ) -> Result<(), String> {
        Err("voice overlay not supported by this backend".into())
    }
    fn hide_voice_overlay(&mut self) {}
    /// Recreate the input method object after the compositor reports it
    /// unavailable (e.g. GNOME lock screen). No-op on v1.
    fn handle_unavailable(&mut self) -> Result<(), String>;
    /// 主动拆除连接：销毁 IM 对象并 flush，让合成器立刻注销本客户端。
    ///
    /// daemon 在 launcher 送来新 fd 时需要先拆旧连接——仅靠 `drop` 不能保证
    /// 销毁消息送达合成器，旧 IM 对象会残留在合成器侧与新的并存，两个客户端
    /// 争抢 keyboard grab 表现为 ACTIVATE/DEACTIVATE 抖动（2026-10-26 实锤）。
    fn shutdown(&mut self) -> Result<(), String>;
    /// 应用请求清空组合（v1 context.reset；v2 无此事件，恒 false）。取走即清。
    fn take_reset_pending(&self) -> bool {
        false
    }
    /// 合成器通告的表面缩放变化过（分数/整数 DPI 切换）。取走即清，
    /// daemon 据此重绘当前可见的候选窗/语音悬浮层。
    fn take_scale_changed(&self) -> bool {
        false
    }
}

impl ImBackend for im_v1::WaylandConnectionV1 {
    fn dispatch_events(&mut self) -> Result<(), String> {
        self.dispatch_events().map_err(|e| e.to_string())
    }

    fn is_active(&self) -> bool {
        self.get_state().state == im_v1::InputMethodV1State::Active
    }

    fn pop_key_events(&self) -> Vec<KeyEvent> {
        self.pop_key_events()
    }

    fn pop_pointer_events(&self) -> Vec<PointerEvent> {
        self.pop_pointer_events()
    }

    fn get_modifiers(&self) -> (u32, u32, u32, u32) {
        self.get_modifiers()
    }

    fn get_keymap_pending(&self) -> Option<(OwnedFd, usize)> {
        self.get_keymap_pending()
    }

    fn repeat_info(&self) -> (i32, i32) {
        self.repeat_info()
    }

    fn take_reset_pending(&self) -> bool {
        self.take_reset_pending()
    }

    fn take_scale_changed(&self) -> bool {
        self.take_scale_changed()
    }

    fn forward_key(&self, serial: u32, time: u32, key: u32, state: u32) {
        self.forward_key(serial, time, key, state)
    }

    fn forward_modifiers(
        &self,
        serial: u32,
        mods_depressed: u32,
        mods_latched: u32,
        mods_locked: u32,
        group: u32,
    ) {
        self.forward_modifiers(serial, mods_depressed, mods_latched, mods_locked, group)
    }

    fn commit_string(&self, text: &str) {
        self.commit_string(text)
    }

    fn set_preedit(&self, text: &str, cursor: i32) {
        self.set_preedit(text, cursor)
    }

    fn clear_preedit(&self) {
        self.clear_preedit()
    }

    fn flush(&self) -> Result<(), String> {
        self.flush().map_err(|e| e.to_string())
    }

    fn show_candidate_window(
        &mut self,
        candidates: &[CandidateItem],
        highlighted_index: usize,
        theme: &PanelTheme,
    ) -> Result<(), String> {
        self.show_candidate_window(candidates, highlighted_index, theme)
            .map_err(|e| e.to_string())
    }

    fn candidate_width(&mut self, candidates: &[CandidateItem], theme: &PanelTheme) -> u32 {
        self.candidate_width(candidates, theme)
    }

    fn hide_candidate_window(&mut self) {
        self.hide_candidate_window()
    }

    fn show_panel(
        &mut self,
        page: xime_ui::PanelPage,
        list: &xime_ui::PanelList,
        grid: &xime_ui::PanelGrid,
    ) -> Result<(), String> {
        self.show_panel(page, list, grid).map_err(|e| e.to_string())
    }

    fn hide_panel(&mut self) {
        self.hide_panel()
    }

    fn show_root_window(
        &mut self,
        key: char,
        root: &str,
        theme: &PanelTheme,
    ) -> Result<(), String> {
        self.show_root_window(key, root, theme)
            .map_err(|e| e.to_string())
    }

    fn hide_root_window(&mut self) {
        self.hide_root_window()
    }

    fn supports_voice_overlay(&self) -> bool {
        self.supports_voice_overlay()
    }

    fn show_voice_overlay(
        &mut self,
        view: &xime_ui::voice::VoiceView,
        theme: &PanelTheme,
    ) -> Result<(), String> {
        self.show_voice_overlay(view, theme)
            .map_err(|e| e.to_string())
    }

    fn hide_voice_overlay(&mut self) {
        self.hide_voice_overlay()
    }

    fn handle_unavailable(&mut self) -> Result<(), String> {
        Ok(())
    }

    fn shutdown(&mut self) -> Result<(), String> {
        self.teardown_im_objects().map_err(|e| e.to_string())
    }
}

impl ImBackend for im_v2::WaylandConnectionV2 {
    fn dispatch_events(&mut self) -> Result<(), String> {
        self.dispatch_events().map_err(|e| e.to_string())
    }

    fn slot_unavailable(&self) -> bool {
        self.slot_unavailable()
    }

    fn is_active(&self) -> bool {
        self.get_state().state == im_v2::InputMethodState::Active
    }

    fn pop_key_events(&self) -> Vec<KeyEvent> {
        self.pop_key_events()
    }

    fn pop_pointer_events(&self) -> Vec<PointerEvent> {
        self.pop_pointer_events()
    }

    fn get_modifiers(&self) -> (u32, u32, u32, u32) {
        self.get_modifiers()
    }

    fn get_keymap_pending(&self) -> Option<(OwnedFd, usize)> {
        self.get_keymap_pending()
    }

    fn repeat_info(&self) -> (i32, i32) {
        self.repeat_info()
    }

    fn take_scale_changed(&self) -> bool {
        self.take_scale_changed()
    }

    fn forward_key(&self, serial: u32, time: u32, key: u32, state: u32) {
        self.forward_key(serial, time, key, state)
    }

    fn commit_string(&self, text: &str) {
        self.commit_string(text)
    }

    fn set_preedit(&self, text: &str, cursor: i32) {
        self.set_preedit(text, cursor)
    }

    fn clear_preedit(&self) {
        self.clear_preedit()
    }

    fn flush(&self) -> Result<(), String> {
        self.flush().map_err(|e| e.to_string())
    }

    fn show_candidate_window(
        &mut self,
        candidates: &[CandidateItem],
        highlighted_index: usize,
        theme: &PanelTheme,
    ) -> Result<(), String> {
        self.show_candidate_window(candidates, highlighted_index, theme)
            .map_err(|e| e.to_string())
    }

    fn candidate_width(&mut self, candidates: &[CandidateItem], theme: &PanelTheme) -> u32 {
        self.candidate_width(candidates, theme)
    }

    fn hide_candidate_window(&mut self) {
        self.hide_candidate_window()
    }

    fn show_panel(
        &mut self,
        page: xime_ui::PanelPage,
        list: &xime_ui::PanelList,
        grid: &xime_ui::PanelGrid,
    ) -> Result<(), String> {
        self.show_panel(page, list, grid).map_err(|e| e.to_string())
    }

    fn hide_panel(&mut self) {
        self.hide_panel()
    }

    fn show_root_window(
        &mut self,
        key: char,
        root: &str,
        theme: &PanelTheme,
    ) -> Result<(), String> {
        self.show_root_window(key, root, theme)
            .map_err(|e| e.to_string())
    }

    fn hide_root_window(&mut self) {
        self.hide_root_window()
    }

    fn supports_voice_overlay(&self) -> bool {
        self.supports_voice_overlay()
    }

    fn show_voice_overlay(
        &mut self,
        view: &xime_ui::voice::VoiceView,
        theme: &PanelTheme,
    ) -> Result<(), String> {
        self.show_voice_overlay(view, theme)
            .map_err(|e| e.to_string())
    }

    fn hide_voice_overlay(&mut self) {
        self.hide_voice_overlay()
    }

    fn handle_unavailable(&mut self) -> Result<(), String> {
        self.handle_unavailable().map_err(|e| e.to_string())
    }

    fn shutdown(&mut self) -> Result<(), String> {
        self.teardown_im_objects().map_err(|e| e.to_string())
    }
}

/// Connect to the compositor via the given fd (KWin launcher handoff) and
/// select the best available input method backend: v1 (KWin 5.x) first, then
/// v2 (KWin 6.x, wlroots, GNOME).
pub fn connect_im_from_fd(fd: OwnedFd) -> Result<Box<dyn ImBackend>, String> {
    let stream = UnixStream::from(fd);
    let backend = Backend::connect(stream).map_err(|e| format!("Failed to connect: {e}"))?;
    let connection = Connection::from_backend(backend);
    connect_im_with_connection(connection, false)
}

/// Connect to the compositor via `$WAYLAND_DISPLAY` (standalone mode, e.g.
/// GNOME where there is no launcher) and select the best available backend.
pub fn connect_im_to_env() -> Result<Box<dyn ImBackend>, String> {
    let connection = Connection::connect_to_env().map_err(|e| format!("Failed to connect: {e}"))?;
    connect_im_with_connection(connection, true)
}

/// Connect to the compositor via an explicit display name (`OpenWaylandEnv`:
/// the launcher hands the display over, the daemon connects itself——e.g. the
/// daemon was D-Bus/systemd activated and can't read `$WAYLAND_DISPLAY`).
///
/// Deliberately *not* "setenv WAYLAND_DISPLAY then [`connect_im_to_env`]":
/// `set_var` is process-global and the daemon is multi-threaded
/// (tokio/tray/rime), leaving a race window for any thread reading env.
/// Resolve the socket path directly instead——same shape as
/// [`connect_im_from_fd`] (UnixStream → Backend::connect), v2 preferred.
pub fn connect_im_to_display(display_name: &str) -> Result<Box<dyn ImBackend>, String> {
    let socket_path = if Path::new(display_name).is_absolute() {
        PathBuf::from(display_name)
    } else {
        let mut path = std::env::var_os("XDG_RUNTIME_DIR").ok_or_else(|| {
            "XDG_RUNTIME_DIR not set (display name is not an absolute path)".to_string()
        })?;
        path.push(display_name);
        PathBuf::from(path)
    };
    let stream = UnixStream::connect(&socket_path)
        .map_err(|e| format!("Failed to connect to {}: {e}", socket_path.display()))?;
    let backend = Backend::connect(stream).map_err(|e| format!("Failed to create backend: {e}"))?;
    let connection = Connection::from_backend(backend);
    connect_im_with_connection(connection, true)
}

fn connect_im_with_connection(
    connection: Connection,
    prefer_v2: bool,
) -> Result<Box<dyn ImBackend>, String> {
    let (has_v1, has_v2) = {
        let (globals, _probe_queue) = registry_queue_init::<im_v1::InputMethodV1Data>(&connection)
            .map_err(|e| format!("Failed to probe globals: {e}"))?;
        (
            globals
                .contents()
                .with_list(|l| l.iter().any(|g| g.interface == "zwp_input_method_v1")),
            globals.contents().with_list(|l| {
                l.iter()
                    .any(|g| g.interface == "zwp_input_method_manager_v2")
            }),
        )
    };

    let order: &[u8] = if prefer_v2 { &[2, 1] } else { &[1, 2] };
    for &ver in order {
        match ver {
            1 if has_v1 => {
                let (globals, event_queue) = registry_queue_init(&connection)
                    .map_err(|e| format!("Failed to init registry: {e}"))?;
                let qh = event_queue.handle();
                let c = im_v1::WaylandConnectionV1::init_from_registry(
                    connection,
                    globals,
                    event_queue,
                    &qh,
                )
                .map_err(|e| e.to_string())?;
                info!("Selected Wayland IM backend: v1");
                return Ok(Box::new(c));
            }
            2 if has_v2 => {
                let (globals, event_queue) = registry_queue_init(&connection)
                    .map_err(|e| format!("Failed to init registry: {e}"))?;
                let qh = event_queue.handle();
                let mut c = im_v2::WaylandConnectionV2::init_from_registry(
                    connection,
                    globals,
                    event_queue,
                    &qh,
                )
                .map_err(|e| e.to_string())?;
                // v2 与 v1 的对象来源不同：v1 的 zwp_input_method_v1 本身就是
                // global，init 直接 bind；v2 的 init 只 bind manager，必须再
                // `manager.get_input_method(seat)` 才存在 IM 对象。
                //
                // 2026-12-29 LXQt/labwc 实锤：不调用时连接照样"成功"（manager
                // global 在 registry 里看得见），但合成器侧没有我们的 IM 对象——
                // capabilities/activate 永远不来，按键直通应用，打拼音出字母，
                // 日志里连一条事件都没有。fd 与直连两条路径都经过这里。
                c.create_input_method().map_err(|e| e.to_string())?;
                info!("Selected Wayland IM backend: v2");
                return Ok(Box::new(c));
            }

            _ => {}
        }
    }

    Err("No input method protocol available on this display".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_input_method_v1_state_default() {
        let state = InputMethodV1State::default();
        assert_eq!(state, InputMethodV1State::Inactive);
    }

    #[test]
    fn test_input_method_v1_state_equality() {
        assert_eq!(InputMethodV1State::Inactive, InputMethodV1State::Inactive);
        assert_eq!(InputMethodV1State::Active, InputMethodV1State::Active);
        assert_ne!(InputMethodV1State::Inactive, InputMethodV1State::Active);
    }

    #[test]
    fn test_input_method_v1_state_debug() {
        let debug = format!("{:?}", InputMethodV1State::Active);
        assert_eq!(debug, "Active");
    }

    #[test]
    fn test_input_method_v2_state_default() {
        let state = InputMethodState::default();
        assert_eq!(state, InputMethodState::Inactive);
    }

    #[test]
    fn test_input_method_v2_state_equality() {
        assert_eq!(InputMethodState::Inactive, InputMethodState::Inactive);
        assert_eq!(InputMethodState::Active, InputMethodState::Active);
        assert_ne!(InputMethodState::Inactive, InputMethodState::Active);
    }

    #[test]
    fn test_input_method_v2_state_debug() {
        let debug = format!("{:?}", InputMethodState::Active);
        assert_eq!(debug, "Active");
    }

    #[test]
    fn test_input_method_v1_data_default() {
        let data = InputMethodV1Data::default();
        assert_eq!(data.state, InputMethodV1State::Inactive);
        assert_eq!(data.serial, 0);
        assert!(data.surrounding_text.is_none());
    }

    #[test]
    fn test_input_method_v2_data_default() {
        let data = InputMethodData::default();
        assert_eq!(data.state, InputMethodState::Inactive);
        assert_eq!(data.serial, 0);
        assert!(data.surrounding_text.is_none());
    }

    #[test]
    fn test_key_event_creation() {
        let event = KeyEvent {
            serial: 42,
            time: 1000,
            key: 30,
            pressed: true,
            repeated: false,
        };
        assert_eq!(event.serial, 42);
        assert_eq!(event.time, 1000);
        assert_eq!(event.key, 30);
        assert!(event.pressed);
    }

    #[test]
    fn test_key_event_forward_state() {
        let base = KeyEvent {
            serial: 1,
            time: 2,
            key: 3,
            pressed: true,
            repeated: false,
        };
        assert_eq!(base.forward_state(), 1, "普通按下");
        assert_eq!(
            KeyEvent {
                pressed: false,
                ..base
            }
            .forward_state(),
            0,
            "释放"
        );
        assert_eq!(
            KeyEvent {
                pressed: true,
                repeated: true,
                ..base
            }
            .forward_state(),
            2,
            "自动重复必须保持 state=2，压成 1 会让长按被客户端忽略"
        );
    }

    #[test]
    fn test_key_event_release() {
        let event = KeyEvent {
            serial: 43,
            time: 1001,
            key: 30,
            pressed: false,
            repeated: false,
        };
        assert!(!event.pressed);
    }

    #[test]
    fn test_pointer_event_creation() {
        let event = PointerEvent {
            serial: 50,
            time: 2000,
            x: 320,
            y: 12,
            pressed: true,
            button: 272,
            on_menu: false,
            on_voice: false,
        };
        assert_eq!(event.serial, 50);
        assert_eq!(event.x, 320);
        assert_eq!(event.y, 12);
        assert!(event.pressed);
        assert_eq!(event.button, 272);
        assert!(!event.on_menu);
    }

    #[test]
    fn test_pointer_event_release() {
        let event = PointerEvent {
            serial: 51,
            time: 2001,
            x: 320,
            y: 12,
            pressed: false,
            button: 272,
            on_menu: true,
            on_voice: false,
        };
        assert!(!event.pressed);
        assert!(event.on_menu);
    }

    #[test]
    fn test_error_v1_display() {
        let err = ErrorV1::NoInputMethod;
        assert_eq!(format!("{}", err), "No input method available");
    }

    #[test]
    fn test_error_v1_no_seat() {
        let err = ErrorV1::NoSeat;
        assert_eq!(format!("{}", err), "No seat available");
    }

    #[test]
    fn test_error_v1_no_compositor() {
        let err = ErrorV1::NoCompositor;
        assert_eq!(format!("{}", err), "No compositor available");
    }

    #[test]
    fn test_error_v2_display() {
        let err = ErrorV2::NoSeat;
        assert_eq!(format!("{}", err), "No seat available");
    }

    #[test]
    fn test_error_v2_no_input_method_manager() {
        let err = ErrorV2::NoInputMethodManager;
        assert_eq!(format!("{}", err), "No input method manager available");
    }

    #[test]
    fn test_input_method_v1_data_clone() {
        let data = InputMethodV1Data::default();
        let cloned = data.clone();
        assert_eq!(cloned.state, InputMethodV1State::Inactive);
    }
}
