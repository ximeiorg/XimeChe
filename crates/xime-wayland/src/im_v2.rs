use std::os::unix::io::{AsFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::slice;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tracing::{debug, error, warn};
use wayland_backend::client::Backend;
use wayland_client;
use wayland_client::globals::{GlobalList, GlobalListContents};
use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_callback::WlCallback;
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_output::WlOutput;
use wayland_client::protocol::wl_pointer::WlPointer;
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::protocol::wl_shm::WlShm;
use wayland_client::protocol::wl_shm_pool::WlShmPool;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::protocol::*;
use wayland_client::{globals::registry_queue_init, Connection, EventQueue};
use wayland_client::{Dispatch, Proxy, QueueHandle};
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1;
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1::WpFractionalScaleV1;
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::ZwlrLayerShellV1;
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1;
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::ZwlrLayerSurfaceV1;
use xime_ui::{
    grid_panel_height, list_panel_height, menu_panel_height, CandidateItem, IcedSurface, PanelGrid,
    PanelList, PanelPage, PanelTheme, PANEL_MIN_WIDTH,
};

use crate::scale::{integer_buffer_scale, scaled_dimension, ScaleContext, SurfaceScale};
use crate::{KeyEvent, PointerEvent};

pub mod __interfaces {
    use wayland_client::protocol::__interfaces::*;
    wayland_scanner::generate_interfaces!("protocols/input-method-unstable-v2.xml");
}

use self::__interfaces::*;

wayland_scanner::generate_client_code!("protocols/input-method-unstable-v2.xml");

pub mod zwp_text_input_v3 {
    pub use wayland_protocols::wp::text_input::zv3::client::zwp_text_input_v3::*;
    pub mod __interfaces {
        pub use wayland_protocols::wp::text_input::zv3::client::__interfaces::*;
    }
}

pub mod virtual_keyboard {
    use wayland_client;
    use wayland_client::protocol::wl_seat;

    pub mod __interfaces {
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocols/virtual-keyboard-unstable-v1.xml");
    }

    use self::__interfaces::*;

    wayland_scanner::generate_client_code!("protocols/virtual-keyboard-unstable-v1.xml");

    pub use zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1;
    pub use zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1;
}

pub use virtual_keyboard::{ZwpVirtualKeyboardManagerV1, ZwpVirtualKeyboardV1};
pub use zwp_input_method_keyboard_grab_v2::ZwpInputMethodKeyboardGrabV2;
pub use zwp_input_method_manager_v2::ZwpInputMethodManagerV2;
pub use zwp_input_method_v2::Event as ImEvent;
pub use zwp_input_method_v2::ZwpInputMethodV2;
pub use zwp_input_popup_surface_v2::ZwpInputPopupSurfaceV2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InputMethodState {
    #[default]
    Inactive,
    Active,
}

#[derive(Debug, Clone, Default)]
pub struct InputMethodData {
    pub serial: u32,
    pub state: InputMethodState,
    pub surrounding_text: Option<String>,
    pub surrounding_cursor: u32,
    pub surrounding_anchor: u32,
    pub content_hint: u32,
    pub content_purpose: u32,
    pub unavailable: bool,
    pub keyboard: Arc<Mutex<Option<ZwpInputMethodKeyboardGrabV2>>>,
    pub virtual_keyboard: Arc<Mutex<Option<ZwpVirtualKeyboardV1>>>,
    pub key_events: Arc<Mutex<Vec<KeyEvent>>>,
    pub pointer_events: Arc<Mutex<Vec<PointerEvent>>>,
    pub pointer_pos: Arc<Mutex<(f64, f64)>>,
    /// 指针当前是否停在语音面板上（Enter/Leave 维护，Button 时写进事件）。
    pub pointer_on_voice: Arc<Mutex<bool>>,
    /// 面板展开视图（菜单网格/内容网格），影响候选栏增高与渲染。
    /// 当前面板页面（None = 收起）；数据（列表/网格）由 daemon 注入。
    pub panel_page: Option<PanelPage>,
    pub panel_list: PanelList,
    pub panel_grid: PanelGrid,
    pub modifiers: Arc<Mutex<(u32, u32, u32, u32)>>,
    pub keymap_pending: Arc<Mutex<Option<(OwnedFd, usize)>>>,
    /// 合成器通告的按键重复参数 `(rate, delay_ms)`（同 v1：grab 期间由 IM 代劳）。
    pub repeat_info: Arc<Mutex<Option<(i32, i32)>>>,
    /// 楔死探测：已发出未 ack 的 wl_display.sync 时刻（wl_callback Done 时
    /// 清空）。超时未 ack = 合成器侧连接楔死，dispatch 返回 Err 交给自愈。
    pub sync_outstanding: Arc<Mutex<Option<Instant>>>,
    /// 语音悬浮面板的 wl_surface（layer shell）。
    ///
    /// 指针 `Enter` 拿到的 surface 与它相同 ⇒ 点击落在语音面板上（daemon
    /// 据此停止听写，不进候选栏命中几何）。与 v1 的 `voice_surface` 同义。
    pub voice_surface: Arc<Mutex<Option<WlSurface>>>,
    /// 语音面板已收到 `configure`，可以 attach buffer 了。
    ///
    /// layer shell 规定 configure 之前 attach 无效，而 daemon 是 ~30fps
    /// 节拍重绘，所以这里只记标志，下一帧自然接上。
    pub voice_configured: Arc<Mutex<bool>>,
    /// 已绑定 wl_output 报告的整数缩放（无分数协议时的回退）。
    pub output_scale: Arc<Mutex<i32>>,
    /// 任一 surface 的缩放值变化（daemon 据此重绘已显示窗口）。
    pub scale_dirty: Arc<AtomicBool>,
}

impl InputMethodData {
    /// 合成器通告的按键重复参数；还没收到时用 Wayland 常见默认 25 次/秒、600ms。
    pub fn repeat_info(&self) -> (i32, i32) {
        self.repeat_info
            .lock()
            .ok()
            .and_then(|info| *info)
            .unwrap_or((25, 600))
    }
}

/// sync 探针发送间隔（每秒一次，代价可忽略）。
const SYNC_PROBE_INTERVAL: Duration = Duration::from_secs(1);
/// sync 超时判定：合成器正常应答是毫秒级，2 秒无 ack 视为连接楔死。
const SYNC_ACK_TIMEOUT: Duration = Duration::from_secs(2);

impl Dispatch<WlCallback, InputMethodData> for InputMethodData {
    fn event(
        state: &mut InputMethodData,
        _proxy: &WlCallback,
        event: <WlCallback as Proxy>::Event,
        _data: &InputMethodData,
        _conn: &wayland_client::Connection,
        _qhandle: &QueueHandle<InputMethodData>,
    ) {
        if matches!(event, wl_callback::Event::Done { .. }) {
            if let Ok(mut pending) = state.sync_outstanding.lock() {
                *pending = None;
            }
            // done 事件本身是析构（wayland.xml：type="destructor"），无需发送 destroy
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for InputMethodData {
    fn event(
        _state: &mut InputMethodData,
        _proxy: &WlRegistry,
        _event: <WlRegistry as Proxy>::Event,
        _data: &GlobalListContents,
        _conn: &wayland_client::Connection,
        _qhandle: &QueueHandle<InputMethodData>,
    ) {
    }
}

impl Dispatch<WlSeat, InputMethodData> for InputMethodData {
    fn event(
        _state: &mut InputMethodData,
        _proxy: &WlSeat,
        _event: <WlSeat as Proxy>::Event,
        _data: &InputMethodData,
        _conn: &wayland_client::Connection,
        _qhandle: &QueueHandle<InputMethodData>,
    ) {
    }
}

impl Dispatch<ZwpInputMethodManagerV2, InputMethodData> for InputMethodData {
    fn event(
        _state: &mut InputMethodData,
        _proxy: &ZwpInputMethodManagerV2,
        _event: <ZwpInputMethodManagerV2 as Proxy>::Event,
        _data: &InputMethodData,
        _conn: &wayland_client::Connection,
        _qhandle: &QueueHandle<InputMethodData>,
    ) {
    }
}

impl Dispatch<WlOutput, InputMethodData> for InputMethodData {
    fn event(
        state: &mut InputMethodData,
        _proxy: &WlOutput,
        event: <WlOutput as Proxy>::Event,
        _data: &InputMethodData,
        _conn: &wayland_client::Connection,
        _qhandle: &QueueHandle<InputMethodData>,
    ) {
        if let wl_output::Event::Scale { factor } = event {
            if factor > 0 {
                if let Ok(mut scale) = state.output_scale.lock() {
                    *scale = factor;
                }
            }
        }
    }
}

impl Dispatch<ZwpVirtualKeyboardManagerV1, InputMethodData> for InputMethodData {
    fn event(
        _state: &mut InputMethodData,
        _proxy: &ZwpVirtualKeyboardManagerV1,
        _event: <ZwpVirtualKeyboardManagerV1 as Proxy>::Event,
        _data: &InputMethodData,
        _conn: &wayland_client::Connection,
        _qhandle: &QueueHandle<InputMethodData>,
    ) {
    }
}

impl Dispatch<ZwpVirtualKeyboardV1, InputMethodData> for InputMethodData {
    fn event(
        _state: &mut InputMethodData,
        _proxy: &ZwpVirtualKeyboardV1,
        _event: <ZwpVirtualKeyboardV1 as Proxy>::Event,
        _data: &InputMethodData,
        _conn: &wayland_client::Connection,
        _qhandle: &QueueHandle<InputMethodData>,
    ) {
    }
}

impl Dispatch<WlPointer, InputMethodData> for InputMethodData {
    fn event(
        state: &mut InputMethodData,
        _proxy: &WlPointer,
        event: <WlPointer as Proxy>::Event,
        _data: &InputMethodData,
        _conn: &wayland_client::Connection,
        _qhandle: &QueueHandle<InputMethodData>,
    ) {
        match event {
            wl_pointer::Event::Enter {
                serial: _,
                surface,
                surface_x,
                surface_y,
            } => {
                if let Ok(mut pos) = state.pointer_pos.lock() {
                    *pos = (surface_x, surface_y);
                }
                // 落在语音面板上 = on_voice（daemon 据此点一下就停听写）。
                let on_voice = state
                    .voice_surface
                    .lock()
                    .ok()
                    .and_then(|s| s.as_ref().map(|v| *v == surface))
                    .unwrap_or(false);
                if let Ok(mut flag) = state.pointer_on_voice.lock() {
                    *flag = on_voice;
                }
            }
            wl_pointer::Event::Leave { serial: _, surface } => {
                let left_voice = state
                    .voice_surface
                    .lock()
                    .ok()
                    .and_then(|s| s.as_ref().map(|v| *v == surface))
                    .unwrap_or(false);
                if left_voice {
                    if let Ok(mut flag) = state.pointer_on_voice.lock() {
                        *flag = false;
                    }
                }
            }
            wl_pointer::Event::Motion {
                time: _,
                surface_x,
                surface_y,
            } => {
                if let Ok(mut pos) = state.pointer_pos.lock() {
                    *pos = (surface_x, surface_y);
                }
            }
            wl_pointer::Event::Button {
                serial,
                time,
                button,
                state: button_state,
            } => {
                let pressed = matches!(
                    button_state,
                    wayland_client::WEnum::Value(wl_pointer::ButtonState::Pressed)
                );
                let pos = state.pointer_pos.lock().map(|p| *p).unwrap_or((0.0, 0.0));
                let on_voice = state.pointer_on_voice.lock().map(|f| *f).unwrap_or(false);
                debug!(
                    "Pointer button: serial={}, button={}, pressed={}, pos=({:.0},{:.0})",
                    serial, button, pressed, pos.0, pos.1
                );
                if let Ok(mut events) = state.pointer_events.lock() {
                    events.push(PointerEvent {
                        serial,
                        time,
                        x: pos.0 as i32,
                        y: pos.1 as i32,
                        pressed,
                        button,
                        on_menu: false,
                        on_voice,
                    });
                }
            }
            _ => {
                debug!("Pointer event: {:?}", event);
            }
        }
    }
}

impl Dispatch<ZwpInputMethodV2, InputMethodData> for InputMethodData {
    fn event(
        state: &mut InputMethodData,
        proxy: &ZwpInputMethodV2,
        event: <ZwpInputMethodV2 as Proxy>::Event,
        _data: &InputMethodData,
        _conn: &wayland_client::Connection,
        qhandle: &QueueHandle<InputMethodData>,
    ) {
        match event {
            ImEvent::Activate => {
                debug!("zwp_input_method_v2 ACTIVATE event received");
                state.state = InputMethodState::Active;
                let grab = proxy.grab_keyboard(qhandle, state.clone());
                if let Ok(mut kb) = state.keyboard.lock() {
                    *kb = Some(grab);
                    debug!("Grabbed keyboard (v2) successfully");
                }
            }
            ImEvent::Deactivate => {
                debug!("zwp_input_method_v2 DEACTIVATE event received");
                state.state = InputMethodState::Inactive;
                if let Ok(mut kb) = state.keyboard.lock() {
                    if let Some(grab) = kb.take() {
                        grab.release();
                    }
                }
            }
            ImEvent::SurroundingText {
                text,
                cursor,
                anchor,
            } => {
                debug!(
                    "Input method SURROUNDING_TEXT: cursor={}, anchor={}, len={}",
                    cursor,
                    anchor,
                    text.len()
                );
                state.surrounding_text = Some(text);
                state.surrounding_cursor = cursor;
                state.surrounding_anchor = anchor;
            }
            ImEvent::TextChangeCause { cause } => {
                debug!("Input method TEXT_CHANGE_CAUSE: {:?}", cause);
            }
            ImEvent::ContentType { hint, purpose } => {
                let hint: u32 = hint.into();
                let purpose: u32 = purpose.into();
                debug!(
                    "Input method CONTENT_TYPE: hint={}, purpose={}",
                    hint, purpose
                );
                state.content_hint = hint;
                state.content_purpose = purpose;
            }
            ImEvent::Done => {
                // v2 `done` carries no serial; the commit serial must equal
                // the number of done events already received (fcitx5 does
                // the same with a counter).
                state.serial += 1;
                debug!("Input method DONE: serial={}", state.serial);
            }
            ImEvent::Unavailable => {
                debug!("Input method UNAVAILABLE (e.g. lock screen)");
                state.unavailable = true;
                state.state = InputMethodState::Inactive;
                if let Ok(mut kb) = state.keyboard.lock() {
                    *kb = None;
                }
            }
        }
    }
}

/// `Pressed` / `Repeated` 都按按下处理（同 v1；KWin 实测会发 Repeated）。
fn key_state_is_pressed(
    state: &wayland_client::WEnum<wayland_client::protocol::wl_keyboard::KeyState>,
) -> bool {
    use wayland_client::protocol::wl_keyboard::KeyState;
    matches!(
        state,
        wayland_client::WEnum::Value(KeyState::Pressed)
            | wayland_client::WEnum::Value(KeyState::Repeated)
    )
}

impl Dispatch<ZwpInputMethodKeyboardGrabV2, InputMethodData> for InputMethodData {
    fn event(
        state: &mut InputMethodData,
        _proxy: &ZwpInputMethodKeyboardGrabV2,
        event: <ZwpInputMethodKeyboardGrabV2 as Proxy>::Event,
        _data: &InputMethodData,
        _conn: &wayland_client::Connection,
        _qhandle: &QueueHandle<InputMethodData>,
    ) {
        match event {
            zwp_input_method_keyboard_grab_v2::Event::Keymap { format, fd, size } => {
                debug!(
                    "Grab KEYMAP event received, format={:?}, size={}",
                    format, size
                );
                if let Ok(vk_guard) = state.virtual_keyboard.lock() {
                    if let Some(vk) = vk_guard.as_ref() {
                        if let Ok(clone) = fd.try_clone() {
                            let format: u32 = format.into();
                            vk.keymap(format, clone.as_fd(), size);
                        }
                    }
                }
                if let Ok(mut keymap) = state.keymap_pending.lock() {
                    *keymap = Some((fd, size as usize));
                }
            }
            zwp_input_method_keyboard_grab_v2::Event::Key {
                serial,
                time,
                key,
                state: key_state,
            } => {
                let pressed = key_state_is_pressed(&key_state);
                debug!(
                    "Grab KEY event: serial={}, key={}, pressed={}",
                    serial, key, pressed
                );
                let repeated = matches!(
                    key_state,
                    wayland_client::WEnum::Value(
                        wayland_client::protocol::wl_keyboard::KeyState::Repeated
                    )
                );
                if let Ok(mut events) = state.key_events.lock() {
                    events.push(KeyEvent {
                        serial,
                        time,
                        key,
                        pressed,
                        repeated,
                    });
                }
            }
            zwp_input_method_keyboard_grab_v2::Event::Modifiers {
                serial: _,
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
            } => {
                debug!(
                    "Grab MODIFIERS: depressed={}, latched={}, locked={}, group={}",
                    mods_depressed, mods_latched, mods_locked, group
                );
                if let Ok(mut mods) = state.modifiers.lock() {
                    *mods = (mods_depressed, mods_latched, mods_locked, group);
                }
            }
            zwp_input_method_keyboard_grab_v2::Event::RepeatInfo { rate, delay } => {
                debug!("Grab REPEAT_INFO: rate={}, delay={}", rate, delay);
                if let Ok(mut info) = state.repeat_info.lock() {
                    *info = Some((rate, delay));
                }
            }
        }
    }
}

impl Dispatch<ZwlrLayerShellV1, InputMethodData> for InputMethodData {
    fn event(
        _state: &mut InputMethodData,
        _proxy: &ZwlrLayerShellV1,
        _event: <ZwlrLayerShellV1 as Proxy>::Event,
        _data: &InputMethodData,
        _conn: &wayland_client::Connection,
        _qhandle: &QueueHandle<InputMethodData>,
    ) {
        // layer_shell 全局本身没有事件。
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, InputMethodData> for InputMethodData {
    fn event(
        state: &mut InputMethodData,
        proxy: &ZwlrLayerSurfaceV1,
        event: <ZwlrLayerSurfaceV1 as Proxy>::Event,
        _data: &InputMethodData,
        _conn: &wayland_client::Connection,
        _qhandle: &QueueHandle<InputMethodData>,
    ) {
        match event {
            zwlr_layer_surface_v1::Event::Configure {
                serial,
                width,
                height: _,
            } => {
                proxy.ack_configure(serial);
                // 两侧锚定时宽度由左右 margin 决定：按 configure 给的可用
                // 宽度把面板居中（KWin 不会替我们居中未锚定的水平轴）。
                // `width` 已是 u32；0 表示合成器没给可用宽度（不该发生），
                // 此时不动 margin，避免 configure 打转。
                if width > 0 {
                    let side = (width.saturating_sub(xime_ui::voice::VOICE_WIDTH) / 2) as i32;
                    proxy.set_margin(0, side, xime_ui::voice::VOICE_MARGIN_BOTTOM, side);
                    proxy.set_size(0, xime_ui::voice::VOICE_HEIGHT);
                }
                if let Ok(mut configured) = state.voice_configured.lock() {
                    *configured = true;
                }
            }
            zwlr_layer_surface_v1::Event::Closed => {
                // 合成器不要这个 surface 了（output 销毁 / 被要求移除）。
                // 下一帧重建：show_voice_overlay 看到 configured=false 会重来。
                if let Ok(mut configured) = state.voice_configured.lock() {
                    *configured = false;
                }
                if let Ok(mut surface) = state.voice_surface.lock() {
                    *surface = None;
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwpInputPopupSurfaceV2, InputMethodData> for InputMethodData {
    fn event(
        _state: &mut InputMethodData,
        _proxy: &ZwpInputPopupSurfaceV2,
        event: <ZwpInputPopupSurfaceV2 as Proxy>::Event,
        _data: &InputMethodData,
        _conn: &wayland_client::Connection,
        _qhandle: &QueueHandle<InputMethodData>,
    ) {
        match event {
            zwp_input_popup_surface_v2::Event::TextInputRectangle {
                x,
                y,
                width,
                height,
            } => {
                debug!(
                    "Popup surface text input rectangle: x={}, y={}, w={}, h={}",
                    x, y, width, height
                );
            }
        }
    }
}

impl Dispatch<WlCompositor, InputMethodData> for InputMethodData {
    fn event(
        _state: &mut InputMethodData,
        _proxy: &WlCompositor,
        _event: <WlCompositor as Proxy>::Event,
        _data: &InputMethodData,
        _conn: &wayland_client::Connection,
        _qhandle: &QueueHandle<InputMethodData>,
    ) {
    }
}

impl Dispatch<WlShm, InputMethodData> for InputMethodData {
    fn event(
        _state: &mut InputMethodData,
        _proxy: &WlShm,
        _event: <WlShm as Proxy>::Event,
        _data: &InputMethodData,
        _conn: &wayland_client::Connection,
        _qhandle: &QueueHandle<InputMethodData>,
    ) {
    }
}

impl Dispatch<WlBuffer, InputMethodData> for InputMethodData {
    fn event(
        _state: &mut InputMethodData,
        _proxy: &WlBuffer,
        _event: <WlBuffer as Proxy>::Event,
        _data: &InputMethodData,
        _conn: &wayland_client::Connection,
        _qhandle: &QueueHandle<InputMethodData>,
    ) {
    }
}

impl Dispatch<WlShmPool, InputMethodData> for InputMethodData {
    fn event(
        _state: &mut InputMethodData,
        _proxy: &WlShmPool,
        _event: <WlShmPool as Proxy>::Event,
        _data: &InputMethodData,
        _conn: &wayland_client::Connection,
        _qhandle: &QueueHandle<InputMethodData>,
    ) {
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Failed to connect to Wayland display: {0}")]
    ConnectFailed(String),

    #[error("Failed to get global: {0}")]
    GlobalNotFound(String),

    #[error("Failed to bind interface: {0}")]
    BindFailed(String),

    #[error("No input method manager available")]
    NoInputMethodManager,

    #[error("No virtual keyboard manager available")]
    NoVirtualKeyboardManager,

    #[error("No input method available")]
    NoInputMethod,

    #[error("No compositor available")]
    NoCompositor,

    #[error("No SHM available")]
    NoShm,

    #[error("No seat available")]
    NoSeat,

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

pub struct WaylandConnectionV2 {
    connection: Connection,
    event_queue: EventQueue<InputMethodData>,
    state: InputMethodData,
    seat: Option<WlSeat>,
    // 保持 proxy 存活以接收指针事件；事件经 state.pointer_events 收集。
    #[allow(dead_code)]
    pointer: Option<WlPointer>,
    input_method_manager: Option<ZwpInputMethodManagerV2>,
    virtual_keyboard_manager: Option<ZwpVirtualKeyboardManagerV1>,
    input_method: Option<ZwpInputMethodV2>,
    input_popup_surface: Option<ZwpInputPopupSurfaceV2>,
    compositor: Option<WlCompositor>,
    shm: Option<WlShm>,
    #[allow(dead_code)]
    output: Option<WlOutput>,
    candidate_surface: Option<WlSurface>,
    candidate_scale: Option<SurfaceScale>,
    candidate_viewport: Option<WpViewport>,
    #[allow(dead_code)]
    candidate_fractional: Option<WpFractionalScaleV1>,
    scale_ctx: ScaleContext,
    current_buffer: Option<WlBuffer>,
    current_pool: Option<WlShmPool>,
    renderer: Option<IcedSurface>,
    /// 语音悬浮面板（layer-shell overlay，屏幕底部居中）。
    ///
    /// v2 协议只给了 `zwp_input_popup_surface_v2`（位置由合成器按光标定），
    /// 做不出商业输入法那种底部居中的听写面板，所以另开一条 layer-shell
    /// surface，与 IM 对象互不依赖（见 [`crate::voice_layer`]）。
    voice: crate::voice_layer::VoicePanel,
    /// 上次 sync 探针发送时刻（楔死探测节流）。
    last_sync_probe: Instant,
    /// `unavailable` 之后重建 IM 对象的节流（见 [`SlotConflictGuard`]）。
    slot_guard: SlotConflictGuard,
}

/// `unavailable` 之后重建 IM 对象的退避门控。
///
/// 协议规定一个 seat 只能挂一个 `zwp_input_method_v2`，后到者的
/// `get_input_method` 会立刻收到 `unavailable`。COSMIC 1.9+ 上抢槽的是
/// `cosmic-osk`（屏幕键盘），它比任何第三方输入法都先启动。
///
/// 原来「收到 unavailable 就重建」的写法在槽位长期被占时，会让主循环每轮
/// 都 destroy + create + 一次阻塞 roundtrip：CPU 空转、日志刷屏，按键处理
/// 还被挤到这些往返之后。这里改成指数退避，1s → 2s → 5s → 10s 封顶。
#[derive(Debug, Default)]
struct SlotConflictGuard {
    /// 连续失败次数（重建过几次仍然 unavailable）。
    attempts: u32,
    /// 下次允许重建的时刻；`None` = 没有待重试的冲突。
    retry_at: Option<Instant>,
}

impl SlotConflictGuard {
    /// 重建之间的退避时长。
    fn backoff(attempts: u32) -> Duration {
        match attempts {
            0 => Duration::from_secs(1),
            1 => Duration::from_secs(2),
            2 => Duration::from_secs(5),
            _ => Duration::from_secs(10),
        }
    }

    /// 现在是否该重建。
    ///
    /// `unavailable == false` 时顺带清零：说明上一次重建之后已经稳过一个退避
    /// 窗口，槽位确实拿到了，下次冲突（例如锁屏回来）重新从 1s 开始算。
    fn due(&mut self, unavailable: bool, now: Instant) -> bool {
        if !unavailable {
            if self.attempts > 0 && self.retry_at.is_some_and(|at| now >= at) {
                self.attempts = 0;
                self.retry_at = None;
            }
            return false;
        }
        self.retry_at.is_none_or(|at| now >= at)
    }

    /// 记录一次重建尝试。
    fn on_attempt(&mut self, now: Instant) {
        self.attempts = self.attempts.saturating_add(1);
        self.retry_at = Some(now + Self::backoff(self.attempts));
    }

    /// 是否处于「抢槽失败」状态（用于日志与排障）。
    fn conflicted(&self) -> bool {
        self.attempts > 0
    }
}

impl WaylandConnectionV2 {
    pub fn connect() -> Result<Self> {
        let connection =
            Connection::connect_to_env().map_err(|e| Error::ConnectFailed(e.to_string()))?;

        Self::init_with_connection(connection)
    }

    pub fn connect_from_fd(fd: OwnedFd) -> Result<Self> {
        let stream = UnixStream::from(fd);
        let backend = Backend::connect(stream).map_err(|e| Error::ConnectFailed(e.to_string()))?;
        let connection = Connection::from_backend(backend);

        Self::init_with_connection(connection)
    }

    pub fn init_with_connection(connection: Connection) -> Result<Self> {
        let (globals, event_queue) =
            registry_queue_init(&connection).map_err(|e| Error::ConnectFailed(e.to_string()))?;

        let qh = event_queue.handle();
        Self::init_from_registry(connection, globals, event_queue, &qh)
    }

    pub fn init_from_registry(
        connection: Connection,
        globals: GlobalList,
        event_queue: EventQueue<InputMethodData>,
        qh: &QueueHandle<InputMethodData>,
    ) -> Result<Self> {
        let state = InputMethodData::default();

        let seat: Option<WlSeat> = globals.bind(qh, 1..=8, state.clone()).ok();

        let pointer: Option<WlPointer> = seat.as_ref().map(|s| s.get_pointer(qh, state.clone()));

        let compositor: Option<WlCompositor> = globals.bind(qh, 1..=6, state.clone()).ok();

        let shm: Option<WlShm> = globals.bind(qh, 1..=1, state.clone()).ok();

        let output: Option<WlOutput> = globals.bind(qh, 1..=4, state.clone()).ok();
        let viewporter: Option<
            wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter,
        > = globals.bind(qh, 1..=1, state.clone()).ok();
        let fractional_manager: Option<WpFractionalScaleManagerV1> =
            globals.bind(qh, 1..=1, state.clone()).ok();
        let scale_ctx = ScaleContext::new(
            fractional_manager,
            viewporter,
            state.output_scale.clone(),
            state.scale_dirty.clone(),
        );

        let input_method_manager: Option<ZwpInputMethodManagerV2> =
            globals.bind(qh, 1..=1, state.clone()).ok();

        let virtual_keyboard_manager: Option<ZwpVirtualKeyboardManagerV1> =
            globals.bind(qh, 1..=1, state.clone()).ok();

        // layer shell：KWin 6 给 v5、cosmic-comp 给 v4，功能我们只用 v1 子集
        // （overlay 层 + bottom anchor + 固定尺寸）。
        let layer_shell: Option<ZwlrLayerShellV1> = globals.bind(qh, 1..=5, state.clone()).ok();

        Ok(Self {
            connection,
            event_queue,
            state,
            seat,
            pointer,
            input_method_manager,
            virtual_keyboard_manager,
            input_method: None,
            input_popup_surface: None,
            compositor,
            shm,
            output,
            candidate_surface: None,
            candidate_scale: None,
            candidate_viewport: None,
            candidate_fractional: None,
            scale_ctx: scale_ctx.clone(),
            current_buffer: None,
            current_pool: None,
            renderer: None,
            voice: crate::voice_layer::VoicePanel::new(layer_shell, scale_ctx.clone()),
            last_sync_probe: Instant::now(),
            slot_guard: SlotConflictGuard::default(),
        })
    }

    pub fn has_zwp_input_method_manager_v2_global(&self) -> bool {
        self.input_method_manager.is_some()
    }

    pub fn get_seat(&self) -> Result<&WlSeat> {
        self.seat.as_ref().ok_or(Error::NoSeat)
    }

    pub fn get_input_method_manager(&self) -> Result<&ZwpInputMethodManagerV2> {
        self.input_method_manager
            .as_ref()
            .ok_or(Error::NoInputMethodManager)
    }

    pub fn get_input_method(&self) -> Result<&ZwpInputMethodV2> {
        self.input_method.as_ref().ok_or(Error::NoInputMethod)
    }

    /// 向合成器请求本客户端的 `zwp_input_method_v2` 对象。
    ///
    /// v1 的 `zwp_input_method_v1` 本身就是 global，bind 即得；v2 的
    /// global 只是 manager，必须再 `get_input_method(seat)` 才存在 IM
    /// 对象（labwc 实测：不调用时连接照样"成功"，但 capabilities/
    /// activate 永远不来，按键直通应用）。虚拟键盘协议（`zwp_virtual_
    /// keyboard_manager_v1`）是 wlroots 扩展，GNOME 等合成器不挂这个
    /// global——缺它只是 [`WaylandConnectionV2::forward_key`] 与 grab
    /// Keymap 转发成 no-op，不能让整条连接失败，所以按 Option 处理。
    pub fn create_input_method(&mut self) -> Result<()> {
        let seat = self.get_seat()?.clone();
        let manager = self.get_input_method_manager()?.clone();

        let qh = self.event_queue.handle();

        let input_method = manager.get_input_method(&seat, &qh, self.state.clone());
        self.input_method = Some(input_method);

        match self.virtual_keyboard_manager.as_ref() {
            Some(vk_manager) => {
                let virtual_keyboard =
                    vk_manager.create_virtual_keyboard(&seat, &qh, self.state.clone());
                if let Ok(mut vk) = self.state.virtual_keyboard.lock() {
                    *vk = Some(virtual_keyboard);
                }
            }
            None => {
                debug!(
                    "No zwp_virtual_keyboard_manager_v1 global; \
                     key forwarding disabled (IM still works)"
                );
            }
        }

        self.sync_roundtrip()?;

        debug!("Created input method v2 (+ virtual keyboard if available)");
        Ok(())
    }

    /// 主动拆除 IM 对象并同步到合成器，让合成器立刻注销本客户端。
    ///
    /// 与 `handle_unavailable` 的区别：那个是"销毁后重建"，这个是"销毁即
    /// 收摊"。daemon 在 launcher 接管连接前调用，避免旧 IM 对象残留在
    /// 合成器侧与新连接并存（两个客户端抢 keyboard grab → 激活抖动）。
    pub fn teardown_im_objects(&mut self) -> Result<()> {
        // 先撤掉依附于 IM 的 popup 与候选 surface。
        if let Some(popup) = self.input_popup_surface.take() {
            popup.destroy();
        }
        self.candidate_surface = None;
        self.candidate_scale = None;
        self.candidate_viewport = None;
        self.candidate_fractional = None;
        self.current_buffer = None;
        self.current_pool = None;

        if let Some(im) = self.input_method.take() {
            im.destroy();
        }
        self.state.state = InputMethodState::Inactive;

        // 销毁请求必须 roundtrip 一次才算送达——drop 只关本地 socket，
        // 合成器侧的 IM 对象会残留。
        self.sync_roundtrip()?;
        Ok(())
    }

    /// Recreate the input method object after an `unavailable` event (e.g.
    /// GNOME lock screen, or another input method holding the seat).
    ///
    /// 重建按 [`SlotConflictGuard`] 退避：槽位被别的输入法占着时，每次重建
    /// 都会再收到 `unavailable`，立即重试只会把主循环拖进「每轮一次阻塞
    /// 往返」的空转。
    pub fn handle_unavailable(&mut self) -> Result<()> {
        let now = Instant::now();
        if !self.slot_guard.due(self.state.unavailable, now) {
            return Ok(());
        }

        if self.slot_guard.conflicted() {
            debug!(
                "Input method slot still unavailable (attempt {}), retrying in {:?}",
                self.slot_guard.attempts,
                SlotConflictGuard::backoff(self.slot_guard.attempts)
            );
        } else {
            // 只在第一次冲突时 warn：这条日志是用户报障时唯一能指向真因的
            // 线索——没有它，现象只是「托盘有图标、打字毫无反应」。
            warn!(
                "Input method slot unavailable: another input method already holds \
                 zwp_input_method_v2 on this seat. On COSMIC this is usually cosmic-osk \
                 (disable the on-screen keyboard, or stop cosmic-osk, to release it). \
                 Retrying with backoff."
            );
        }

        self.state.unavailable = false;
        self.state.state = InputMethodState::Inactive;

        if let Some(im) = self.input_method.take() {
            im.destroy();
        }
        // 候选窗 popup 挂在旧 input_method 上，IM 对象销毁后它随之失效；
        // 不清掉的话 show_candidate_window 因 candidate_surface.is_some()
        // 而跳过重建，解锁/重建后候选窗永远不再出现。
        self.candidate_surface = None;
        self.candidate_scale = None;
        self.candidate_viewport = None;
        self.candidate_fractional = None;
        self.input_popup_surface = None;

        let seat = self.get_seat()?.clone();
        let manager = self.get_input_method_manager()?.clone();
        let qh = self.event_queue.handle();
        let input_method = manager.get_input_method(&seat, &qh, self.state.clone());
        self.input_method = Some(input_method);

        self.slot_guard.on_attempt(now);

        self.sync_roundtrip()?;
        Ok(())
    }

    /// 是否因槽位被别的输入法占用而抢不到 `zwp_input_method_v2`。
    ///
    /// 只用于上报，不影响重试：真正的重试节流在 [`SlotConflictGuard`] 里。
    pub fn slot_unavailable(&self) -> bool {
        self.slot_guard.conflicted()
    }

    pub fn dispatch_events(&mut self) -> Result<()> {
        // 非阻塞事件泵 + 合成器健康探测（与 im_v1 同款）：阻塞 roundtrip 在
        // 合成器停止应答时会永久挂起主循环，楔死探测超时返回 Err 交给
        // daemon 的 HealScheduler 走既有恢复链。
        self.flush()?;

        self.event_queue
            .dispatch_pending(&mut self.state)
            .map_err(|e| Error::Io(std::io::Error::other(e)))?;

        // 非阻塞读：socket 可读才 read_events（0 超时 = 纯探测）。
        if let Some(guard) = self.event_queue.prepare_read() {
            let backend = self.connection.backend();
            let fd = backend.poll_fd();
            let mut fds = [nix::poll::PollFd::new(fd, nix::poll::PollFlags::POLLIN)];
            match nix::poll::poll(&mut fds, nix::poll::PollTimeout::ZERO) {
                Ok(n)
                    if n > 0
                        && fds[0]
                            .revents()
                            .is_some_and(|f| f.contains(nix::poll::PollFlags::POLLIN)) =>
                {
                    guard
                        .read()
                        .map_err(|e| Error::Io(std::io::Error::other(e)))?;
                    self.event_queue
                        .dispatch_pending(&mut self.state)
                        .map_err(|e| Error::Io(std::io::Error::other(e)))?;
                }
                Ok(_) => {}
                Err(e) => return Err(Error::Io(std::io::Error::from(e))),
            }
        }

        // 楔死探测：有未 ack 的 sync 且超时 → 连接已死；到期则补发探针。
        let outstanding = self.state.sync_outstanding.lock().ok().and_then(|p| *p);
        match outstanding {
            Some(sent_at) => {
                if sent_at.elapsed() > SYNC_ACK_TIMEOUT {
                    error!("Compositor sync not acked in {SYNC_ACK_TIMEOUT:?}, connection wedged");
                    return Err(Error::Io(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "wayland sync probe not acked (compositor wedged)",
                    )));
                }
            }
            None => {
                let now = Instant::now();
                if now.duration_since(self.last_sync_probe) >= SYNC_PROBE_INTERVAL {
                    self.connection
                        .display()
                        .sync(&self.event_queue.handle(), self.state.clone());
                    if let Ok(mut pending) = self.state.sync_outstanding.lock() {
                        *pending = Some(now);
                    }
                    self.last_sync_probe = now;
                }
            }
        }

        Ok(())
    }

    pub fn dispatch_pending(&mut self) -> Result<()> {
        self.event_queue
            .dispatch_pending(&mut self.state)
            .map_err(|e| Error::Io(std::io::Error::other(e)))?;
        Ok(())
    }

    pub fn sync_roundtrip(&mut self) -> Result<()> {
        self.event_queue
            .roundtrip(&mut self.state)
            .map_err(|e| Error::Io(std::io::Error::other(e)))?;
        Ok(())
    }

    pub fn get_state(&self) -> &InputMethodData {
        &self.state
    }

    pub fn pop_key_events(&self) -> Vec<KeyEvent> {
        if let Ok(mut events) = self.state.key_events.lock() {
            let result = events.clone();
            events.clear();
            result
        } else {
            Vec::new()
        }
    }

    pub fn pop_pointer_events(&self) -> Vec<PointerEvent> {
        if let Ok(mut events) = self.state.pointer_events.lock() {
            let result = events.clone();
            events.clear();
            result
        } else {
            Vec::new()
        }
    }

    pub fn get_modifiers(&self) -> (u32, u32, u32, u32) {
        if let Ok(mods) = self.state.modifiers.lock() {
            *mods
        } else {
            (0, 0, 0, 0)
        }
    }

    pub fn get_keymap_pending(&self) -> Option<(OwnedFd, usize)> {
        if let Ok(mut keymap) = self.state.keymap_pending.lock() {
            keymap.take()
        } else {
            None
        }
    }

    /// 取走「缩放值变化」标志（daemon 用于重绘当前可见窗口）。
    pub fn take_scale_changed(&self) -> bool {
        self.state
            .scale_dirty
            .swap(false, std::sync::atomic::Ordering::AcqRel)
    }

    /// 合成器通告的按键重复参数（见 [`{name}::repeat_info`]）。
    pub fn repeat_info(&self) -> (i32, i32) {
        self.state.repeat_info()
    }

    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    pub fn event_queue(&mut self) -> &mut EventQueue<InputMethodData> {
        &mut self.event_queue
    }

    /// Forward an unhandled key to the focused client via the virtual keyboard
    /// protocol. v2 has no `forward_key` request on the grab, this is how
    /// fcitx5 does it on GNOME and wlroots compositors.
    pub fn forward_key(&self, _serial: u32, time: u32, key: u32, state: u32) {
        // 虚拟键盘协议只定义 0/1；Repeated(2) 在 v2 路径压成按下。
        let key_state = u32::from(state != 0);
        debug!("Forward key: key={key}, state={state} -> vk state={key_state}");
        if let Ok(vk_guard) = self.state.virtual_keyboard.lock() {
            if let Some(vk) = vk_guard.as_ref() {
                vk.key(time, key, key_state);
            }
        }
    }

    /// v2 uses a double-buffered state: requests are applied on `commit`,
    /// whose serial must match the last `done` event received.
    pub fn commit_string(&self, text: &str) {
        if let Some(im) = &self.input_method {
            im.commit_string(text.to_string());
            im.commit(self.state.serial);
        }
    }

    pub fn set_preedit(&self, text: &str, cursor: i32) {
        if let Some(im) = &self.input_method {
            im.set_preedit_string(text.to_string(), cursor, cursor);
            im.commit(self.state.serial);
        }
    }

    pub fn clear_preedit(&self) {
        if let Some(im) = &self.input_method {
            im.set_preedit_string(String::new(), 0, 0);
            im.commit(self.state.serial);
        }
    }

    pub fn flush(&self) -> Result<()> {
        self.connection
            .flush()
            .map_err(|e| Error::Io(std::io::Error::other(e)))?;
        Ok(())
    }

    pub fn create_candidate_surface(&mut self) -> Result<()> {
        let compositor = self.compositor.as_ref().ok_or(Error::NoCompositor)?;
        let input_method = self.get_input_method()?.clone();

        let qh = self.event_queue.handle();

        let scale = self.scale_ctx.new_surface_scale();
        let surface = compositor.create_surface(&qh, scale.clone());
        let (viewport, fractional) = self.scale_ctx.attach(&surface, &qh, &scale);

        let popup_surface = input_method.get_input_popup_surface(&surface, &qh, self.state.clone());

        self.candidate_surface = Some(surface);
        self.candidate_scale = Some(scale);
        self.candidate_viewport = viewport;
        self.candidate_fractional = fractional;
        self.input_popup_surface = Some(popup_surface);

        self.connection
            .flush()
            .map_err(|e| Error::Io(std::io::Error::other(e)))?;

        debug!("Created input popup surface (v2)");
        Ok(())
    }

    pub fn show_candidate_window(
        &mut self,
        candidates: &[CandidateItem],
        highlighted_index: usize,
        theme: &PanelTheme,
    ) -> Result<()> {
        // 面板展开视图决定增高与宽度（候选栏高度随主题字号自适应）
        let page = self.state.panel_page;
        let panel_height = match page {
            Some(PanelPage::Menu) => menu_panel_height(),
            Some(PanelPage::Clipboard | PanelPage::QuickSend) => list_panel_height(),
            Some(_) => {
                let tabs = self.state.panel_grid.tab_count();
                grid_panel_height(tabs, self.state.panel_grid.has_pager)
            }
            None => 0,
        };
        // 面板区与候选栏之间有 PANEL_GAP（对齐 XimeYao）：面板展开时
        // buffer 高度多出这 4px 缝隙，命中换算同步（daemon 指针事件）。
        let height = theme.bar_height()
            + if panel_height > 0 {
                xime_ui::menu::PANEL_GAP + panel_height
            } else {
                0
            };

        // Take surface out of self for width measurement and drawing
        let mut surface = self.renderer.take().unwrap_or_default();
        // measure_candidates 已包含右侧菜单按钮宽度
        let measured = surface.measure_candidates(candidates, theme);
        // 面板宽度跟随候选栏，但不小于面板最小宽度（对齐 XimeYao）。
        let width = measured.max(PANEL_MIN_WIDTH);

        if self.candidate_surface.is_none() {
            self.create_candidate_surface()?;
        }

        if let Some(buffer) = self.current_buffer.take() {
            buffer.destroy();
        }
        if let Some(pool) = self.current_pool.take() {
            pool.destroy();
        }

        // Clone needed resources out of self before mutable operations
        let shm = self.shm.clone().ok_or(Error::NoShm)?;
        let surface_obj = self.candidate_surface.clone().unwrap();
        let qh = self.event_queue.handle();

        let scale = self
            .candidate_scale
            .as_ref()
            .map(SurfaceScale::factor)
            .unwrap_or(1.0);
        let physical_width = scaled_dimension(width, scale);
        let physical_height = scaled_dimension(height, scale);
        let stride = physical_width * 4;
        let shm_size = stride * physical_height;

        // Create SHM pool (doesn't borrow self since we pass cloned resources)
        let fd = Self::create_anonymous_file(shm_size)?;
        let pool = shm.create_pool(fd.as_fd(), shm_size as i32, &qh, self.state.clone());
        self.current_pool = Some(pool.clone());

        // mmap SHM buffer and draw with iced
        let buf_size = (physical_width * physical_height * 4) as usize;
        let size_nonzero = std::num::NonZero::new(buf_size).expect("size should be non-zero");

        let ptr = unsafe {
            nix::sys::mman::mmap(
                None,
                size_nonzero,
                nix::sys::mman::ProtFlags::PROT_READ | nix::sys::mman::ProtFlags::PROT_WRITE,
                nix::sys::mman::MapFlags::MAP_SHARED,
                &fd,
                0,
            )
            .map_err(|e| Error::Io(std::io::Error::from_raw_os_error(e as i32)))?
        };

        let pixels: &mut [u8] =
            unsafe { slice::from_raw_parts_mut(ptr.as_ptr() as *mut u8, buf_size) };

        // 统一 iced 绘制：候选栏 + 菜单按钮 + 展开视图（菜单网格/内容网格）
        surface.draw_panel_scaled(
            pixels,
            width,
            height,
            candidates,
            highlighted_index,
            theme,
            page,
            &self.state.panel_list.clone(),
            &self.state.panel_grid.clone(),
            scale,
        );

        unsafe {
            nix::sys::mman::munmap(ptr, buf_size)
                .map_err(|e| Error::Io(std::io::Error::from_raw_os_error(e as i32)))?;
        }

        // Put surface back into self
        self.renderer = Some(surface);

        let buffer = pool.create_buffer(
            0,
            physical_width as i32,
            physical_height as i32,
            stride as i32,
            wl_shm::Format::Argb8888,
            &qh,
            self.state.clone(),
        );
        self.current_buffer = Some(buffer.clone());

        // 分数缩放：buffer 按物理像素渲染，viewport 把逻辑尺寸固定回布局尺寸；
        // 没有 viewporter 时退回整数 buffer scale。
        if let Some(viewport) = &self.candidate_viewport {
            surface_obj.set_buffer_scale(1);
            viewport.set_destination(width as i32, height as i32);
        } else {
            surface_obj.set_buffer_scale(integer_buffer_scale(scale));
        }

        // 候选栏（buffer 顶部候选栏高度）锚定光标，菜单面板在其下方展开。
        surface_obj.attach(Some(&buffer), 0, 0);
        surface_obj.damage_buffer(0, 0, physical_width as i32, physical_height as i32);
        surface_obj.commit();

        Ok(())
    }

    pub fn hide_candidate_window(&mut self) {
        if let Some(surface) = &self.candidate_surface {
            surface.attach(None::<&WlBuffer>, 0, 0);
            surface.commit();
        }
    }

    /// 是否支持钉在屏幕底部居中的语音悬浮面板。
    pub fn supports_voice_overlay(&self) -> bool {
        self.voice.available()
    }

    pub fn show_voice_overlay(
        &mut self,
        view: &xime_ui::voice::VoiceView,
        theme: &PanelTheme,
    ) -> Result<()> {
        let compositor = self.compositor.as_ref().ok_or(Error::NoCompositor)?;
        let shm = self.shm.clone().ok_or(Error::NoShm)?;
        let qh = self.event_queue.handle();
        self.voice
            .show(
                compositor,
                &shm,
                &qh,
                self.state.clone(),
                &self.state.voice_configured,
                &self.state.voice_surface,
                view,
                theme,
            )
            .map_err(|e| Error::Io(std::io::Error::other(e)))?;
        self.connection
            .flush()
            .map_err(|e| Error::Io(std::io::Error::other(e)))?;
        Ok(())
    }

    pub fn hide_voice_overlay(&mut self) {
        self.voice.hide();
        let _ = self.connection.flush();
    }

    /// 候选栏自然宽度（内容 + 菜单按钮），用于命中测试。
    pub fn candidate_width(&mut self, candidates: &[CandidateItem], theme: &PanelTheme) -> u32 {
        let mut surface = self.renderer.take().unwrap_or_default();
        let width = surface.measure_candidates(candidates, theme);
        self.renderer = Some(surface);
        width
    }

    /// 打开面板页面：仅设置页标志与注入数据（渲染随下一次
    /// show_candidate_window 生效；高度按页面计算）。
    pub fn show_panel(
        &mut self,
        page: PanelPage,
        list: &PanelList,
        grid: &PanelGrid,
    ) -> Result<()> {
        self.state.panel_page = Some(page);
        self.state.panel_list = list.clone();
        self.state.panel_grid = grid.clone();
        debug!("Panel page set to {page:?} (rendered on next candidate refresh)");
        Ok(())
    }

    pub fn hide_panel(&mut self) {
        self.state.panel_page = None;
        self.state.panel_list = PanelList::default();
        self.state.panel_grid = PanelGrid::default();
    }

    /// Show a single key root display window
    /// Displays "a: 工匚戈艹廿龷七弋戈" in a small popup
    pub fn show_root_window(&mut self, key: char, root: &str, theme: &PanelTheme) -> Result<()> {
        let mut surface = self.renderer.take().unwrap_or_default();
        let width = surface.measure_root(key, root, theme);
        let height = theme.bar_height();

        // Use candidate_surface to display root (same surface, different content)
        let shm = self.shm.clone().ok_or(Error::NoShm)?;
        let surface_obj = self
            .candidate_surface
            .clone()
            .ok_or(Error::Io(std::io::Error::other("No candidate surface")))?;

        // Destroy old buffer and pool
        if let Some(buffer) = self.current_buffer.take() {
            buffer.destroy();
        }
        if let Some(pool) = self.current_pool.take() {
            pool.destroy();
        }

        let qh = self.event_queue.handle();

        let scale = self
            .candidate_scale
            .as_ref()
            .map(SurfaceScale::factor)
            .unwrap_or(1.0);
        let physical_width = scaled_dimension(width, scale);
        let physical_height = scaled_dimension(height, scale);
        let stride = physical_width * 4;
        let size = stride * physical_height;

        let fd = Self::create_anonymous_file(size)?;
        let pool = shm.create_pool(fd.as_fd(), size as i32, &qh, self.state.clone());
        self.current_pool = Some(pool.clone());

        self.draw_root(&fd, width, height, scale, key, root, theme, &mut surface)?;
        self.renderer = Some(surface);

        let buffer = pool.create_buffer(
            0,
            physical_width as i32,
            physical_height as i32,
            stride as i32,
            wl_shm::Format::Argb8888,
            &qh,
            self.state.clone(),
        );
        self.current_buffer = Some(buffer.clone());

        if let Some(viewport) = &self.candidate_viewport {
            surface_obj.set_buffer_scale(1);
            viewport.set_destination(width as i32, height as i32);
        } else {
            surface_obj.set_buffer_scale(integer_buffer_scale(scale));
        }

        surface_obj.attach(Some(&buffer), 0, 0);
        surface_obj.damage_buffer(0, 0, physical_width as i32, physical_height as i32);
        surface_obj.commit();

        self.connection
            .flush()
            .map_err(|e| Error::Io(std::io::Error::other(e)))?;

        Ok(())
    }

    pub fn hide_root_window(&mut self) {
        // No need to hide, main loop will restore candidate display
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_root(
        &self,
        fd: &OwnedFd,
        width: u32,
        height: u32,
        scale: f32,
        key: char,
        root: &str,
        theme: &PanelTheme,
        surface: &mut IcedSurface,
    ) -> Result<()> {
        let size = (scaled_dimension(width, scale) * scaled_dimension(height, scale) * 4) as usize;
        let size_nonzero = std::num::NonZero::new(size).expect("size should be non-zero");

        let ptr = unsafe {
            nix::sys::mman::mmap(
                None,
                size_nonzero,
                nix::sys::mman::ProtFlags::PROT_READ | nix::sys::mman::ProtFlags::PROT_WRITE,
                nix::sys::mman::MapFlags::MAP_SHARED,
                fd.as_fd(),
                0,
            )
            .map_err(|e| Error::Io(std::io::Error::from_raw_os_error(e as i32)))?
        };

        let pixels: &mut [u8] = unsafe { slice::from_raw_parts_mut(ptr.as_ptr() as *mut u8, size) };

        surface.draw_root_scaled(pixels, width, height, key, root, theme, scale);

        unsafe {
            nix::sys::mman::munmap(ptr, size)
                .map_err(|e| Error::Io(std::io::Error::from_raw_os_error(e as i32)))?;
        }

        Ok(())
    }

    fn create_anonymous_file(size: u32) -> Result<OwnedFd> {
        // memfd：纯匿名内存，不落文件系统（/tmp tmpfs 满时写页会 SIGBUS）。
        if let Ok(fd) = nix::sys::memfd::memfd_create(
            c"xime-shm",
            nix::sys::memfd::MemFdCreateFlag::MFD_CLOEXEC,
        ) {
            let file = std::fs::File::from(fd);
            file.set_len(size as u64)?;
            return Ok(file.into());
        }

        // 回退：老内核无 memfd 时用 O_TMPFILE。
        let fd = nix::fcntl::open(
            &std::env::temp_dir(),
            nix::fcntl::OFlag::O_TMPFILE | nix::fcntl::OFlag::O_RDWR | nix::fcntl::OFlag::O_CLOEXEC,
            nix::sys::stat::Mode::empty(),
        )
        .map_err(|e| Error::Io(std::io::Error::from_raw_os_error(e as i32)))?;

        let owned_fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let file = std::fs::File::from(owned_fd);
        file.set_len(size as u64)?;

        Ok(file.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_state_counts_as_pressed() {
        use wayland_client::protocol::wl_keyboard::KeyState;
        use wayland_client::WEnum;
        assert!(key_state_is_pressed(&WEnum::Value(KeyState::Pressed)));
        assert!(key_state_is_pressed(&WEnum::Value(KeyState::Repeated)));
        assert!(!key_state_is_pressed(&WEnum::Value(KeyState::Released)));
    }

    #[test]
    fn repeat_info_defaults_and_updates() {
        let data = InputMethodData::default();
        // 还没收到 repeat_info：用 Wayland 常见默认值
        assert_eq!(data.repeat_info(), (25, 600));
        *data.repeat_info.lock().unwrap() = Some((40, 250));
        assert_eq!(data.repeat_info(), (40, 250));
        // rate=0 表示禁用重复，不能被默认值吞掉
        *data.repeat_info.lock().unwrap() = Some((0, 600));
        assert_eq!(data.repeat_info(), (0, 600));
    }

    /// 槽位被占时不能每轮主循环都重建：退避窗口内必须拒绝。
    #[test]
    fn slot_conflict_backoff_throttles_rebuilds() {
        let t0 = Instant::now();
        let mut guard = SlotConflictGuard::default();

        // 第一次冲突（可能是锁屏回来）：立即允许重建。
        assert!(guard.due(true, t0));
        guard.on_attempt(t0);
        assert!(guard.conflicted());

        // 窗口内拒绝重建，否则就是「每轮一次阻塞往返」的空转。
        assert!(!guard.due(true, t0 + Duration::from_millis(500)));

        // 2s 后允许第二次；次数上去后退避变长到 5s。
        assert!(guard.due(true, t0 + Duration::from_secs(2)));
        guard.on_attempt(t0 + Duration::from_secs(2));
        assert!(!guard.due(true, t0 + Duration::from_secs(4)));
        assert!(guard.due(true, t0 + Duration::from_secs(7)));
    }

    /// 重建成功后要清零，否则下次冲突（锁屏）会从 10s 起步，白等最多十秒。
    #[test]
    fn slot_conflict_resets_after_success() {
        let t0 = Instant::now();
        let mut guard = SlotConflictGuard::default();
        guard.on_attempt(t0);
        assert!(guard.conflicted());

        // 退避窗口内先到的「无冲突」还不能算成功（重建结果未可知）。
        assert!(!guard.due(false, t0 + Duration::from_secs(1)));
        assert!(guard.conflicted());

        // 稳过一个完整窗口：清零，下次从 1s 重新开始。
        assert!(!guard.due(false, t0 + Duration::from_secs(3)));
        assert!(!guard.conflicted());
        assert!(guard.due(true, t0 + Duration::from_secs(3)));
    }

    /// 退避序列本身：1s / 2s / 5s，之后 10s 封顶。
    #[test]
    fn slot_conflict_backoff_caps_at_ten_seconds() {
        assert_eq!(SlotConflictGuard::backoff(0), Duration::from_secs(1));
        assert_eq!(SlotConflictGuard::backoff(1), Duration::from_secs(2));
        assert_eq!(SlotConflictGuard::backoff(2), Duration::from_secs(5));
        assert_eq!(SlotConflictGuard::backoff(3), Duration::from_secs(10));
        assert_eq!(SlotConflictGuard::backoff(99), Duration::from_secs(10));
    }
}
