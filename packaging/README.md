# 打包

所有格式都由 GitHub Actions 在打 tag 时自动构建（`.github/workflows/release.yml`），
产物直接挂到 Release 页面。

日常 push 到 `main` 时 `ci.yml` 的 `package` job 也会打 **CPU 版 deb**（两种
引擎各一个），产物挂在本次 run 的 **Artifacts** 里（保留 14 天），用来随手
试装；正式发版、CUDA 变体、rpm / arch / 源码包仍然只走 tag。

## 产物矩阵

| 文件 | 包管理器 | 主要发行版 | 构建环境 |
| --- | --- | --- | --- |
| `xime_<ver>_amd64.deb` | apt / dpkg | Debian、Ubuntu、Mint、Deepin、UOS | ubuntu-24.04（`cargo-deb`，librime + CPU 语音） |
| `xime-cuda_<ver>_amd64.deb` | apt / dpkg | 同上，且有 NVIDIA 显卡 | ubuntu-24.04 + CUDA 12.6（librime + CUDA） |
| `xime-libxime_<ver>_amd64.deb` | apt / dpkg | 同上，要纯 Rust 引擎 | 同上（libxime + CPU） |
| `xime-libxime-cuda_<ver>_amd64.deb` | apt / dpkg | 同上，纯 Rust + NVIDIA | 同上（libxime + CUDA） |
| `xime-<ver>-1.fc<N>.x86_64.rpm` / `xime-libxime-...rpm` | dnf / zypper | Fedora、RHEL 系、openSUSE | Fedora 容器（`rpmbuild`，两种引擎各一） |
| `xime-<ver>-1-x86_64.pkg.tar.zst` / `xime-libxime-...` | pacman | Arch、Manjaro、EndeavourOS | Arch 容器（`makepkg`，两种引擎各一） |
| `xime-<ver>[-libxime]-x86_64-linux.tar.gz` | 手动 | 任意发行版 | ubuntu-24.04（`stage.sh`，CPU 语音，两种引擎） |
| `xime-<ver>.tar.gz` | 源码 | 打包者 | 完整源码树（rime-wubi 数据在构建时下载） |

四个 deb 的**文件清单完全一样**，只差引擎（librime / libxime）与
`xime-speechd`（语音识别守护进程）编的是哪个语音后端，所以它们互相冲突——
`apt` 会提示用哪个替换哪个，装一个就行：

- **librime**：默认后端，复用 C++ librime，需要系统 `librime1`。
- **libxime**：纯 Rust 引擎，二进制不链接 librime，`Depends` 里也没有 `librime1`。
- **CPU 语音**：任何 x86_64 机器都能跑，识别延迟高一些（句级上屏）。
- **CUDA 语音**：需要 NVIDIA 驱动 + CUDA 12 运行时，识别延迟低一个量级（逐字上屏）。

rpm 和 arch 都在各自的发行版容器里**从源码编译**，不是把 Ubuntu 的二进制换个壳，
所以 glibc / 依赖关系是对的（语音守护进程目前还没进这两种包）。

**方案数据（rime-wubi）**不再以 git 子模块随源码分发，但**打包产物照旧自带它**：
- 所有打包路径（deb / rpm / Arch / 便携 tarball）在构建时调用
  `scripts/rime-wubi.sh`，按钉死版本（`2.2.2-extra`）+ sha256 从 GitHub Release
  下载（缓存 `~/.cache/xime`），解压后把 `*.yaml`、`lua/`、`opencc/`、`LICENSE`
  装进 `usr/share/xime/rime-data`——**安装包时不再联网**。
- GitHub Release 的**源码包**也内置这份数据（source job 先下载再打 tarball），
  rpm/arch 从源码包构建时可直接取用。
- 上游升级时只改 `scripts/rime-wubi.sh` 顶部的版本与哈希；构建机离线时用
  `XIME_RIME_WUBI_ZIP=/path/to/rime-wubi-2.2.2-extra.zip` 指本地包。

## 安装

```bash
# Debian / Ubuntu：先看有没有 NVIDIA 显卡
nvidia-smi && sudo apt install ./xime-libxime-cuda_*_amd64.deb   # 或 xime-cuda_*
# 没有独显（或不想装 CUDA）就用 CPU 版
sudo apt install ./xime-libxime_*_amd64.deb                      # 或 xime_*

# Fedora / RHEL / openSUSE
sudo dnf install ./xime-*.rpm          # openSUSE 用 sudo zypper install ./xime-*.rpm

# Arch / Manjaro
sudo pacman -U ./xime-*.pkg.tar.zst

# 通用（解开就是 /usr 下的布局）
sudo tar -C / -xzf xime-*-x86_64-linux.tar.gz
```

CUDA 版**不硬依赖** CUDA 库（官方仓库里没有 `libcudart12`，硬依赖会装不上），
所以需要你自己保证这三个库在：`libcudart.so.12`、`libcublas.so.12`、
`libcurand.so.10`。最省事的办法是装发行版的 `nvidia-cuda-toolkit`，或者从
NVIDIA 的 CUDA 仓库装 `cuda-cudart-12-6` + `libcublas12`（12.x 任意小版本都行，
包是按 12.6 编的，靠 minor version compatibility 向下兼容）。缺库时语音用不了
（输入法本体照常工作），状态栏/通知会给出错误提示。

装完在 KDE 里启用（KWin 只在启动时装配虚拟键盘，改完需要重新登录）：

```bash
kwriteconfig6 --file kwinrc --group Wayland --key VirtualKeyboard xime-launcher.desktop
qdbus6 org.kde.KWin /KWin reconfigure   # 没生效就注销重登
```

设置界面：`xime-setup`。首次运行时 daemon 会把 `/usr/share/xime/rime-data`
部署到 `~/.config/xime/rime/`。

## 从哪拿包

三种来源，按场景选：

1. **Release 页面**：打 tag 时自动构建并挂上去，正式发布用这个。
2. **手动跑一次 Actions**（不用打 tag）：`Actions → Release → Run workflow`，
   跑完在那次运行的 Artifacts 里下 `xime-deb-cpu` / `xime-deb-cuda` /
   `xime-deb-libxime` / `xime-deb-libxime-cuda`（还有 rpm / arch / 源码包）。
   版本号取 `Cargo.toml`，不会创建 Release。
3. **本机一条命令**，见下节。

## 本机打包

```bash
./packaging/build-deb.sh              # librime 的 CPU + CUDA（默认）
./packaging/build-deb.sh all          # 四个都打
./packaging/build-deb.sh cpu          # librime + CPU
./packaging/build-deb.sh cuda         # librime + CUDA
./packaging/build-deb.sh libxime      # libxime + CPU
./packaging/build-deb.sh libxime-cuda # libxime + CUDA
```

脚本走的步骤和 CI 一致：按引擎编三个主程序 → 按变体编 `xime-speechd` →
`cargo deb` → 解包自检（引擎、语音后端、方案数据三项）。产物在 cargo 的 `target/deb-out/`（全局 `~/.cargo/config.toml`
可能把 target 目录挪到仓库外，脚本会向 `cargo metadata` 问真实路径）。

CUDA 版会先挑一个 cudarc 白名单内（12.0–13.4）的 toolkit；机器上只有 13.5+
时按「不高于它的最高白名单版本」生成绑定（`CUDARC_CUDA_VERSION`），链接的仍是
系统里的新运行库（ABI 向后兼容）。架构从 `nvidia-smi` 取，没有显卡时用
`CUDA_COMPUTE_CAP` 指定（例如 `CUDA_COMPUTE_CAP=80`）。自检两件事，任一不满足就报错：`ldd`
必须看到 `libcudart`，`cuobjdump -lelf` 必须列出目标架构的 cubin
（`sm_80` / `sm_89` …）——后者能挡住「链接成功但 kernel 没编进去」。

## 从源码构建

三种格式共用同一个安装布局脚本 `packaging/stage.sh`：

```bash
cargo build --release
./packaging/stage.sh /tmp/xime-stage /usr   # 铺出完整安装树
```

语音守护进程 `xime-speechd` 在 libimedesktop 里，要单独构建一次（`dev-install.sh`
会自动做，也可以手动）：

```bash
git clone --depth 1 https://github.com/ximeiorg/libimedesktop.git ../libimedesktop

# CPU 版
cargo build --release --manifest-path ../libimedesktop/Cargo.toml -p xime-speechd
# CUDA 版（需要 CUDA toolkit）。编译**不需要 GPU**，但无 GPU 时必须显式给
# CUDA_COMPUTE_CAP：cudaforge 探测不到 nvidia-smi 会直接报错中断构建（不是回落
# 到某个默认值）。
CUDA_COMPUTE_CAP=89 cargo build --release \
  --manifest-path ../libimedesktop/Cargo.toml -p xime-speechd --features cuda
# CUDA 13.5+：cudarc 0.19.10 的白名单只到 13.4，按 13.4 的绑定编即可（ABI 向后
# 兼容）。dev-install.sh / build-deb.sh 会自动做这个映射，手敲时需要显式给：
#   CUDARC_CUDA_VERSION=13040 CUDA_COMPUTE_CAP=89 cargo build --release \
#     --manifest-path ../libimedesktop/Cargo.toml -p xime-speechd --features cuda

# 两种后端产物同名，放哪个进包就出哪个变体
cp ../libimedesktop/target/release/xime-speechd target/release/
```

各格式的配方（deb 直接用上面的 `build-deb.sh`，这里是它内部做的事）：

```bash
# deb（先按上面把 xime-speechd 放好，并把方案数据物化到源码树）
./scripts/rime-wubi.sh rime-wubi   # 下载/校验 rime-wubi 2.2.2-extra（有缓存）
cargo install cargo-deb
cargo deb -p xime                     # → xime_<ver>_amd64.deb（librime + CPU）
cargo deb -p xime --variant cuda      # → xime-cuda_<ver>_amd64.deb
cargo deb -p xime --variant libxime   # → xime-libxime_<ver>_amd64.deb
cargo deb -p xime --variant libxime-cuda

# rpm（Fedora 上）；libxime 版加 --define "_engine libxime"
dnf install rpm-build cargo rust git gcc gcc-c++ make pkgconf-pkg-config \
            librime-devel libxkbcommon-devel wayland-devel dbus-devel alsa-devel \
            fontconfig-devel freetype-devel clang clang-devel
rpmbuild -bb packaging/rpm/xime.spec --define "_topdir $PWD/rpmbuild"
rpmbuild -bb packaging/rpm/xime.spec --define "_topdir $PWD/rpmbuild" \
         --define "_engine libxime"

# Arch；libxime 版包名自动变成 xime-libxime
cd packaging/arch && makepkg -si
XIME_ENGINE=libxime makepkg -si
```

`.deb` 的文件清单在 `crates/xime-pack/Cargo.toml` 的 `[package.metadata.deb]`，
CUDA / libxime 变体只在同一个文件的 `[...deb.variants.*]` 里覆盖元数据
（包名自动变成 `xime-cuda` / `xime-libxime` / `xime-libxime-cuda`），文件清单
继承主机段。其余格式走 `packaging/stage.sh`。
**改安装布局时两处都要改**。

## 版本同步

CI 用 tag 作为版本号，并校验它和 `Cargo.toml` 的 `[workspace.package] version`
一致（不一致直接失败，避免打出版本号错乱的包）。所以发版前需要一起改：

1. `Cargo.toml` 的 `version`
2. `packaging/arch/PKGBUILD` 的 `pkgver`（CI 会覆盖，但仓库里要保持可读可构建）
3. `packaging/rpm/xime.spec` 的 `Version`（同上）

升级 rime-wubi 方案数据时，只改 `scripts/rime-wubi.sh` 顶部的 `DEFAULT_VERSION` 与
`DEFAULT_SHA256`（取 release 附带的 `.sha256` 文件）；deb/cargo-deb、rpm、Arch、
`install.sh`、`dev-install.sh` 共用这一处定义。

## 依赖说明

运行期（librime 版）：`librime`、`libxkbcommon`、`libwayland-client`、`dbus`、
`libbz2`、`libasound2`（语音守护进程录音用 ALSA）。Rime 走 pkg-config（有
`rime.pc` 时）或直接链系统 `librime`；仓库里不带 librime 源码，也不需要 cmake
构建它。**libxime 版不需要 `librime`**，其余依赖相同。

语音识别由独立进程 `xime-speechd` 提供（candle + Qwen3-ASR）。**模型不随包分发**，
用户在设置页的「语音」里下载到 `~/.config/xime/models`。守护进程本身约 50 MB：

- CPU 版：任何 x86_64 机器可跑，识别是「句级上屏」（每两秒一段）。
- CUDA 版：额外链接 `libcudart.so.12`、`libcublas.so.12`、`libcurand.so.10`，
  缺库时语音起不来（输入法本体照常工作）。识别是「逐字上屏」。
- 源码构建需要 `libasound2-dev`；CUDA 版另需 CUDA toolkit（cudarc 0.19.10 的
  白名单到 13.4；13.5+ 由脚本自动按 13.4 的绑定编译，见上面的手工命令示例）。

## Arch Linux 专项说明

`packaging/arch/PKGBUILD` 可以直接作为 AUR 包使用（`xime` 这个名字在 AUR 还没被占用）：

```bash
cd packaging/arch
makepkg -si                          # 本地构建安装
makepkg --printsrcinfo > .SRCINFO    # 推 AUR 前生成元数据
```

- 依赖：`librime`（仅 librime 版）、`libxkbcommon`、`wayland`（运行时 dlopen）、
  `dbus`、`bzip2`、`gcc-libs`、`hicolor-icon-theme`、`desktop-file-utils`。
- 引擎由 `XIME_ENGINE` 选择：默认 `librime`，`XIME_ENGINE=libxime` 时包名为
  `xime-libxime`、`depends` 里去掉 `librime`。
- 方案数据不再是子模块：`package()` 里的 `packaging/stage.sh` 会调
  `scripts/rime-wubi.sh` 按钉死版本 + sha256 下载（缓存在 `~/.cache/xime`）。
  离线时 `XIME_RIME_WUBI_ZIP=/path/to/rime-wubi-2.2.2-extra.zip makepkg -si`。
- 链接器用 GNU ld/bfd（`build()` 里显式 `-fuse-ld=bfd`）：Arch 工具链默认的 lld
  在链接 `sherpa-onnx-sys` build script（zip 的 zstd + ring 静态库）时会漏符号。
- CI 的 Arch job 不只是打个包：它会把生成的 `.pkg.tar.zst` 装进容器，用 `ldd`
  确认 daemon 能按 rpath 找到 `/usr/share/xime/lib` 下的语音库，并检查方案数据、
  DBus 服务、可执行文件都在位（`namcap` 的输出只作为提示）。
- Release 里另外挂一个 `xime-<ver>-aur.tar.gz`，里面是版本号已经对好的
  `PKGBUILD`、`makepkg --printsrcinfo` 生成的 `.SRCINFO` 和 `xime.install`。

### 第一次发布到 AUR

```bash
# 1. 在 aur.archlinux.org 建账号并上传 SSH 公钥，然后克隆空仓库
git clone ssh://aur@aur.archlinux.org/xime.git && cd xime

# 2. 解开 release 里的 AUR 提交物
tar -xzf ~/Downloads/xime-<ver>-aur.tar.gz

# 3. 提交
git add PKGBUILD .SRCINFO xime.install
git commit -m "Initial commit: xime <ver>"
git push
```

之后每次发版只要用新的 `xime-<ver>-aur.tar.gz` 覆盖这三个文件再 push
（改了 `PKGBUILD` 就必须重新生成 `.SRCINFO`，否则 AUR 拒绝）。

## 没有提供的格式

- **Flatpak / Snap**：输入法守护进程必须作为 KWin 的虚拟键盘客户端工作——
  由 KWin 通过 `WAYLAND_SOCKET` 传 fd 进来，再用 `zwp_input_method_v2` 收发按键，
  并通过 DBus(`org.xime.Xime.Controller`) 在两个进程间传递这个 fd。沙箱化的应用
  既拿不到这个 fd，也无法被 KWin 选为虚拟键盘，这不是权限问题而是架构冲突。
- **Alpine (apk)**：语音运行库 sherpa-onnx / onnxruntime 上游只提供 glibc 预编译包，
  musl 下链不上。等语音做成可选特性后才好支持。
- **Nix**：git 依赖 + 子模块需要在 `fetchgit`/`cargoHash` 里固定 hash，
  当前没有 Nix 环境生成，欢迎 PR。

## 已知限制

`.deb` 在 `ubuntu-24.04`（glibc 2.39）上编译，因此要求
Ubuntu 24.04+ / Debian 13+ / 同等 glibc 的发行版。更老的发行版需要自己编译。

CUDA 变体是在**没有 GPU 的 runner** 上编的，`CUDA_COMPUTE_CAP` 钉在 80：
cubin 在同一 major 内向上兼容，所以 30/40 系（sm_86/89）能直接跑；Hopper（sm_90）
及更新的架构需要用 `CUDA_COMPUTE_CAP=90`（或对应值）自行重编。

构建时 `libimedesktop` 按 `main` 分支的 HEAD 解析（CI 里显式 clone 后 patch 成本地
路径，和本地开发一致），不使用 `Cargo.lock` 里可能过期的 revision。这意味着同一个
tag 在不同时间构建，依赖代码可能不同；要严格复现得把 `Cargo.lock` 换成带 git
revision 的版本再构建。
