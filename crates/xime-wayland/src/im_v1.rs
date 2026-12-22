use std::os::unix::io::{AsFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::slice;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tracing::{debug, error};
use wayland_backend::client::Backend;
use wayland_client;
use wayland_client::globals::{GlobalList, GlobalListContents};
use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_callback::WlCallback;
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_keyboard::WlKeyboard;
use wayland_client::protocol::wl_output::WlOutput;
use wayland_client::protocol::wl_pointer::WlPointer;
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::protocol::wl_shm::WlShm;
use wayland_client::protocol::wl_shm_pool::WlShmPool;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::protocol::*;
use wayland_client::{event_created_child, globals::registry_queue_init, Connection, EventQueue};
use wayland_client::{Dispatch, Proxy, QueueHandle};
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1;
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1::WpFractionalScaleV1;
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::ZwlrLayerShellV1;
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1;
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::ZwlrLayerSurfaceV1;

use crate::scale::{integer_buffer_scale, scaled_dimension, ScaleContext, SurfaceScale};
use crate::voice_layer::VoicePanel;
use xime_ui::voice::VoiceView;
use xime_ui::{
    grid_panel_height, list_panel_height, menu_panel_height, CandidateItem, IcedSurface, PanelGrid,
    PanelList, PanelPage, PanelTheme, PANEL_MIN_WIDTH,
};

pub mod __interfaces {
    use wayland_client::protocol::__interfaces::*;
    wayland_scanner::generate_interfaces!("protocols/input-method-unstable-v1.xml");
}

use self::__interfaces::*;

wayland_scanner::generate_client_code!("protocols/input-method-unstable-v1.xml");

pub use zwp_input_method_context_v1::Event as ContextEvent;
pub use zwp_input_method_context_v1::ZwpInputMethodContextV1;
pub use zwp_input_method_v1::Event as ImV1Event;
pub use zwp_input_method_v1::ZwpInputMethodV1;
pub use zwp_input_panel_surface_v1::ZwpInputPanelSurfaceV1;
pub use zwp_input_panel_v1::ZwpInputPanelV1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InputMethodV1State {
    #[default]
    Inactive,
    Active,
}

pub use crate::{KeyEvent, PointerEvent};

#[derive(Clone, Default)]
pub struct InputMethodV1Data {
    pub serial: u32,
    pub state: InputMethodV1State,
    pub surrounding_text: Option<String>,
    pub surrounding_cursor: u32,
    pub surrounding_anchor: u32,
    pub content_hint: u32,
    pub content_purpose: u32,
    pub context: Arc<Mutex<Option<ZwpInputMethodContextV1>>>,
    pub keyboard: Arc<Mutex<Option<WlKeyboard>>>,
    pub key_events: Arc<Mutex<Vec<KeyEvent>>>,
    pub pointer_events: Arc<Mutex<Vec<PointerEvent>>>,
    pub pointer_pos: Arc<Mutex<(f64, f64)>>,
    /// 语音悬浮层 surface（show_voice_overlay 创建时登记；指针 Enter 用它
    /// 判别事件来源 surface——悬浮层点击不参与候选栏命中）。
    pub voice_surface: Arc<Mutex<Option<WlSurface>>>,
    /// 语音面板已收到 layer-surface configure（可以 attach buffer 了）。
    pub voice_configured: Arc<Mutex<bool>>,
    /// 当前指针悬停的 surface 是否为语音悬浮层（Enter 时判定）。
    pub pointer_on_voice: Arc<Mutex<bool>>,
    /// 面板展开视图（菜单网格/内容网格），影响候选栏增高与渲染。
    /// 当前面板页面（None = 收起）；数据（列表/网格）由 daemon 注入。
    pub panel_page: Option<PanelPage>,
    pub panel_list: PanelList,
    pub panel_grid: PanelGrid,
    pub modifiers: Arc<Mutex<(u32, u32, u32, u32)>>,
    pub keymap_pending: Arc<Mutex<Option<(OwnedFd, usize)>>>,
    /// 合成器通告的按键重复参数 `(rate, delay_ms)`。
    ///
    /// grab 期间合成器**不再**自动重复按键，只把参数告诉我们；重复必须由
    /// 输入法按该值自己重投「按下」事件（fcitx5 wayland 前端同构）。
    pub repeat_info: Arc<Mutex<Option<(i32, i32)>>>,
    /// 应用侧请求清空组合（context.reset）。daemon 轮询取走并清理组合状态。
    pub reset_pending: Arc<Mutex<bool>>,
    /// 楔死探测：已发出未 ack 的 wl_display.sync 时刻（wl_callback Done 时
    /// 清空）。超时未 ack = 合成器侧连接楔死，dispatch 返回 Err 交给自愈。
    pub sync_outstanding: Arc<Mutex<Option<Instant>>>,
    /// 已绑定 wl_output 报告的整数缩放（无分数协议时的回退）。
    pub output_scale: Arc<Mutex<i32>>,
    /// 任一 surface 的缩放值变化（daemon 据此重绘已显示窗口）。
    pub scale_dirty: Arc<AtomicBool>,
}

impl InputMethodV1Data {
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

impl Dispatch<WlCallback, InputMethodV1Data> for InputMethodV1Data {
    fn event(
        state: &mut InputMethodV1Data,
        _proxy: &WlCallback,
        event: <WlCallback as Proxy>::Event,
        _data: &InputMethodV1Data,
        _conn: &wayland_client::Connection,
        _qhandle: &QueueHandle<InputMethodV1Data>,
    ) {
        if matches!(event, wl_callback::Event::Done { .. }) {
            if let Ok(mut pending) = state.sync_outstanding.lock() {
                *pending = None;
            }
            // done 事件本身是析构（wayland.xml：type="destructor"），无需发送 destroy
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for InputMethodV1Data {
    fn event(
        _state: &mut InputMethodV1Data,
        _proxy: &WlRegistry,
        _event: <WlRegistry as Proxy>::Event,
        _data: &GlobalListContents,
        _conn: &wayland_client::Connection,
        _qhandle: &QueueHandle<InputMethodV1Data>,
    ) {
    }
}

impl Dispatch<WlSeat, InputMethodV1Data> for InputMethodV1Data {
    fn event(
        _state: &mut InputMethodV1Data,
        _proxy: &WlSeat,
        _event: <WlSeat as Proxy>::Event,
        _data: &InputMethodV1Data,
        _conn: &wayland_client::Connection,
        _qhandle: &QueueHandle<InputMethodV1Data>,
    ) {
    }
}

impl Dispatch<WlOutput, InputMethodV1Data> for InputMethodV1Data {
    fn event(
        state: &mut InputMethodV1Data,
        _proxy: &WlOutput,
        event: <WlOutput as Proxy>::Event,
        _data: &InputMethodV1Data,
        _conn: &wayland_client::Connection,
        _qhandle: &QueueHandle<InputMethodV1Data>,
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

impl Dispatch<ZwpInputMethodV1, InputMethodV1Data> for InputMethodV1Data {
    fn event(
        state: &mut InputMethodV1Data,
        _proxy: &ZwpInputMethodV1,
        event: <ZwpInputMethodV1 as Proxy>::Event,
        _data: &InputMethodV1Data,
        _conn: &wayland_client::Connection,
        qhandle: &QueueHandle<InputMethodV1Data>,
    ) {
        match event {
            ImV1Event::Activate { id } => {
                debug!("zwp_input_method_v1 ACTIVATE event received");
                state.state = InputMethodV1State::Active;
                let keyboard = id.grab_keyboard(qhandle, state.clone());
                if let Ok(mut kb) = state.keyboard.lock() {
                    *kb = Some(keyboard);
                    debug!("Grabbed keyboard successfully");
                }
                if let Ok(mut ctx) = state.context.lock() {
                    *ctx = Some(id);
                    debug!("Stored context successfully");
                }
            }
            ImV1Event::Deactivate { context: _ } => {
                debug!("zwp_input_method_v1 DEACTIVATE event received");
                state.state = InputMethodV1State::Inactive;
                if let Ok(mut ctx) = state.context.lock() {
                    *ctx = None;
                }
                if let Ok(mut kb) = state.keyboard.lock() {
                    *kb = None;
                }
            }
        }
    }

    event_created_child!(InputMethodV1Data, ZwpInputMethodV1, [
        zwp_input_method_v1::EVT_ACTIVATE_OPCODE => (ZwpInputMethodContextV1, InputMethodV1Data::default()),
    ]);
}

impl Dispatch<ZwpInputMethodContextV1, InputMethodV1Data> for InputMethodV1Data {
    fn event(
        state: &mut InputMethodV1Data,
        _proxy: &ZwpInputMethodContextV1,
        event: <ZwpInputMethodContextV1 as Proxy>::Event,
        _data: &InputMethodV1Data,
        _conn: &wayland_client::Connection,
        _qhandle: &QueueHandle<InputMethodV1Data>,
    ) {
        match event {
            ContextEvent::SurroundingText {
                text,
                cursor,
                anchor,
            } => {
                debug!(
                    "Context SURROUNDING_TEXT: cursor={}, anchor={}, len={}",
                    cursor,
                    anchor,
                    text.len()
                );
                state.surrounding_text = Some(text);
                state.surrounding_cursor = cursor;
                state.surrounding_anchor = anchor;
            }
            ContextEvent::ContentType { hint, purpose } => {
                debug!("Context CONTENT_TYPE: hint={}, purpose={}", hint, purpose);
                state.content_hint = hint;
                state.content_purpose = purpose;
            }
            ContextEvent::CommitState { serial } => {
                debug!("Context COMMIT_STATE: serial={}", serial);
                state.serial = serial;
            }
            ContextEvent::Reset => {
                debug!("Context RESET event received");
                // 协议要求：应用 reset 后组合器应清空 IM 侧组合状态。
                // 置位待 daemon 取走处理（协议层不持有 Rime）。
                if let Ok(mut pending) = state.reset_pending.lock() {
                    *pending = true;
                }
            }
            _ => {
                debug!("Context event: {:?}", event);
            }
        }
    }
}

impl Dispatch<WlPointer, InputMethodV1Data> for InputMethodV1Data {
    fn event(
        state: &mut InputMethodV1Data,
        _proxy: &WlPointer,
        event: <WlPointer as Proxy>::Event,
        _data: &InputMethodV1Data,
        _conn: &wayland_client::Connection,
        _qhandle: &QueueHandle<InputMethodV1Data>,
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
                // 记录指针所在 surface 的类别：语音悬浮层的点击与候选栏命中
                // 几何无关，daemon 端按 on_voice 单独处理。
                let on_voice = state
                    .voice_surface
                    .lock()
                    .ok()
                    .and_then(|v| v.clone())
                    .is_some_and(|v| v.id() == surface.id());
                if let Ok(mut flag) = state.pointer_on_voice.lock() {
                    *flag = on_voice;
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
                    "Pointer button: serial={}, button={}, pressed={}, pos=({:.0},{:.0}) on_voice={}",
                    serial, button, pressed, pos.0, pos.1, on_voice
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

impl Dispatch<ZwpInputPanelV1, InputMethodV1Data> for InputMethodV1Data {
    fn event(
        _state: &mut InputMethodV1Data,
        _proxy: &ZwpInputPanelV1,
        _event: <ZwpInputPanelV1 as Proxy>::Event,
        _data: &InputMethodV1Data,
        _conn: &wayland_client::Connection,
        _qhandle: &QueueHandle<InputMethodV1Data>,
    ) {
    }
}

/// `Pressed` / `Repeated` 都按按下处理。
///
/// grab 期间重复按键由合成器发 `KeyState::Repeated`（KWin 实测 ~40ms 一条）；
/// 只认 `Pressed` 会把它们当成释放转发，应用收到一串孤儿释放——表现为
/// 按住方向键只移动一格。
fn key_state_is_pressed(state: &wayland_client::WEnum<wl_keyboard::KeyState>) -> bool {
    matches!(
        state,
        wayland_client::WEnum::Value(wl_keyboard::KeyState::Pressed)
            | wayland_client::WEnum::Value(wl_keyboard::KeyState::Repeated)
    )
}

impl Dispatch<WlKeyboard, InputMethodV1Data> for InputMethodV1Data {
    fn event(
        state: &mut InputMethodV1Data,
        _proxy: &WlKeyboard,
        event: <WlKeyboard as Proxy>::Event,
        _data: &InputMethodV1Data,
        _conn: &wayland_client::Connection,
        _qhandle: &QueueHandle<InputMethodV1Data>,
    ) {
        match event {
            wl_keyboard::Event::Keymap {
                format: _,
                fd,
                size,
            } => {
                debug!("Keymap event received, size={}", size);
                if let Ok(mut keymap) = state.keymap_pending.lock() {
                    *keymap = Some((fd, size as usize));
                }
            }
            wl_keyboard::Event::Key {
                serial,
                time,
                key,
                state: key_state,
            } => {
                let state_str = match &key_state {
                    wayland_client::WEnum::Value(wl_keyboard::KeyState::Pressed) => "Pressed",
                    wayland_client::WEnum::Value(wl_keyboard::KeyState::Released) => "Released",
                    wayland_client::WEnum::Value(wl_keyboard::KeyState::Repeated) => "Repeated",
                    _ => return,
                };
                let pressed = key_state_is_pressed(&key_state);
                debug!(
                    "Key event: serial={}, key={}, state={}, pressed={}",
                    serial, key, state_str, pressed
                );
                let repeated = matches!(
                    key_state,
                    wayland_client::WEnum::Value(wl_keyboard::KeyState::Repeated)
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
            wl_keyboard::Event::Modifiers {
                serial: _,
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
            } => {
                debug!(
                    "Keyboard MODIFIERS: depressed={}, latched={}, locked={}, group={}",
                    mods_depressed, mods_latched, mods_locked, group
                );
                if let Ok(mut mods) = state.modifiers.lock() {
                    *mods = (mods_depressed, mods_latched, mods_locked, group);
                }
                // 修饰键事件**一对一**转发给当前 context（对齐 fcitx5
                // waylandimserver.cpp::modifiersCallback 的做法）。
                //
                // 这是唯一正确的模型：`zwp_input_method_context_v1.key` 只携带
                // 按键本体，修饰位必须靠 `modifiers` 单独通知，而且**必须在
                // 收到 wl_keyboard.modifiers 的那一刻就转发**。
                //
                // 曾经的错误做法是在 daemon 里缓存"上次转发的修饰态"，只在
                // 转发按键时顺带发一次——那样 Ctrl 的按下与松开会因为"按键被
                // Rime 消费"而只发出去一半，客户端永久残留 Ctrl 按下态，整个
                // 系统变成 Ctrl+点击。这里不缓存、不做条件判断，收到就转发，
                // 状态天然收敛到合成器的真值。
                let relay = state
                    .context
                    .lock()
                    .ok()
                    .and_then(|ctx| ctx.clone())
                    .map(|ctx| (ctx, state.serial));
                if let Some((ctx, serial)) = relay {
                    ctx.modifiers(serial, mods_depressed, mods_latched, mods_locked, group);
                    debug!("Relayed MODIFIERS to context: serial={}", serial);
                }
            }
            wl_keyboard::Event::RepeatInfo { rate, delay } => {
                debug!("Keyboard REPEAT_INFO: rate={}, delay={}", rate, delay);
                if let Ok(mut info) = state.repeat_info.lock() {
                    *info = Some((rate, delay));
                }
            }
            wl_keyboard::Event::Enter {
                serial: _,
                surface: _,
                keys: _,
            } => {
                debug!("Keyboard ENTER (focused surface gained keyboard)");
            }
            wl_keyboard::Event::Leave {
                serial: _,
                surface: _,
            } => {
                debug!("Keyboard LEAVE (focused surface lost keyboard)");
            }
            _ => {
                debug!("Keyboard event: {:?}", event);
            }
        }
    }
}

impl Dispatch<ZwlrLayerShellV1, InputMethodV1Data> for InputMethodV1Data {
    fn event(
        _state: &mut InputMethodV1Data,
        _proxy: &ZwlrLayerShellV1,
        _event: <ZwlrLayerShellV1 as Proxy>::Event,
        _data: &InputMethodV1Data,
        _conn: &wayland_client::Connection,
        _qhandle: &QueueHandle<InputMethodV1Data>,
    ) {
        // layer_shell 全局本身没有事件。
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, InputMethodV1Data> for InputMethodV1Data {
    fn event(
        state: &mut InputMethodV1Data,
        proxy: &ZwlrLayerSurfaceV1,
        event: <ZwlrLayerSurfaceV1 as Proxy>::Event,
        _data: &InputMethodV1Data,
        _conn: &wayland_client::Connection,
        _qhandle: &QueueHandle<InputMethodV1Data>,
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
                // 合成器不要这个 surface 了：下一帧重建。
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

impl Dispatch<WlCompositor, InputMethodV1Data> for InputMethodV1Data {
    fn event(
        _state: &mut InputMethodV1Data,
        _proxy: &WlCompositor,
        _event: <WlCompositor as Proxy>::Event,
        _data: &InputMethodV1Data,
        _conn: &wayland_client::Connection,
        _qhandle: &QueueHandle<InputMethodV1Data>,
    ) {
    }
}

impl Dispatch<WlShm, InputMethodV1Data> for InputMethodV1Data {
    fn event(
        _state: &mut InputMethodV1Data,
        _proxy: &WlShm,
        _event: <WlShm as Proxy>::Event,
        _data: &InputMethodV1Data,
        _conn: &wayland_client::Connection,
        _qhandle: &QueueHandle<InputMethodV1Data>,
    ) {
    }
}

impl Dispatch<WlBuffer, InputMethodV1Data> for InputMethodV1Data {
    fn event(
        _state: &mut InputMethodV1Data,
        _proxy: &WlBuffer,
        _event: <WlBuffer as Proxy>::Event,
        _data: &InputMethodV1Data,
        _conn: &wayland_client::Connection,
        _qhandle: &QueueHandle<InputMethodV1Data>,
    ) {
    }
}

impl Dispatch<WlShmPool, InputMethodV1Data> for InputMethodV1Data {
    fn event(
        _state: &mut InputMethodV1Data,
        _proxy: &WlShmPool,
        _event: <WlShmPool as Proxy>::Event,
        _data: &InputMethodV1Data,
        _conn: &wayland_client::Connection,
        _qhandle: &QueueHandle<InputMethodV1Data>,
    ) {
    }
}

impl Dispatch<ZwpInputPanelSurfaceV1, InputMethodV1Data> for InputMethodV1Data {
    fn event(
        _state: &mut InputMethodV1Data,
        _proxy: &ZwpInputPanelSurfaceV1,
        _event: <ZwpInputPanelSurfaceV1 as Proxy>::Event,
        _data: &InputMethodV1Data,
        _conn: &wayland_client::Connection,
        _qhandle: &QueueHandle<InputMethodV1Data>,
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

    #[error("No input method available")]
    NoInputMethod,

    #[error("No input panel available")]
    NoInputPanel,

    #[error("No output available")]
    NoOutput,

    #[error("No compositor available")]
    NoCompositor,

    #[error("No SHM available")]
    NoShm,

    #[error("No seat available")]
    NoSeat,

    #[error("No active context")]
    NoContext,

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

pub struct WaylandConnectionV1 {
    connection: Connection,
    event_queue: EventQueue<InputMethodV1Data>,
    state: InputMethodV1Data,
    seat: Option<WlSeat>,
    // 保持 proxy 存活以接收指针事件；事件经 state.pointer_events 收集。
    #[allow(dead_code)]
    pointer: Option<WlPointer>,
    input_method: Option<ZwpInputMethodV1>,
    input_panel: Option<ZwpInputPanelV1>,
    compositor: Option<WlCompositor>,
    shm: Option<WlShm>,
    #[allow(dead_code)]
    output: Option<WlOutput>,
    has_v1_global: bool,
    panel_surface: Option<ZwpInputPanelSurfaceV1>,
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
    /// 不用 `zwp_input_panel_surface_v1`：KWin 6 只显示屏幕键盘自己的面板，
    /// 第三方输入法建的 input panel surface 创建成功但屏幕上不出现
    /// （2026-11-18 实测）。layer shell 在 KWin/COSMIC/wlroots 上都能用。
    voice: VoicePanel,
    /// 上次 sync 探针发送时刻（楔死探测节流）。
    last_sync_probe: Instant,
}

impl WaylandConnectionV1 {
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
        event_queue: EventQueue<InputMethodV1Data>,
        qh: &QueueHandle<InputMethodV1Data>,
    ) -> Result<Self> {
        let state = InputMethodV1Data::default();

        let seat: Option<WlSeat> = globals.bind(qh, 1..=8, state.clone()).ok();

        let pointer: Option<WlPointer> = seat.as_ref().map(|s| s.get_pointer(qh, state.clone()));

        let compositor: Option<WlCompositor> = globals.bind(qh, 1..=6, state.clone()).ok();

        let shm: Option<WlShm> = globals.bind(qh, 1..=1, state.clone()).ok();

        let input_method: Option<ZwpInputMethodV1> = globals.bind(qh, 1..=1, state.clone()).ok();

        let input_panel: Option<ZwpInputPanelV1> = globals.bind(qh, 1..=1, state.clone()).ok();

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

        let layer_shell: Option<ZwlrLayerShellV1> = globals.bind(qh, 1..=5, state.clone()).ok();

        // Check if v1 global exists by checking bind result
        let has_v1_global = input_method.is_some() || input_panel.is_some();

        Ok(Self {
            connection,
            event_queue,
            state,
            seat,
            pointer,
            input_method,
            input_panel,
            compositor,
            shm,
            output,
            has_v1_global,
            panel_surface: None,
            candidate_surface: None,
            candidate_scale: None,
            candidate_viewport: None,
            candidate_fractional: None,
            scale_ctx: scale_ctx.clone(),
            current_buffer: None,
            current_pool: None,
            renderer: None,
            voice: VoicePanel::new(layer_shell, scale_ctx.clone()),
            last_sync_probe: Instant::now(),
        })
    }

    pub fn has_zwp_input_method_v1_global(&self) -> bool {
        self.has_v1_global
    }

    pub fn get_seat(&self) -> Result<&WlSeat> {
        self.seat.as_ref().ok_or(Error::NoSeat)
    }

    pub fn get_input_method(&self) -> Result<&ZwpInputMethodV1> {
        self.input_method.as_ref().ok_or(Error::NoInputMethod)
    }

    pub fn dispatch_events(&mut self) -> Result<()> {
        // 非阻塞事件泵 + 合成器健康探测。此前是阻塞 roundtrip：KWin 侧
        // 停止应答时（连接楔死，socket 不报错）blocking_read 永久挂起，
        // 主循环连同按键处理/DBus 命令全部冻结，且 2026-10-05 的断连自愈
        // 只在 dispatch 返回 Err 时触发——挂起状态下自愈永远不会启动，
        // IM 激活的窗口里所有按键（含 Ctrl+A 等应用快捷键）被吸进黑洞。
        // 改为：已到事件立即派发 + 0 超时探可读（保住 1ms 按键延迟），
        // 另以周期性 wl_display.sync 的 ack 超时（2s）判定楔死并返回 Err，
        // 交给 daemon 的 HealScheduler 走既有恢复链（杀 launcher → KWin
        // 重拉 → 新 fd 重连）。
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

    pub fn get_state(&self) -> &InputMethodV1Data {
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

    /// 取走「缩放值变化」标志（daemon 用于重绘当前可见窗口）。
    pub fn take_scale_changed(&self) -> bool {
        self.state
            .scale_dirty
            .swap(false, std::sync::atomic::Ordering::AcqRel)
    }

    /// 面板展开视图（菜单网格/内容网格）。
    pub fn panel_page(&self) -> Option<PanelPage> {
        self.state.panel_page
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

    /// 合成器通告的按键重复参数（见 [`{name}::repeat_info`]）。
    pub fn repeat_info(&self) -> (i32, i32) {
        self.state.repeat_info()
    }

    /// 应用侧请求清空组合（context.reset）。取走即清；v2 协议无此事件。
    pub fn take_reset_pending(&self) -> bool {
        self.state
            .reset_pending
            .lock()
            .ok()
            .map(|mut p| std::mem::take(&mut *p))
            .unwrap_or(false)
    }

    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    pub fn event_queue(&mut self) -> &mut EventQueue<InputMethodV1Data> {
        &mut self.event_queue
    }

    pub fn get_context(&self) -> Option<ZwpInputMethodContextV1> {
        self.state.context.lock().ok().and_then(|ctx| ctx.clone())
    }

    pub fn commit_string(&self, text: &str) {
        if let Some(ctx) = self.get_context() {
            ctx.commit_string(self.state.serial, text.to_string());
        }
    }

    pub fn set_preedit(&self, text: &str, cursor: i32) {
        if let Some(ctx) = self.get_context() {
            ctx.preedit_cursor(cursor);
            ctx.preedit_string(self.state.serial, text.to_string(), "".to_string());
        }
    }

    pub fn clear_preedit(&self) {
        if let Some(ctx) = self.get_context() {
            ctx.preedit_string(self.state.serial, "".to_string(), "".to_string());
        }
    }

    pub fn flush(&self) -> Result<()> {
        self.connection
            .flush()
            .map_err(|e| Error::Io(std::io::Error::other(e)))?;
        Ok(())
    }

    pub fn forward_key(&self, serial: u32, time: u32, key: u32, state: u32) {
        if let Some(ctx) = self.get_context() {
            debug!("Forward key: key={key}, state={state}");
            // 原样转发 state（0/1/2）：协议要求与 wl_keyboard::key 一致，
            // 把 Repeated(2) 压成 Pressed(1) 会让长按重复失效。
            ctx.key(serial, time, key, state);
        }
    }

    /// 把 `wl_keyboard::modifiers` 事件转发给应用。
    ///
    /// 2026-10-26 实锤：grab 键盘后只转发 `key` 而不转发 `modifiers`，应用
    /// 永远不知道有修饰键按着——终端里 Ctrl+C（SIGINT）、Ctrl+X、Ctrl+Z
    /// 全部失效，因为应用收到的是一个"孤立的 c"。协议里 `modifiers` 与
    /// `key` 是配套的：`key` 只传按键本身，修饰位全靠 `modifiers` 通知。
    ///
    /// `serial` 必须用键盘事件的 serial（而非最近一次 commit_state 的），
    /// 应用按 serial 顺序匹配修饰状态与按键。
    pub fn forward_modifiers(
        &self,
        serial: u32,
        mods_depressed: u32,
        mods_latched: u32,
        mods_locked: u32,
        group: u32,
    ) {
        if let Some(ctx) = self.get_context() {
            ctx.modifiers(serial, mods_depressed, mods_latched, mods_locked, group);
        }
    }

    /// 拆除 IM 协议对象，用于连接销毁前的清理。
    ///
    /// `zwp_input_method_v1` 与 `zwp_input_method_context_v1` 在协议里
    /// **都没有 destroy 请求**，客户端无法主动注销，只能清掉本地引用 +
    /// flush 后断开连接，让合成器回收 grab。
    pub fn teardown_im_objects(&mut self) -> Result<()> {
        self.panel_surface = None;
        self.voice.destroy();
        self.candidate_surface = None;
        self.candidate_scale = None;
        self.candidate_viewport = None;
        self.candidate_fractional = None;
        self.current_buffer = None;
        self.current_pool = None;
        self.input_panel = None;
        self.input_method = None;
        self.state.state = InputMethodV1State::Inactive;

        // 把挂起请求（含未完成的 surface/buffer 销毁）刷给合成器，
        // 让它在 socket 关闭前尽可能处理完。
        let _ = self.connection.flush();
        Ok(())
    }

    pub fn create_candidate_surface(&mut self) -> Result<()> {
        let compositor = self.compositor.as_ref().ok_or(Error::NoCompositor)?;
        let input_panel = self.input_panel.as_ref().ok_or(Error::NoInputPanel)?;

        let qh = self.event_queue.handle();

        let scale = self.scale_ctx.new_surface_scale();
        let surface = compositor.create_surface(&qh, scale.clone());
        let (viewport, fractional) = self.scale_ctx.attach(&surface, &qh, &scale);

        let panel_surface = input_panel.get_input_panel_surface(&surface, &qh, self.state.clone());
        panel_surface.set_overlay_panel();

        self.candidate_surface = Some(surface);
        self.candidate_scale = Some(scale);
        self.candidate_viewport = viewport;
        self.candidate_fractional = fractional;
        self.panel_surface = Some(panel_surface);

        self.connection
            .flush()
            .map_err(|e| Error::Io(std::io::Error::other(e)))?;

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

    /// 是否支持钉在屏幕底部居中的语音悬浮面板。
    pub fn supports_voice_overlay(&self) -> bool {
        self.voice.available()
    }

    /// 语音悬浮面板整幅重绘（layer shell overlay，屏幕底部居中）。
    ///
    /// 首次调用只建 surface 并请求 configure，configure 到达后由 daemon 的
    /// ~30fps 节拍补上画面（layer shell 规定 configure 前 attach 无效）。
    pub fn show_voice_overlay(&mut self, view: &VoiceView, theme: &PanelTheme) -> Result<()> {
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
        // memfd：纯匿名内存，不落文件系统。之前用 O_TMPFILE 建在 /tmp（tmpfs），
        // tmpfs 写满时 set_len 仍成功（sparse），但写页时空间不足 → SIGBUS
        // （2026-10-02 实锤：t9 测试日志塞满 /tmp 导致候选窗崩溃）。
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
        assert!(
            key_state_is_pressed(&WEnum::Value(KeyState::Repeated)),
            "Repeated 必须是按下，否则应用收到孤儿释放"
        );
        assert!(!key_state_is_pressed(&WEnum::Value(KeyState::Released)));
    }

    #[test]
    fn repeat_info_defaults_and_updates() {
        let data = InputMethodV1Data::default();
        // 还没收到 repeat_info：用 Wayland 常见默认值
        assert_eq!(data.repeat_info(), (25, 600));
        *data.repeat_info.lock().unwrap() = Some((40, 250));
        assert_eq!(data.repeat_info(), (40, 250));
        // rate=0 表示禁用重复，不能被默认值吞掉
        *data.repeat_info.lock().unwrap() = Some((0, 600));
        assert_eq!(data.repeat_info(), (0, 600));
    }
}
