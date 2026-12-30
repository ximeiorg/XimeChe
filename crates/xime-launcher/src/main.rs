use nix::unistd::dup;
use std::env;
use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd};
use tracing::{debug, error, warn};
use tracing_subscriber::EnvFilter;
use zbus::zvariant::Fd;
use zbus::Connection;

const XIME_DBUS_NAME: &str = "org.xime.Xime";
const XIME_DBUS_PATH: &str = "/org/xime/Xime";
const XIME_DBUS_IFACE: &str = "org.xime.Xime.Controller";

/// KWin 模式：KWin 通过 WAYLAND_SOCKET 传入已连接的 Wayland socket fd。
const XIME_DBUS_METHOD_FD: &str = "OpenWaylandSocket";

/// COSMIC / 通用 Wayland v2 模式：daemon 自己连接 $WAYLAND_DISPLAY。
const XIME_DBUS_METHOD_ENV: &str = "OpenWaylandEnv";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("No WAYLAND_SOCKET environment variable")]
    NoWaylandSocket,

    #[error("No WAYLAND_DISPLAY environment variable")]
    NoWaylandDisplay,

    #[error("Failed to parse WAYLAND_SOCKET: {0}")]
    ParseError(#[from] std::num::ParseIntError),

    #[error("DBus error: {0}")]
    DBus(#[from] zbus::Error),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LaunchMode {
    /// KWin VirtualKeyboard 机制：WAYLAND_SOCKET fd -> daemon。
    KwinFd,

    /// COSMIC / 通用 Wayland 合成器：daemon 自己 connect_to_env()。
    WaylandEnv,
}

fn env_contains(key: &str, needle: &str) -> bool {
    env::var(key)
        .unwrap_or_default()
        .to_ascii_lowercase()
        .contains(needle)
}

fn is_wayland_session() -> bool {
    env::var("XDG_SESSION_TYPE")
        .unwrap_or_default()
        .eq_ignore_ascii_case("wayland")
}

fn forced_cosmic_mode() -> bool {
    env::var("XIME_BACKEND")
        .map(|v| {
            matches!(
                v.to_ascii_lowercase().as_str(),
                "cosmic" | "generic" | "wayland-env" | "v2"
            )
        })
        .unwrap_or(false)
}

fn detect_mode() -> Option<LaunchMode> {
    // 显式指定 XIME_BACKEND=cosmic 时，强制走通用 Wayland v2 模式。
    // 方便在 COSMIC、Sway、Hyprland 等环境调试。
    if forced_cosmic_mode() {
        return Some(LaunchMode::WaylandEnv);
    }

    // KWin 通过 VirtualKeyboard 机制注入 WAYLAND_SOCKET fd。
    // 只要这个变量存在，就优先保持原来的 KWin 行为。
    if env::var("WAYLAND_SOCKET").is_ok() {
        return Some(LaunchMode::KwinFd);
    }

    // COSMIC 环境没有 KWin 的 WAYLAND_SOCKET fd 注入。
    if env_contains("XDG_CURRENT_DESKTOP", "cosmic") {
        return Some(LaunchMode::WaylandEnv);
    }

    // KDE 下没有 WAYLAND_SOCKET 说明不是由 KWin VirtualKeyboard 拉起的，
    // 保持原行为：安静退出，避免被误当成输入法入口常驻。
    if env_contains("XDG_CURRENT_DESKTOP", "kde") {
        return None;
    }

    // 其他 Wayland 会话也尝试使用通用 v2 模式。
    // 如果合成器不支持 zwp_input_method_v2，daemon 侧会明确报错。
    if is_wayland_session() {
        return Some(LaunchMode::WaylandEnv);
    }

    None
}

fn get_wayland_socket_fd() -> Result<OwnedFd, Error> {
    let socket_env = env::var("WAYLAND_SOCKET").map_err(|_| Error::NoWaylandSocket)?;
    let fd: i32 = socket_env.parse()?;
    let owned_fd = unsafe { OwnedFd::from_raw_fd(fd) };
    Ok(owned_fd)
}

async fn ensure_daemon_started(connection: &Connection) -> Result<(), Error> {
    debug!("Activating daemon via DBus");

    let _ = connection
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "StartServiceByName",
            &(XIME_DBUS_NAME, 0u32),
        )
        .await?;

    Ok(())
}

async fn connect_to_daemon_with_fd(connection: &Connection, fd: OwnedFd) -> Result<(), Error> {
    let display_name = env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-0".to_string());

    debug!("Duplicating fd {} for DBus transfer", fd.as_raw_fd());

    let dup_fd =
        dup(fd.as_raw_fd()).map_err(|e| Error::Io(std::io::Error::from_raw_os_error(e as i32)))?;
    let owned_dup = unsafe { OwnedFd::from_raw_fd(dup_fd) };

    ensure_daemon_started(connection).await?;

    let proxy =
        zbus::Proxy::new(connection, XIME_DBUS_NAME, XIME_DBUS_PATH, XIME_DBUS_IFACE).await?;

    debug!(
        "Launcher calling {} with fd and display={:?}",
        XIME_DBUS_METHOD_FD, &display_name
    );

    let fd_for_dbus = Fd::from(&owned_dup);
    proxy
        .call_method(XIME_DBUS_METHOD_FD, &(fd_for_dbus, &display_name))
        .await?;

    debug!("OpenWaylandSocket succeeded");
    Ok(())
}

async fn connect_to_daemon_with_env(connection: &Connection) -> Result<(), Error> {
    let display_name = env::var("WAYLAND_DISPLAY").map_err(|_| Error::NoWaylandDisplay)?;

    ensure_daemon_started(connection).await?;

    let proxy =
        zbus::Proxy::new(connection, XIME_DBUS_NAME, XIME_DBUS_PATH, XIME_DBUS_IFACE).await?;

    debug!(
        "Launcher calling {} with display={:?}",
        XIME_DBUS_METHOD_ENV, display_name
    );

    proxy
        .call_method(XIME_DBUS_METHOD_ENV, &(display_name,))
        .await?;

    debug!("OpenWaylandEnv succeeded");
    Ok(())
}

/// daemon 失联看门狗：org.xime.Xime 从会话总线消失（daemon 崩溃/被杀）
/// 连续 3 个周期（约 9 秒）后，用 SIGKILL 结束 launcher 自身。
///
/// 注意：这是 **KWin 专用逻辑**。
/// KWin 只在 IM 客户端 QProcess::CrashExit 时重拉 launcher，
/// 干净退出的滞留 launcher 会让 KWin 永远不重拉。
///
/// COSMIC 不走 KWin VirtualKeyboard/QProcess 机制，
/// 所以 COSMIC 模式不启用这个 watchdog，而是由 daemon 自身或 systemd user service 负责保活。
async fn watch_daemon(connection: Connection) {
    use nix::sys::signal::{self, Signal};
    use nix::unistd::getpid;
    use zbus::fdo::DBusProxy;

    let Ok(proxy) = DBusProxy::new(&connection).await else {
        warn!("Watchdog: DBus proxy unavailable, daemon watchdog disabled");
        return;
    };

    let mut misses: u32 = 0;
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        let name = zbus::names::BusName::from_static_str(XIME_DBUS_NAME)
            .expect("valid well-known bus name");
        match proxy.name_has_owner(name).await {
            Ok(true) => misses = 0,
            Ok(false) => {
                misses += 1;
                warn!(
                    "Watchdog: {} not on bus (miss {}/3)",
                    XIME_DBUS_NAME, misses
                );
                if misses >= 3 {
                    error!("Watchdog: daemon gone, killing launcher so KWin respawns the chain");
                    let _ = signal::kill(getpid(), Signal::SIGKILL);
                    // SIGKILL 不可捕获，正常到不了这里
                    std::process::exit(1);
                }
            }
            Err(e) => {
                // 总线抖动不计数，避免误杀
                debug!("Watchdog: name_has_owner failed: {}", e);
            }
        }
    }
}

fn main() {
    #[cfg(debug_assertions)]
    let default_level = tracing::Level::DEBUG;
    #[cfg(not(debug_assertions))]
    let default_level = tracing::Level::INFO;

    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env().add_directive(default_level.into()))
        .with_writer(std::io::stderr)
        .init();

    if env::args().any(|arg| arg == "--reopen") {
        debug!("Launcher started with --reopen flag");
    }

    let Some(mode) = detect_mode() else {
        warn!("No WAYLAND_SOCKET and not a COSMIC/generic Wayland session, launcher exiting");
        std::process::exit(0);
    };

    debug!("Launcher mode: {:?}", mode);

    let rt = tokio::runtime::Runtime::new().expect("Failed to create tokio runtime");

    match mode {
        LaunchMode::KwinFd => {
            rt.block_on(async {
                let connection = match Connection::session().await {
                    Ok(c) => c,
                    Err(e) => {
                        error!("Failed to connect to session bus: {}", e);
                        std::process::exit(1);
                    }
                };

                let fd = match get_wayland_socket_fd() {
                    Ok(fd) => fd,
                    Err(e) => {
                        error!("{}", e);
                        std::process::exit(1);
                    }
                };

                if let Err(e) = connect_to_daemon_with_fd(&connection, fd).await {
                    error!("{}", e);
                    std::process::exit(1);
                }

                // KWin 专用看门狗
                tokio::spawn(watch_daemon(connection));

                debug!("KWin launcher keeping process alive");
                loop {
                    tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                }
            });
        }

        LaunchMode::WaylandEnv => {
            rt.block_on(async {
                let connection = match Connection::session().await {
                    Ok(c) => c,
                    Err(e) => {
                        error!("Failed to connect to session bus: {}", e);
                        std::process::exit(1);
                    }
                };

                if let Err(e) = connect_to_daemon_with_env(&connection).await {
                    error!("{}", e);
                    error!(
                        "COSMIC/generic Wayland launcher requires daemon DBus method {}.{}:{}",
                        XIME_DBUS_IFACE, XIME_DBUS_PATH, XIME_DBUS_METHOD_ENV
                    );
                    std::process::exit(1);
                }

                debug!("COSMIC/generic Wayland launcher handed off to daemon, exiting");
            });
        }
    }
}
