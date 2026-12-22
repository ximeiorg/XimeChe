//! Wayland 分数缩放公共设施（候选栏 / 字根窗 / 语音悬浮层共用）。
//!
//! KDE Plasma 在 125% / 150% / 175% 等分数缩放下会通过
//! `wp_fractional_scale_v1.preferred_scale` 通告「分子 / 120」的首选缩放。
//! 客户端按该比例渲染物理尺寸 buffer，再用 `wp_viewport.set_destination`
//! 把 surface 逻辑尺寸固定回布局尺寸，合成器就不必再把 1x buffer 拉伸放大
//! （此前候选框背景和文字边缘发虚的根因）。
//!
//! 没有 `wp_fractional_scale_v1` 的合成器退回到整数缩放：优先用
//! `wl_surface.preferred_buffer_scale`（wayland 1.22+），否则用输出缩放。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use tracing::debug;
use wayland_client::protocol::wl_surface::{self, WlSurface};
use wayland_client::{Dispatch, Proxy, QueueHandle};
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1;
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1::{
    self, WpFractionalScaleV1,
};
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;

use crate::im_v1::InputMethodV1Data;
use crate::im_v2::InputMethodData;

/// 首选缩放比上限（防止异常协议值把 SHM buffer 撑爆）。
const MAX_SCALE: f32 = 4.0;
/// 首选缩放比下限（KDE 允许 75% 等下采样缩放，不能钳到 1.0，否则仍被合成器缩小发虚）。
const MIN_SCALE: f32 = 0.25;

/// 一个 surface 的缩放状态（同时作为该 wl_surface 的 user data，接收
/// `preferred_buffer_scale`；分数对象事件也写回这里）。
#[derive(Clone)]
pub struct SurfaceScale {
    /// `wp_fractional_scale_v1.preferred_scale` 的分子（分母固定 120）。
    fractional_preferred: Arc<Mutex<Option<u32>>>,
    /// `wl_surface.preferred_buffer_scale`（整数缩放回退；未收到前用 output）。
    preferred_buffer_scale: Arc<Mutex<Option<i32>>>,
    /// 已绑定 wl_output 报告的缩放（旧合成器 / 仅 wl_output 场景的兜底）。
    output_scale: Arc<Mutex<i32>>,
    /// 缩放值是否变化过（daemon 据此重绘已显示的窗口）。
    dirty: Arc<AtomicBool>,
}

impl Default for SurfaceScale {
    fn default() -> Self {
        Self {
            fractional_preferred: Arc::new(Mutex::new(None)),
            preferred_buffer_scale: Arc::new(Mutex::new(None)),
            output_scale: Arc::new(Mutex::new(1)),
            dirty: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl SurfaceScale {
    pub fn new(output_scale: Arc<Mutex<i32>>, dirty: Arc<AtomicBool>) -> Self {
        Self {
            output_scale,
            dirty,
            ..Self::default()
        }
    }

    /// 当前应采用的缩放比。分数协议优先，其次整数回退。
    pub fn factor(&self) -> f32 {
        if let Some(scale) = self.fractional_preferred.lock().ok().and_then(|g| *g) {
            if scale > 0 {
                return (scale as f32 / 120.0).clamp(MIN_SCALE, MAX_SCALE);
            }
        }
        let preferred = self
            .preferred_buffer_scale
            .lock()
            .map(|g| *g)
            .unwrap_or(None);
        let fallback = match preferred {
            Some(scale) if scale > 0 => scale,
            _ => self.output_scale.lock().map(|g| *g).unwrap_or(1),
        };
        fallback.max(1).min(MAX_SCALE as i32) as f32
    }

    fn set_fractional_preferred(&self, scale: u32) {
        if scale == 0 {
            return;
        }
        let changed = {
            let mut guard = self
                .fractional_preferred
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let changed = *guard != Some(scale);
            *guard = Some(scale);
            changed
        };
        if changed {
            self.dirty.store(true, Ordering::Release);
            debug!(
                "Surface preferred fractional scale: {scale}/120 = {:.3}",
                scale as f32 / 120.0
            );
        }
    }

    fn set_preferred_buffer_scale(&self, scale: i32) {
        if scale <= 0 {
            return;
        }
        let changed = {
            let mut guard = self
                .preferred_buffer_scale
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let changed = *guard != Some(scale);
            *guard = Some(scale);
            changed
        };
        if changed {
            self.dirty.store(true, Ordering::Release);
            debug!("Surface preferred buffer scale: {scale}");
        }
    }
}

/// 每个连接共享的缩放协议对象与标志。
#[derive(Clone)]
pub struct ScaleContext {
    fractional_manager: Option<WpFractionalScaleManagerV1>,
    viewporter: Option<WpViewporter>,
    output_scale: Arc<Mutex<i32>>,
    dirty: Arc<AtomicBool>,
}

impl ScaleContext {
    pub fn new(
        fractional_manager: Option<WpFractionalScaleManagerV1>,
        viewporter: Option<WpViewporter>,
        output_scale: Arc<Mutex<i32>>,
        dirty: Arc<AtomicBool>,
    ) -> Self {
        Self {
            fractional_manager,
            viewporter,
            output_scale,
            dirty,
        }
    }

    pub fn new_surface_scale(&self) -> SurfaceScale {
        SurfaceScale::new(self.output_scale.clone(), self.dirty.clone())
    }

    /// 为新 surface 挂上 viewporter / 分数缩放对象。
    ///
    /// 返回对象必须保持存活（drop 会让合成器侧对象悬空/不再收事件）。
    pub fn attach<D>(
        &self,
        surface: &WlSurface,
        qh: &QueueHandle<D>,
        scale: &SurfaceScale,
    ) -> (Option<WpViewport>, Option<WpFractionalScaleV1>)
    where
        D: Dispatch<WpViewport, SurfaceScale>
            + Dispatch<WpFractionalScaleV1, SurfaceScale>
            + Send
            + Sync
            + 'static,
    {
        let viewport = self
            .viewporter
            .as_ref()
            .map(|vp| vp.get_viewport(surface, qh, scale.clone()));
        let fractional = if viewport.is_some() {
            self.fractional_manager
                .as_ref()
                .map(|m| m.get_fractional_scale(surface, qh, scale.clone()))
        } else {
            None
        };
        (viewport, fractional)
    }
}

pub use xime_ui::scaled_dimension;

/// 没有 viewporter 时交给 `wl_surface.set_buffer_scale` 的整数倍率。
pub fn integer_buffer_scale(scale: f32) -> i32 {
    scale.round().max(1.0) as i32
}

// ── 协议对象事件分发（v1 / v2 共用同一套处理）────────────────────────────

fn handle_wl_surface_event(event: wl_surface::Event, data: &SurfaceScale) {
    match event {
        wl_surface::Event::PreferredBufferScale { factor } => {
            data.set_preferred_buffer_scale(factor);
        }
        wl_surface::Event::Enter { output } => {
            debug!("Surface enter output {:?}", output.id());
        }
        wl_surface::Event::Leave { output } => {
            debug!("Surface leave output {:?}", output.id());
        }
        _ => {}
    }
}

fn handle_fractional_event(event: wp_fractional_scale_v1::Event, data: &SurfaceScale) {
    if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
        data.set_fractional_preferred(scale);
    }
}

macro_rules! impl_scale_dispatch {
    ($state:ty) => {
        impl Dispatch<WlSurface, SurfaceScale> for $state {
            fn event(
                _state: &mut Self,
                _proxy: &WlSurface,
                event: <WlSurface as Proxy>::Event,
                data: &SurfaceScale,
                _conn: &wayland_client::Connection,
                _qhandle: &QueueHandle<Self>,
            ) {
                handle_wl_surface_event(event, data);
            }
        }

        impl Dispatch<WpFractionalScaleV1, SurfaceScale> for $state {
            fn event(
                _state: &mut Self,
                _proxy: &WpFractionalScaleV1,
                event: <WpFractionalScaleV1 as Proxy>::Event,
                data: &SurfaceScale,
                _conn: &wayland_client::Connection,
                _qhandle: &QueueHandle<Self>,
            ) {
                handle_fractional_event(event, data);
            }
        }

        impl Dispatch<WpViewport, SurfaceScale> for $state {
            fn event(
                _state: &mut Self,
                _proxy: &WpViewport,
                _event: <WpViewport as Proxy>::Event,
                _data: &SurfaceScale,
                _conn: &wayland_client::Connection,
                _qhandle: &QueueHandle<Self>,
            ) {
            }
        }

        impl Dispatch<WpFractionalScaleManagerV1, $state> for $state {
            fn event(
                _state: &mut Self,
                _proxy: &WpFractionalScaleManagerV1,
                _event: <WpFractionalScaleManagerV1 as Proxy>::Event,
                _data: &$state,
                _conn: &wayland_client::Connection,
                _qhandle: &QueueHandle<Self>,
            ) {
            }
        }

        impl Dispatch<WpViewporter, $state> for $state {
            fn event(
                _state: &mut Self,
                _proxy: &WpViewporter,
                _event: <WpViewporter as Proxy>::Event,
                _data: &$state,
                _conn: &wayland_client::Connection,
                _qhandle: &QueueHandle<Self>,
            ) {
            }
        }
    };
}

impl_scale_dispatch!(InputMethodV1Data);
impl_scale_dispatch!(InputMethodData);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_scale_is_one() {
        let scale = SurfaceScale::default();
        assert_eq!(scale.factor(), 1.0);
        assert_eq!(scaled_dimension(320, scale.factor()), 320);
        assert_eq!(integer_buffer_scale(scale.factor()), 1);
    }

    #[test]
    fn fractional_preferred_scale_drives_factor() {
        let scale = SurfaceScale::default();
        scale.set_fractional_preferred(180); // 150%
        assert!((scale.factor() - 1.5).abs() < f32::EPSILON);
        assert!(scale.dirty.swap(false, Ordering::AcqRel), "首次变化应标脏");
        // 同值重复通告不再标脏
        scale.set_fractional_preferred(180);
        assert!(!scale.dirty.swap(false, Ordering::AcqRel));
        scale.set_fractional_preferred(150); // 125%
        assert!((scale.factor() - 1.25).abs() < f32::EPSILON);
        assert!(scale.dirty.swap(false, Ordering::AcqRel));
    }

    #[test]
    fn fractional_preferred_below_one_is_preserved() {
        let scale = SurfaceScale::default();
        scale.set_fractional_preferred(90); // 75%
        assert!((scale.factor() - 0.75).abs() < f32::EPSILON);
        assert_eq!(scaled_dimension(320, 0.75), 240);
        assert_eq!(scaled_dimension(36, 0.75), 27);
    }

    #[test]
    fn fractional_scale_overrides_integer_fallback() {
        let scale = SurfaceScale::default();
        scale.set_preferred_buffer_scale(2);
        assert_eq!(scale.factor(), 2.0);
        scale.set_fractional_preferred(180);
        assert!((scale.factor() - 1.5).abs() < f32::EPSILON);
    }

    #[test]
    fn output_scale_is_used_as_integer_fallback() {
        let output = Arc::new(Mutex::new(2));
        let scale = SurfaceScale::new(output, Arc::new(AtomicBool::new(false)));
        assert_eq!(scale.factor(), 2.0);
        // wl_surface.preferred_buffer_scale 到达后优先于 wl_output.scale
        scale.set_preferred_buffer_scale(1);
        assert_eq!(scale.factor(), 1.0);
        scale.set_preferred_buffer_scale(2);
        assert_eq!(scale.factor(), 2.0);
    }

    #[test]
    fn scaled_dimensions_round_up() {
        assert_eq!(scaled_dimension(320, 1.5), 480);
        assert_eq!(scaled_dimension(36, 1.5), 54);
        assert_eq!(scaled_dimension(14, 1.5), 21);
        assert_eq!(scaled_dimension(321, 1.25), 402); // 401.25 → 402
        assert_eq!(scaled_dimension(1, 0.1), 1);
    }
}
