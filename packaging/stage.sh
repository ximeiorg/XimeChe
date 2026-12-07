#!/bin/bash
# 统一安装布局：把已构建的产物铺到 <DESTDIR><PREFIX> 下。
#
# 用法:
#   packaging/stage.sh <DESTDIR> [PREFIX]
#
# 例子:
#   packaging/stage.sh /tmp/stage /usr     # 系统布局（rpm / Arch / 便携 tarball）
#
# 说明:
#   - .deb 仍由 cargo-deb 生成（见 crates/xime-pack/Cargo.toml 的 assets），
#     其余格式都走这个脚本。两份文件清单必须保持一致，改安装布局时请同时修改。
set -euo pipefail

DESTDIR="${1:?用法: stage.sh <DESTDIR> [PREFIX]}"
PREFIX="${2:-/usr}"
BINDIR="$PREFIX/bin"
DATADIR="$PREFIX/share"

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

# 产物目录：~/.cargo/config.toml 可能设了全局 build.target-dir，产物未必在
# <repo>/target 下。问 cargo 要真实路径，问不到才退回默认。
TARGET_DIR="$(cargo metadata --format-version 1 --no-deps \
    --manifest-path "$ROOT/Cargo.toml" 2>/dev/null \
    | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')"
[ -n "$TARGET_DIR" ] || TARGET_DIR="$ROOT/target"

die() {
    echo "error: $*" >&2
    exit 1
}

shopt -s nullglob

# ── 可执行文件 ────────────────────────────────────────────────────────────
for bin in xime-daemon xime-launcher xime-setup; do
    [ -x "$TARGET_DIR/release/$bin" ] || die "缺少 $TARGET_DIR/release/$bin（先运行 cargo build --release）"
    install -Dm755 "$TARGET_DIR/release/$bin" "$DESTDIR$BINDIR/$bin"
done

# ── 语音识别守护进程（可选）───────────────────────────────────────────────
# 它来自 libimedesktop（candle + cpal，编起来重），不在本仓库的 cargo build 里，
# 由 dev-install.sh / CI 单独构建后放到 target/release。存在就装，没有就跳过：
# rpm / Arch 配方目前还没接语音，不该因为缺这个文件就整个失败。
if [ -x "$TARGET_DIR/release/xime-speechd" ]; then
    install -Dm755 "$TARGET_DIR/release/xime-speechd" "$DESTDIR$BINDIR/xime-speechd"
else
    echo "warning: 没有 $TARGET_DIR/release/xime-speechd，本包不含语音识别" >&2
fi

# ── 默认配置 + Rime 方案数据 ──────────────────────────────────────────────
install -Dm644 resources/xime.yaml "$DESTDIR$DATADIR/xime/xime.yaml"

# 方案数据不再来自 git 子模块：scripts/rime-wubi.sh 按钉死版本从 GitHub Release
# 下载（sha256 校验、带缓存），解压后把 yaml / lua / opencc 部署到目标目录。
# 打包机离线时用 XIME_RIME_WUBI_ZIP=/path/to/rime-wubi-2.2.2-extra.zip。
"$ROOT/scripts/rime-wubi.sh" "$DESTDIR$DATADIR/xime/rime-data"

# ── 图标 ──────────────────────────────────────────────────────────────────
for size in 48x48 64x64 128x128 256x256 512x512; do
    icon="resources/icons/$size/apps/xime.png"
    [ -f "$icon" ] || die "缺少 $icon"
    install -Dm644 "$icon" "$DESTDIR$DATADIR/icons/hicolor/$size/apps/xime.png"
done

# ── DBus 服务 + 桌面入口（模板里的 @BINDIR@ 换成实际 bin 目录）────────────
render() { # <resources 下的相对路径，不含 .in> <相对于 PREFIX 的目标目录>
    local out="$DESTDIR$PREFIX/$2/$(basename "$1")"
    install -d "$(dirname "$out")"
    sed "s|@BINDIR@|$BINDIR|g" "resources/$1.in" >"$out"
    chmod 644 "$out"
}

render dbus/org.xime.Xime.service share/dbus-1/services
render applications/xime-launcher.desktop share/applications
render applications/xime-setup.desktop share/applications

# XDG autostart（非 KDE 桌面的唯一启动入口）。带 NotShowIn=KDE，Plasma 下不生效。
AUTOSTART_DIR="$DESTDIR/etc/xdg/autostart"
install -d "$AUTOSTART_DIR"
sed "s|@BINDIR@|$BINDIR|g" resources/applications/xime-daemon.desktop.in \
    >"$AUTOSTART_DIR/xime-daemon.desktop"
chmod 644 "$AUTOSTART_DIR/xime-daemon.desktop"

echo "staged $(find "$DESTDIR" -type f | wc -l) files into $DESTDIR ($PREFIX)"
