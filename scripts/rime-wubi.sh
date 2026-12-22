#!/bin/bash
# 下载并部署 rime-wubi 方案数据（不再是 git 子模块）。
#
# 数据（五笔/拼音方案、词库、lua、opencc）原先以 git 子模块挂在 `rime-wubi/`。
# 子模块的问题：GitHub 自动生成的源码包不包含它、每个构建机都要 clone 上游历史、
# 版本跟的是 commit 而不是发布物。现在改为**钉版本 + sha256** 的 GitHub Release
# 包（`2.2.2-extra`，extra = 带 pinyin_simp 增强词库），安装/打包时下载并校验。
#
# 用法：
#   scripts/rime-wubi.sh <目标目录>
#
# 目标目录里会得到：`*.yaml`（含 `*.dict.yaml`）、`lua/`、`opencc/`、`LICENSE`。
# 该目录是本项目的**只读方案数据**目录（不含用户数据），脚本会先清掉旧版本的
# 同类文件再写入。
#
# 例：
#   scripts/rime-wubi.sh ~/.local/share/xime/rime-data   # dev-install.sh
#   scripts/rime-wubi.sh /usr/share/xime/rime-data       # install.sh（root）
#   scripts/rime-wubi.sh rime-wubi                       # 打包前物化到源码树
#
# 环境变量：
#   XIME_RIME_WUBI_VERSION  版本，默认 2.2.2。换版本必须同时给 SHA256。
#   XIME_RIME_WUBI_SHA256   zip 的 sha256（默认钉死下面的值）。
#   XIME_RIME_WUBI_ZIP      已下载的 zip（离线/打包机；仍会校验 sha256）。
#   XIME_RIME_WUBI_CACHE    缓存目录，默认 ${XDG_CACHE_HOME:-$HOME/.cache}/xime。
#   XIME_RIME_WUBI_URL      覆盖下载地址（镜像）；默认 GitHub Release。
#
# 依赖：curl 或 wget；解压需要 unzip / bsdtar（libarchive）/ python3 之一；
# 校验需要 sha256sum 或 shasum。

set -euo pipefail

DEFAULT_VERSION="2.2.2"
# 与 release 附带的 rime-wubi-2.2.2-extra.zip.sha256 一致。
DEFAULT_SHA256="481c8f4b945afd9810c3d57ea1277a142ce4839efc339a2aa95fbb6fc269615a"

die() { echo "错误: $*" >&2; exit 1; }
say() { echo "  $*"; }

sha256_of() { # <file>
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{print $1}'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" | awk '{print $1}'
    else
        die "需要 sha256sum 或 shasum 校验方案包"
    fi
}

download() { # <url> <dest>
    local url=$1 dest=$2 tmp
    tmp="${dest}.part.$$"
    mkdir -p "$(dirname "$dest")"
    rm -f "$tmp"
    if command -v curl >/dev/null 2>&1; then
        # 交互式给进度条，CI 日志里只留错误（否则一整行 # 噪声）。
        # 注意必须拆成独立参数：`"--silent --show-error"` 作为单个 argv
        # 会被 curl 当成一个未知长选项。
        local curl_args=(-fL --retry 3 --connect-timeout 15)
        if [ -t 2 ]; then
            curl_args+=(--progress-bar)
        else
            curl_args+=(--silent --show-error)
        fi
        curl "${curl_args[@]}" -o "$tmp" "$url" ||
            { rm -f "$tmp"; die "下载失败：$url"; }
    elif command -v wget >/dev/null 2>&1; then
        wget -O "$tmp" "$url" || { rm -f "$tmp"; die "下载失败：$url"; }
    else
        die "需要 curl 或 wget 下载方案包（离线时用 XIME_RIME_WUBI_ZIP 指定本地 zip）"
    fi
    mv -f "$tmp" "$dest"
}

extract_zip() { # <zip> <dir>
    local zip=$1 dir=$2
    mkdir -p "$dir"
    if command -v unzip >/dev/null 2>&1; then
        unzip -q -o "$zip" -d "$dir"
    elif command -v bsdtar >/dev/null 2>&1; then
        bsdtar -xf "$zip" -C "$dir"
    elif command -v python3 >/dev/null 2>&1; then
        python3 -c 'import sys, zipfile; zipfile.ZipFile(sys.argv[1]).extractall(sys.argv[2])' \
            "$zip" "$dir"
    else
        die "解压 ${zip} 需要 unzip / bsdtar（libarchive）/ python3 之一"
    fi
}

main() {
    [ $# -eq 1 ] || die "用法: $0 <目标目录>"
    local dest=$1
    local version="${XIME_RIME_WUBI_VERSION:-$DEFAULT_VERSION}"
    local want_sha=""

    if [ -n "${XIME_RIME_WUBI_SHA256:-}" ]; then
        want_sha="${XIME_RIME_WUBI_SHA256}"
    else
        [ "$version" = "$DEFAULT_VERSION" ] ||
            die "换了版本（${version}）就必须同时设置 XIME_RIME_WUBI_SHA256"
        want_sha="$DEFAULT_SHA256"
    fi

    # ── 1. 取到 zip（本地直给 / 缓存 / 下载）─────────────────────────────
    local zip="${XIME_RIME_WUBI_ZIP:-}"
    if [ -z "$zip" ]; then
        local cache="${XIME_RIME_WUBI_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/xime}"
        zip="${cache}/rime-wubi-${version}-extra.zip"
        if [ -f "$zip" ] && [ "$(sha256_of "$zip")" = "$want_sha" ]; then
            say "使用缓存 ${zip}"
        else
            # 缓存损坏就当没有：删掉重下，避免一直卡在坏文件上。
            rm -f "$zip"
            local url="${XIME_RIME_WUBI_URL:-https://github.com/kingzcheung/rime-wubi/releases/download/${version}/rime-wubi-${version}-extra.zip}"
            say "下载 rime-wubi ${version}（extra）…"
            download "$url" "$zip"
        fi
    fi
    [ -f "$zip" ] || die "找不到方案包：${zip}"

    local got
    got=$(sha256_of "$zip")
    [ "$got" = "$want_sha" ] ||
        die "sha256 不符：期望 ${want_sha}，实际 ${got}
  文件：${zip}
  可删除缓存重试，或用 XIME_RIME_WUBI_ZIP=... 指定另一份包。"

    # ── 2. 解压到临时目录 ────────────────────────────────────────────────
    local tmp
    tmp=$(mktemp -d)
    # trap 在函数返回后才执行，那时局部变量 tmp 已经不在作用域（set -u 会报
    # unbound）：这里立刻把路径展开进命令里。
    trap "rm -rf '${tmp}'" EXIT
    extract_zip "$zip" "$tmp"

    # Release 包解压后是单层目录 rime-wubi-<ver>/；也兼容直接以文件为根。
    local root=$tmp
    if [ "$(find "$tmp" -mindepth 1 -maxdepth 1 -type d | wc -l)" -eq 1 ] &&
        [ "$(find "$tmp" -mindepth 1 -maxdepth 1 -type f | wc -l)" -eq 0 ]; then
        root=$(find "$tmp" -mindepth 1 -maxdepth 1 -type d)
    fi

    shopt -s nullglob
    local yamls=("$root"/*.yaml)
    [ ${#yamls[@]} -gt 0 ] || die "方案包结构不对：${root} 下没有 *.yaml"
    [ -d "$root/lua" ] || die "方案包结构不对：${root} 下缺 lua/"

    # ── 3. 部署（先清旧版本留下的同类文件）──────────────────────────────
    install -d "$dest"
    rm -rf "$dest/lua" "$dest/opencc"
    rm -f "$dest/LICENSE"
    local old=("$dest"/*.yaml)
    if [ ${#old[@]} -gt 0 ]; then
        rm -f "${old[@]}"
    fi

    install -m644 "${yamls[@]}" "$dest/"

    install -d "$dest/lua"
    local luas=("$root"/lua/*.lua)
    if [ ${#luas[@]} -gt 0 ]; then
        install -m644 "${luas[@]}" "$dest/lua/"
    fi

    local ocd=("$root"/opencc/*)
    if [ ${#ocd[@]} -gt 0 ]; then
        install -d "$dest/opencc"
        install -m644 "${ocd[@]}" "$dest/opencc/"
    fi

    if [ -f "$root/LICENSE" ]; then
        install -m644 "$root/LICENSE" "$dest/LICENSE"
    fi

    say "已部署 rime-wubi ${version}（extra）→ ${dest}"
    say "  yaml ${#yamls[@]} 个，lua ${#luas[@]} 个，opencc ${#ocd[@]} 个"
}

main "$@"
