# XimeChe（曦码·澈输入法）

一个用 Rust 实现的 Linux 输入法，不依赖 ibus 和 fcitx，直接对接 Wayland 实现。 

** 当前输入法不是 ibus 和 fcitx 的插件，而是一个独立的输入法程序。也就是说，xime 和 ibus 和 fcitx 没有任何关系。 **

> 目前还在开发中。。。很多功能暂时未实现, 当前功能只满足我的个人需求。。。
>
> 注意： 当前输入法只支持 wayland 应用。KDE（KWin）走 VirtualKeyboard fd 机制；
> COSMIC / LXQt (labwc) 等走 XDG autostart，daemon 直连 `$WAYLAND_DISPLAY`。
> 因此你在登录KDE桌面时，需要选择 wayland 模式登录。
> 当前项目的代码实现只是符合了我自己的使用习惯。


> **另外，主力验证过的环境是 KDE（KWin，v1 fd）与 COSMIC（v2 直连），LXQt/labwc
> 也已实锤。GNOME、sway 等其他 Wayland 合成器只要挂出 `zwp_input_method_manager_v2`
> 就能走同一条直连路径（尚未逐一实测）。遇到问题欢迎贡献代码。**


## 特性

- 基于 Wayland `zwp_input_method_v1`（KWin fd）与 `zwp_input_method_v2`（COSMIC
  等直连）双协议实现，按合成器挂出的 global 自动选择后端
- 双引擎：默认 C++ **librime**，可切纯 Rust **libxime**（编译期 feature，二选一）
- 自绘候选窗 UI，纯 Rust 渲染
- 系统托盘 + 独立设置界面（Iced），支持动态切换输入方案
- 仅使用 `rime-wubi` 方案（安装时从 release 下载，不混入系统 librime-data 内置方案）

## 效果预览

候选窗（五笔码表提示 + 主题高亮）：

<p align="center">
  <img src="docs/candidate.png" width="760" alt="候选窗">
</p>

设置界面：

<p align="center">
  <img src="docs/setup.png" width="860" alt="设置界面">
</p>

## 架构

采用 **daemon + launcher** 分离架构，符合 KDE VirtualKeyboard 规范；COSMIC 等
没有 fd 注入机制的合成器，则由 daemon 直连 `$WAYLAND_DISPLAY`（standalone），
或由 launcher 经 `OpenWaylandEnv` 把显示名交给 daemon 自行连接：

```
xime-wayland/
├── crates/
│   ├── xime-wayland/     # Wayland 协议层 (zwp_input_method_v1)
│   ├── xime-xkb/         # 键码转换层 (xkbcommon)
│   ├── xime-ui/          # 候选窗渲染 (tiny-skia + cosmic-text)
│   ├── xime-tray/        # 系统托盘 (StatusNotifierItem + DBusMenu)
│   ├── xime-daemon/      # 守护进程（DBus 服务 + Rime + Wayland）
│   ├── xime-launcher/    # 入口：KWin 传 WAYLAND_SOCKET fd；通用 Wayland 会话经 OpenWaylandEnv 交接
│   ├── xime-setup/       # 设置界面薄壳二进制（Iced，依赖 libimedesktop）
│   └── xime-pack/        # Debian 打包配置
├── resources/
│   ├── dbus/             # DBus 服务文件
│   ├── applications/     # 桌面入口文件（xime-launcher / xime-setup / xime-daemon autostart）
│   └── icons/            # 多尺寸 PNG 应用图标
├── scripts/              # 构建/安装辅助（rime-wubi 方案数据下载等）
└── dev-install.sh        # 开发安装脚本
```

共享基础设施来自 [libimedesktop](https://github.com/ximeiorg/libimedesktop)（git 依赖，本地开发时通过 `.cargo/config.toml` patch）：

- `xime-rime` — 引擎统一门面：`librime` / `libxime` 两套后端，同一个 `RimeEngine`
- `librime-sys2` / `librime` — C++ librime FFI 绑定与安全封装（仅 librime 后端）
- `xime-config` — 配置模型与 Rime 部署（Rime 数据目录由应用注入）
- `xime-setup-lib` — 设置界面组件（Iced）

纯 Rust 引擎 [libxime](https://github.com/ximeiorg/libxime) 由 `xime-rime`
以固定 rev 的 git 依赖引入；本地开发时同样用 `.cargo/config.toml` patch 到
`../libxime`。

数据流：

```
KDE (KWin)：KWin → WAYLAND_SOCKET fd → launcher → DBus(OpenWaylandSocket) → daemon →
            Wayland 连接 → 按键事件 → Rime → 候选词 → 提交文本

COSMIC 等：XDG autostart → daemon → 直连 $WAYLAND_DISPLAY (zwp_input_method_manager_v2) →
            按键事件 → Rime → 候选词 → 提交文本
```

## 依赖

### 系统依赖

Debian/Ubuntu 包名（括注 Fedora/openSUSE 等价物），每行给出 crate 链——2026-12 在
Debian 13 真机逐一验证过，链记下来，下次源码构建不用一个一个报错去重新发现：

| Debian/Ubuntu | Fedora/openSUSE | crate 链 | 阶段 |
|---|---|---|---|
| `librime-dev` | `librime-devel` | librime-sys2 → pkg-config `librime`；仅默认引擎后端需要（libxime 版不要） | 构建+链接 |
| `libxkbcommon-dev` | `libxkbcommon-devel` | xkbcommon → keysym 转换 | 构建+链接 |
| `libdbus-1-dev` | `dbus-devel` | libdbus-sys ← dbus ← dbus-secret-service ← keyring（xime-plugin 配置主密钥） | 构建+链接 |
| `libclang-dev` | `clang-libs` | clang-sys/bindgen ← libquickjs-ng-sys（QuickJS FFI 绑定） | 构建 |
| `clang` | `clang` | libquickjs-ng-sys 的 build.rs 在非 NDK 桌面构建时钉死 `clang` 二进制编 C 源码；绕行：`TARGET_CC=gcc` | 构建 |
| `libasound2-dev` | `alsa-devel` | alsa-sys ← alsa ← cpal ← xime-speech-service ← xime-speechd（麦克风录音） | 构建（speechd） |
| `libwayland-dev` | `wayland-devel` | wayland-sys 默认 dlopen（daemon 的 ldd 里没有 wayland），运行期解析 `libwayland-client.so.0`；dev 包只是保险 | 可选 |
| `curl` 或 `wget`、`unzip`/`bsdtar`/`python3` | 同左 | 安装脚本下载、解压 rime-wubi 方案包 | 安装 |

**不需要系统包的（crate 自带/vendored）**：sqlite3（rusqlite bundled，xime-config 的
xime.db 用）、zstd（zip ← xime-plugin）、bz2（bzip2 ← xime-daemon）、QuickJS C 源码、
sherpa-onnx/onnxruntime（speechd 随包自带，见 packaging/README）。

构建后 daemon 动态链接的系统库只有 `libxkbcommon.so.0` 与 `libdbus-1.so.3` 两个，
其余静态或 dlopen。运行库清单（deb Depends / rpm Requires）见
[packaging/README.md](packaging/README.md)。

五笔方案数据来自上游 `kingzcheung/rime-wubi` 的 **2.2.2-extra** release 包，安装
脚本会下载、校验 sha256 并部署到共享数据目录（`~/.local/share/xime/rime-data` 或
`/usr/share/xime/rime-data`），daemon 首次启动再把它复制到 `~/.config/xime/rime/`。
离线安装可先手动下载 `rime-wubi-2.2.2-extra.zip`，再设 `XIME_RIME_WUBI_ZIP=/path/to/zip`。
理论上，也支持其他方案。

## 安装

### 从 Debian 包安装

```bash
# 四个包二选一维度：引擎（librime / libxime）× 语音后端（CPU / CUDA）
sudo apt install ./xime_*_amd64.deb               # librime + CPU
sudo apt install ./xime-cuda_*_amd64.deb          # librime + CUDA
sudo apt install ./xime-libxime_*_amd64.deb       # 纯 Rust 引擎 + CPU
sudo apt install ./xime-libxime-cuda_*_amd64.deb  # 纯 Rust 引擎 + CUDA
```

四个包的文件清单完全一样，只差引擎与语音识别守护进程 `xime-speechd` 的后端，
所以互相冲突——装一个即可。`libxime` 版不链接 C++ librime，Depends 里也没有
`librime1`。CUDA 版需要 NVIDIA 驱动 + CUDA 12 运行时（`libcudart.so.12` 等），
细节见 [packaging/README.md](packaging/README.md)。

deb / rpm / Arch / 便携包都**内置**了 rime-wubi 方案数据（打包时下载并打进包），
安装时不需要联网；只有从源码用 `install.sh` / `dev-install.sh` 安装时才会下载。

安装后重新登录桌面（KDE Plasma / COSMIC）。

### 开发安装

构建依赖（Debian/Ubuntu，配系统 librime-dev；各包用途见上面依赖表）：

```bash
sudo apt install -y \
  build-essential cmake pkg-config \
  librime-dev libxkbcommon-dev libdbus-1-dev \
  libclang-dev clang libasound2-dev libwayland-dev libx11-dev
```

从源码构建 librime（dist/子模块）时，另加 librime 自己的构建依赖：

```bash
sudo apt install -y \
  libboost-dev libboost-regex-dev libboost-filesystem-dev \
  libboost-locale-dev libboost-program-options-dev \
  libgoogle-glog-dev libgflags-dev \
  libyaml-cpp-dev libleveldb-dev libmarisa-dev libopencc-dev
```

```bash
./dev-install.sh
```

安装后注销重登：KDE Plasma 走 KWin VirtualKeyboard 机制（launcher 收 fd 递给
daemon）；LXQt (labwc) / GNOME / COSMIC / sway 等走 XDG autostart，daemon 直连
`$WAYLAND_DISPLAY` 绑 `zwp_input_method_manager_v2`。

## 配置

所有 Rime 数据统一放在 `~/.config/xime/rime/` 单目录：

- rime-wubi 方案源文件（`*.schema.yaml`、`*.dict.yaml`、`default.yaml`、`lua/`、
  `opencc/`；来自安装时下载的 release 包）
- librime 部署产物（`build/`）
- 用户词典与 `default.custom.yaml`

首次运行会自动创建配置目录和默认配置。系统安装时，daemon 首次启动会把 `/usr/share/xime/rime-data` 中的方案种子复制到用户目录。

### 设置界面

托盘菜单点击"设置..."打开设置界面（Iced），功能包括：
- 输入方案选择和详细配置（实时切换，经 DBus `SelectSchema` 通知 daemon）
- 外观设置（字体大小、候选词数量、主题色等）
- 词库管理、方案市场
- 关于信息

## 构建

默认后端（librime）：

```bash
cargo build --release -p xime-daemon -p xime-launcher -p xime-setup
```

纯 Rust 后端（libxime，不链接 librime）：

```bash
cargo build --release --no-default-features --features libxime \
  -p xime-daemon -p xime-launcher -p xime-setup
```

> `xime-daemon` 与 `xime-setup` 必须用**同一个**引擎 feature 构建：两者
> 读写同一份 `~/.config/xime/rime`，后端混用时部署产物（`.table.bin` 等）
> 格式不同。打包脚本与 `dev-install.sh` 已经按同一引擎成对构建。

`dev-install.sh` 用环境变量选择：

```bash
XIME_ENGINE=libxime ./dev-install.sh
```

> `ximeiorg/libxime` 目前是私有仓。本机开发用 `.cargo/config.toml` patch 到
> `../libxime`；CI / 打包机要么把它设为 public，要么在仓库 secrets 里配置
> `LIBXIME_TOKEN`（对 libxime 有读权限的 PAT），workflow 会自动配置 git 的
> URL 重写。

### 构建 Debian 包

```bash
./packaging/build-deb.sh              # 默认 librime 的 CPU + CUDA
./packaging/build-deb.sh all          # 四个变体
./packaging/build-deb.sh cpu          # librime + CPU
./packaging/build-deb.sh cuda         # librime + CUDA
./packaging/build-deb.sh libxime      # libxime + CPU
./packaging/build-deb.sh libxime-cuda # libxime + CUDA
```

等价的展开步骤（自己控制每一步时用）：

```bash
# 先把语音守护进程编好放进 target/release（见 packaging/README.md）
cargo install cargo-deb
cargo deb -p xime                     # → xime_<ver>_amd64.deb
cargo deb -p xime --variant cuda      # → xime-cuda_<ver>_amd64.deb
cargo deb -p xime --variant libxime   # → xime-libxime_<ver>_amd64.deb
cargo deb -p xime --variant libxime-cuda
```

不想本地编的话，在 Actions 里手动跑一次 Release workflow（不用打 tag），
跑完从那次运行的 Artifacts 里下四个 deb、两个便携包（librime / libxime）
以及两种引擎的 rpm / Arch 包。

## 运行

- **KDE Plasma (KWin)**：VirtualKeyboard 机制自动启动（KWin 拉起 launcher，fd 经
  `OpenWaylandSocket` 递给 daemon）。
- **COSMIC / LXQt (labwc) 等**：XDG autostart 拉起 daemon，直连 `$WAYLAND_DISPLAY`
  绑 `zwp_input_method_manager_v2`，无需 launcher。
- 调试：`XIME_BACKEND=cosmic xime-launcher` 强制走 WaylandEnv 模式（launcher 把
  `$WAYLAND_DISPLAY` 经 `OpenWaylandEnv` 交给 daemon 自行连接）。

### TODO

1. [x] xime-setup 完成 Rime 配置界面（Iced）
2. [x] 智能联想功能
3. [ ] 词条管理（编辑）
4. [ ] 跨平台剪切板


## FAQ

### Q: 为什么 VSCode 无法输入中文？

A: VSCode 需要以 Wayland 模式启动。官方网站下载的 VSCode 可以正常使用，但 Snap Store 版本不支持。

### Q: 如何切换中英文？

A: 点击托盘图标，或使用右键菜单"切换中英文"。支持 Shift 键切换（Shift_L 内联输入，Shift_R 提交文本）。

### Q: 如何添加新的输入方案？

A: 将方案文件复制到 `~/.config/xime/rime/`，然后在设置界面选择。

### Q: 为什么候选词数量是 20 而不是我配置的 5？

A: rime 中 schema 文件自身的 `menu.page_size` 优先级高于 `default.custom.yaml` 的 patch。方案文件来自上游 `kingzcheung/rime-wubi` 的 release 包（安装在 `~/.local/share/xime/rime-data` 或 `/usr/share/xime/rime-data`），升级请等上游发版；本机临时改法是为该方案添加 `<schema>.custom.yaml` 覆盖 `menu.page_size`。

## 许可证

GPL-3.0-or-later

## 参考

- [wayland-rs](https://smithay.github.io/wayland-rs/)
- [librime](https://github.com/rime/librime)
- [Wayland 输入法协议实现现状](https://zhuanlan.zhihu.com/p/22611314767)
