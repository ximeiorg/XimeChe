# XimeChe（曦码·澈输入法）开发进度

## 当前状态

**修复 v2 后端从不调用 `get_input_method`，非 KWin 合成器打不出中文
（2026-12-29，LXQt/labwc 实锤）。**

现象：LXQt (labwc) 会话下按键直通应用，打拼音出字母，daemon 日志里连
一条事件都没有——托盘在、连接"成功"，就是没反应。

根因：v1 与 v2 的 IM 对象来源不同。`zwp_input_method_v1` 本身就是
global，`init_from_registry` 直接 bind；而 `zwp_input_method_manager_v2`
global 只是 manager，必须再 `manager.get_input_method(seat)` 合成器侧才
存在 IM 对象。`connect_im_with_connection` 的 v2 分支只做了 init，
`create_input_method()` 在全仓没有任何调用点（只有 `unavailable` 事件
触发 `handle_unavailable` 时才内联重建——而没建过对象就不会有
`unavailable`）。KWin 会话走 v1 所以一直没事；labwc / GNOME 等纯 v2
合成器全军覆没。

- **`lib.rs`**：v2 分支 init 后立即 `create_input_method()`，失败按连接
  失败处理（daemon 现有 heal 链兜底）。fd 与直连两条路径都经过这里。
- **`im_v2.rs`**：`create_input_method` 把虚拟键盘改为可选——
  `zwp_virtual_keyboard_manager_v1` 是 wlroots 扩展，GNOME 不挂这个
  global，原来 `ok_or(NoVirtualKeyboardManager)` 会让整条连接失败；
  缺它只是 `forward_key` / grab Keymap 转发成 no-op，IM 本体照常。

验证：`cargo test --workspace` 全绿；两种 feature 的 clippy
`--all-targets -D warnings` 通过；LXQt/labwc 真机打拼音出中文。

**上一项：修复 KDE Wayland 分数缩放（150%）下候选框背景发虚（2026-12-22，issue #45）。**

根因：候选窗/字根窗/语音悬浮层的 SHM buffer 一直按逻辑 1x 绘制并 attach，
KWin 在 125% / 150% / 175% 下只能把整张 buffer 拉伸放大，圆角背景和边缘
被双线性过滤成朦胧状。

- **Wayland 缩放基础设施**（`xime-wayland/src/scale.rs`）：每个 surface 挂
  `wp_fractional_scale_v1` + `wp_viewporter`，按 `preferred_scale / 120`
  渲染物理尺寸 buffer，`wp_viewport.set_destination` 固定逻辑布局尺寸
  （指针命中/面板展开几何不变）；无分数协议时依次回退
  `wl_surface.preferred_buffer_scale`（compositor 绑定升到 v6）与
  `wl_output.scale`，用整数 `set_buffer_scale`。
- **v1 / v2 / 语音悬浮层**：候选窗、字根窗、layer-shell 语音面板全部走新
  缩放；缩放变化置脏标志，daemon 主循环取走后重绘当前可见窗口（首次
  `preferred_scale` 往往晚于第一帧 attach）。
- **xime-ui 渲染**：`render_scaled` 把 iced viewport 设为物理尺寸 + 缩放
  因子（布局仍按逻辑像素），SDF 圆角/边框/面板底色/频谱条坐标全部按缩放
  放大；`draw_panel_scaled`、`draw_root_scaled`、`draw_voice_overlay_scaled`
  输出物理 buffer，旧 API 保持 1x 兼容。

验证：`cargo test --workspace` 全绿（新增缩放状态 5 项、UI 150% 面板/语音
渲染 2 项）；两种 feature 的 `clippy --all-targets -D warnings` 通过。
待真机在 KDE 150% 下目检候选框与菜单面板。

**双引擎（librime / libxime）+ 四变体打包（2026-12-07）。**

`libximecore` 已改名 libimedesktop，并新增纯 Rust 引擎 libxime。本仓完成适配：

- **daemon 改用 `xime-rime` 门面**：`rime.rs` 不再直接引用 `librime` crate，
  `wayland.rs` / `user_dict.rs` / `key_probe` 的会话与 levers 调用全部走
  `xime_rime`；`build.rs` 的 rpath 路径改为 `../libimedesktop`。
- **feature**：`xime-daemon` / `xime-setup` / `xime-clipboard` / `xime-pack` 都有
  `librime`（默认）/ `libxime`，workspace 依赖统一 `default-features = false`。
  `XIME_ENGINE=libxime ./dev-install.sh` 可直接装纯 Rust 版。
- **打包四变体**：`xime` / `xime-cuda` / `xime-libxime` / `xime-libxime-cuda`；
  `build-deb.sh` 支持 `all`；deb 的 libxime 变体 Depends 不含 `librime1`。
  release.yml 的 deb matrix 四行、rpm/arch 两种引擎、便携包两份；CI 增加
  libxime job（构建 + clippy + 依赖图断言）和两种引擎的 CPU deb。
- **上游配套**（libimedesktop `fc46442` / `698b9a5`，已推送）：`xime-rime` 的 libxime 依赖从
  `path` 改成固定 rev 的 git（否则 git checkout 里路径不存在）；新增
  `sync_user_data`；`xime-speechd` 增加 librime/libxime feature，纯 Rust 包里的
  语音进程也不会再链回 librime。
- **中英状态**：统一读 `get_option("ascii_mode")`（libxime 的 status 不携带该
  字段）；libxime 首次部署在后台进行，启动瞬间可能暂时无候选；`redeploy`
  走 `start_maintenance(true)` 的同步部署（上游 `698b9a5`），托盘的「重新
  部署」在两种后端上都真正生效。

验证：两种 feature 的 `cargo check` / `clippy` / rime 测试（含 redeploy）通过；
`cargo tree -i librime` 在 libxime 构建下无此包；`build-deb.sh all` 产出四个 deb
并通过引擎/语音/方案数据自检；用本地 bare 仓库模拟 CI 的 git 依赖解析 +
`cargo check --locked`（libxime）通过；全部脚本 `bash -n`、两个 workflow YAML
可解析。

**rime-wubi 方案数据改为安装时下载 release 包（2026-12-01）。**
上游 `kingzcheung/rime-wubi` 发布了 2.2.2；按需求把 `rime-wubi/` 从 git 子模块改成
「安装/打包时下载 + sha256 校验」，并使用 `-extra` 包（带拼音增强词库）。

- 新增 [scripts/rime-wubi.sh](scripts/rime-wubi.sh)：钉住 `2.2.2-extra` 的 URL 与
  sha256，缓存到 `~/.cache/xime`；解压后把 `*.yaml`、`lua/`、`opencc/`、`LICENSE`
  部署到目标目录（顺带补上以前漏装的 opencc，繁体方案才真正可用）。离线用
  `XIME_RIME_WUBI_ZIP=/path/to/zip`。
- `install.sh` / `dev-install.sh` / `packaging/stage.sh` 全部改调这个脚本；
  `crates/xime-pack` 的 deb assets 补 `opencc/*` 与 `LICENSE`，`build-deb.sh`
  打包前把数据物化到源码树 `rime-wubi/`（已 gitignore）。
- **打包产物行为不变**：deb/rpm/Arch/便携包仍在构建期把方案数据打进包，安装时
  不联网；Release 源码包也内置该数据（source job 先下载再打 tarball）。CI 增加
  产物自检：deb/便携包/rpm/arch 都必须能找到 `rime-data/wubi86.schema.yaml` 与
  `rime-data/opencc/`。
- 删除 `.gitmodules` 与 gitlink；CI 的 XimeChe checkout 去掉
  `submodules: recursive`；`PKGBUILD` / RPM spec 删掉子模块 commit 记录，改为
  共用脚本里的版本定义。
- 文档：README（依赖/安装/FAQ）、packaging/README、PR 模板同步。

验证：脚本的本地 zip / 缓存 / 坏缓存重下 / sha 不符四条路径；`stage.sh` 用临时
DESTDIR 产出 22 个 yaml + 4 个 lua + 9 个 opencc 文件 + LICENSE；`cargo deb -p xime
--no-build` 的包清单里确认包含 opencc 与 LICENSE；全部脚本 `bash -n` 通过。

**CUDA 13.5 工具链：按 13.4 的绑定编译（2026-11-28）。**

`XIME_SPEECH_REBUILD=1 ./dev-install.sh` 在 CUDA 13.5 上失败：cudarc 0.19.10 的
`build.rs` 白名单只到 13.4，直接 panic；而 [dev-install.sh](dev-install.sh) 原来
的版本正则把 13.5 也算成可用（`12.x | 13.0–13.5`），选中 `/usr/local/cuda` 后就去
触发 panic。

- **dev-install.sh**：两遍扫描——先用白名单内的最高版本；一个都没有时，取「不高于
  本机版本的最高白名单版本」，设 `CUDARC_CUDA_VERSION=13040` 按 13.4 生成绑定
  （链接的仍是 13.5 运行库，ABI 向后兼容）。12.7 这类白名单缺口同理（取 12.6）。
- **packaging/build-deb.sh**：同一套映射，13.5 机器上本地打 CUDA deb 不再直接 die。
- **文档**：xime-infer README、packaging/README 补手工构建写法；DECISIONS 记下
  「不降级系统 CUDA、不 fork cudarc」的取舍。

验证：CUDA 13.5 + RTX 4060 Ti 上 `CUDARC_CUDA_VERSION=13040 cargo build
-p xime-speechd --features cuda` 通过，`ldd` 见 13.5 的 cudart/cublas；whisper-small
GPU 推理 145 ms（编码 32 + 解码 113），文本与 CPU/参考逐字相同；检测脚本在本机
选中 13.5 并给出 `13040`。

**关闭语音总开关后 xime-speechd 会退出，不再常驻占内存（2026-11-28）。**

之前总开关只影响设置页：关掉之后已经拉起的 `xime-speechd` 仍然常驻（进程 +
装载着的 1–2 GB 权重），按住右 Ctrl 还会把它重新拉起来。

- **speechd 自己盯开关**（libimedesktop `xime-speechd`）：启动时先读一次
  `speech.toml`，关闭态直接退出、不建 socket；运行期每 2 秒复读一次，关闭就
  `service.shutdown()`（停采集 + 卸引擎）→ 删 socket → 退出，与协议里的
  `Request::Shutdown` 同一套收尾。配置缺失/损坏按「开启」处理，不会误杀。
  新增 `--speech-config <path>`，daemon 与设置页拉起时都显式传。
- **daemon 入口全部拦截**：`press()` / `toggle()` / PTT 250ms 判定 /
  Ctrl+Alt+V 都先问 `speech_config::is_enabled()`；worker 每 120 ms 复查，
  关闭时**静默**收掉当前会话（不弹错误、不上屏）并丢掉连接，重新打开后下一次
  按下会重新拉起服务。
- **设置页**：关闭态不拉起 speechd；拉起改为 3 秒冷却重试（原来只试一次，
  「关闭 → 服务退出 → 再打开」之后永远连不上）；关闭总开关时先停试听再写
  配置，避免误报「服务未运行」。
- **dev-install.sh**：安装前 `pkill xime-speechd`，旧实例不会继续占内存。
  注意 speechd 默认跳过重建，改了 libimedesktop 要 `XIME_SPEECH_REBUILD=1`。

验证：`cargo test -p xime-speechd`（3 项：开关判定 / 参数解析 / --help）；
真进程 e2e：起服务 → `enabled=false` → 2 秒内退出且 socket 已删；启动即关闭 →
直接退出不建 socket；配置写坏 → 进程继续运行。XimeChe 侧
`cargo test -p xime-daemon -p xime-setup`（99 项）与 clippy 全绿。

**跨设备剪贴板 P2P：设备库落 xime.db、设置页显示在线状态（2026-11-26）。**

libimedesktop `4622164..494da09` 把已配对设备从 `xime-p2p` 协议库搬进统一库
`xime.db` 的 `p2p_peers` 表（schema v8），`xime-p2p` 同步升到 `db9dbc8`
（存储移出 + 配对发现独立端口）。XimeChe 侧跟着改：

- **daemon**：`P2pConfig` 不再持有 `peers.json` 路径，改用
  `xime_config::p2p_peers::SqlitePeerBook`（库在同级 `xime.db`），
  `NodeConfig::new(identity, book)` 直接把设备表交给节点。设置页配对完成后，
  节点的重连循环每 5 秒重读库，**不用重启输入法**。
- **状态快照**：桥线程每 2 秒把 `Node::status()` 写成 `p2p/status.json`
  （`ts/running/did/port/peers[]`，0600 + tmp+rename）；没起节点时写
  `running:false`，进程退出也补一条。设置程序的「设备关联」页按这份快照显示
  每台在线 / 附近 / 离线，读不到就是「未知」——不会把「输入法没跑」画成离线。
- **路径统一**：daemon 的 `p2p_dir()` 与 libimedesktop `p2p_dir()` 都指向
  `~/.config/xime/p2p`，设备库都是 `~/.config/xime/xime.db`，两个进程看到同一份。
- **不做 peers.json 迁移**：协议库曾加过又回滚；P2P 是 0.2.3 之后才进仓库的
  （尚未随 tag 发布），没有已发布的旧表需要导入，等真发版前再补。
- **验证**：`cargo test --workspace` 全绿（clipboard_sync 34 项，含真实
  loopback 的握手/加密/收发、快照字段契约、0600 权限）；`cargo clippy
  --workspace --all-targets --all-features -- -D warnings` 通过；`cargo fmt
  --check` 通过。真机双设备待验（设置页在线胶囊、配对后不重启输入法即可同步）。

**语音引擎支持第二个模型族：Fun-ASR-Nano（2026-11-19 晚）。**

libimedesktop 的 `xime-infer` 现在按模型族分目录（`asr/qwen3_asr`、`asr/fun_asr`），
`xime-speech-service` 按模型目录里的 `config.json` 自动派发。**本仓库无需改代码**：

- 输入法只链 `xime-speech-service` 的客户端半（`protocol` + `transport`），
  这两块没有改动；`Request` 仍然只有 `ListenStart` / `ListenStop`。
- 模型目录约定没变（`~/.config/xime/models/<id>/`），就绪判定仍是
  `config.json` + `model.safetensors` + 分词器；转换脚本会顺手写 `model.json`，
  所以设置页显示的是「Fun-ASR-Nano 2512」而不是目录名。
- `speech.rs` 的增量上屏逻辑对非流式模型天然成立：录音期间 `committed` 一直为空，
  松手后 `status.text` 走同一个「补尾巴」路径一次性上屏；面板此时按
  `Transcribing` 显示「正在识别…」。
- **必须重装 speechd**（`XIME_SPEECH_REBUILD=1 ./dev-install.sh`）：它不在本仓库，
  旧二进制里没有 Fun-ASR 的装载分支，装上目录也只会报「不是 Qwen3-ASR」。

实测（真权重，`~/.config/xime/models/fun-asr-nano-2512`）：speechd 扫描 → `Select`
→ 6.0 s 装载完成，`provider = CUDA · …`；识别 5.6 s 音频 0.81 s（0.14× 实时，
GPU）/ 9.3 s（1.66×，CPU）。与 transformers 参考实现三层对拍一致（编码器余弦
1.000000、贪心 token 逐位相同）。

**语音输入改为流式：边说边出字**（2026-11-18 晚）。

上一轮接入时是一次性识别——说完才出字。这次改成流式：录音中逐秒编码、滚动
重解码，定稿文本每秒推进一段、直接落进输入框，未定稿部分在悬浮层里跟着变。

- **为什么不是「真流式」**：Qwen3-ASR 是编码器-解码器，没有 chunk 级增量解码
  接口。但它的音频塔是 1 秒一个 chunk、chunk 间独立做卷积与位置编码，所以
  「逐秒编码再拼接」与「整段一次编码」等价——编码成本按秒增量付，重解码只付
  解码器的钱。
- **定稿靠 LocalAgreement-2**：连续两轮结果一致的公共前缀才落盘
  （`commit_string`），未定稿部分作为 `status.partial` 驱动悬浮层/候选栏。
  落定的字永不回改，所以屏幕上不会看到已出现的字被改写。
- **上文偏置**：已定稿文本注入 Qwen3-ASR prompt 的 system 段（官方上下文位），
  让窗口接缝接得上，减少「把上半句重打一遍」。
- **窗口 8 秒（GPU）/ 2 秒（CPU）**，到顶后等一个句读再切（最多 +2 秒）：
  实测硬切出现过「打开轿车自动气」少了「阀」。
- **松手不再整段重跑**：流式已出字时只补最后不到一秒的尾巴，避免已落定的字
  被整段重识别改写。

**实测**（RTX 4060 Ti + 12 核 CPU，同一条 12 秒语音）：

| 后端 | 窗口 | 单轮耗时 | 效果 |
| --- | --- | --- | --- |
| CUDA | 8 s | 100–330 ms | committed 每秒推进一句，收尾 170 ms |
| CPU | 2 s | 1.1–1.5 s | 勉强跟上，退化成每两秒吐一段 |

所以 `dev-install.sh` 检测到 NVIDIA 显卡 + cudarc 认得的 toolkit（12.x–13.4）
时自动编 cuda 版 speechd；`XIME_SPEECH_CUDA=0/1` 可强制。speechd 的 `--device`
默认值从写死的 `cpu` 改成**启动时探测**（GPU 不可用回退 CPU）。

**设置页语音页已接入**（2026-11-18 晚，承接上一条）。之前 `crates/xime-setup`
的 cargo feature 里没开 `voice-page`，那一页**根本没编进二进制**——侧栏连条目都
没有。现在：

- feature 打开 + 宿主注入 7 个回调（`~/.config/xime/speech.sock` 直连 speechd）：
  状态 / 选模型 / 删模型 / 试听起停 / 导入（rfd 选目录 → `Import`）/ 下载。
- 「下载」在协议里没有对应 op（speechd 只扫本地模型目录，没有下载器），回调如实
  返回「当前版本不支持在线下载，请用导入」，而不是让用户看到"服务未运行"。
- 设置进程连不上 speechd 时**顺手拉起一次**（同目录 → PATH），这样打开设置就能
  管理模型，不必先去输入框把 daemon 唤起来。
- 顺带修 `SettingsState::new()`：原来是「启动页正好是语音页」时不轮询（`set_active`
  只在 `PageSelected` 里调），页面会一直停在"正在读取…"。

**下一步（语音）**：
- `speech.toml` 的 `language` / `commit` 目前**没人消费**：daemon 只读
  `speech.toml` 的场景还不存在，speechd 也没有语种 op。页面改了不生效，需要
  speechd 侧加参数（`xime-infer` 已支持 `transcribe_with_language`）与 daemon
  侧读配置。
- 在线插件模式（`speech.toml` 的 Online）未接。
- CPU 后端只能做到句级；要给无独显的机器做逐字流式，得换流式模型（RNN-T 那类）
  或换更小的模型。
- 模型在噪声上会幻觉（实测开头吐出过 `И вот`），目前靠 LocalAgreement 过滤，
  没有独立的 VAD 门控。

**上一项：语音输入重新接入（PTT，整段识别）**（2026-11-18 早）。

`136418a` 曾把语音整个屏蔽（sherpa-onnx 构建要联网拉预编译包），只留下交互层
与占位的 `speech.rs`。libimedesktop 现在用 candle 重做了引擎（`xime-infer` 的
Qwen3-ASR），并把模型与麦克风挪到**独立进程** `xime-speechd`，输入法只通过
Unix socket 说 JSON 行——正好解决「1.9GB 权重常驻输入法」「推理崩溃连累打字」
「麦克风授权落错进程」三个问题。这次只换引擎、恢复入口，不动交互层。

- **`speech.rs` 重写**：worker 线程独占 socket 客户端，主循环只消费
  `SpeechEvent`。`press()` 开始、`release()` 结束上屏、`cancel()` 停止但不上屏、
  `toggle()` 给托盘/DBus。首次使用自动拉起 `xime-speechd`（同目录 → PATH），
  等 socket 就绪；电平按 `status.level` 采样做快起慢落，喂悬浮层频谱。
- **热键是 PTT 不是 toggle**：按住 Ctrl+Alt+V 说话、松开（V 或任一 Ctrl/Alt）
  立即识别上屏。按住期间 auto-repeat 连发按下由 worker 幂等忽略。听写中键盘
  模态吞键，Esc = 取消。
- **全局入口**：DBus `ToggleSpeech` + `GetSpeechStatus`；托盘菜单新增「语音
  输入」（id 7）。Wayland 没有全局快捷键协议，未激活时按键到不了 IM，桌面
  快捷键绑 DBus 方法即可。
- ~~**服务不是流式的**：单次录音上限 30 秒，没有中间结果，停止后整段识别。~~
  已由上面「语音输入改为流式」取代；`Loading` 只在模型首次装载时出现。

**下一步（语音）**：
- 真人试听确认识别质量与标点；本机只验了静音音频（空结果、无崩溃）。
- ~~设置页语音页（`voice-page`）尚未打开~~：已由上面「设置页语音页已接入」完成。
- 在线插件模式（`speech.toml` 的 Online）未接：daemon 还没读这份配置，
  插件侧契约 `speech.configure/feed/stop` 已在 `xime-plugin` 里。
- 30 秒上限与「没有 VAD 自动断句」是服务侧约束；若要「说完自动上屏」，
  得在 daemon 侧按 `level` 做静音检测自动 `release()`。

**上一项：接入 COSMIC 桌面（P0：自启动 + 输入法槽位冲突）**（2026-11-17 晚）。

COSMIC 是 Wayland-only，只讲 `zwp_input_method_v2` + `zwp_text_input_v3`。本仓
的 v2 后端（`im_v2.rs`）与 `ext/wlr data-control` 早就具备，因此这次**不动
协议层**，只补「进程怎么起来」和「抢不到槽位时怎么办」。

- **自启动**：新增 `resources/applications/xime-daemon.desktop.in`，带
  `NotShowIn=KDE`——Plasma 仍由 KWin 虚拟键盘拉起，叠一份 autostart 只会让
  daemon 先 standalone 直连、再被 launcher 送来的 fd 顶掉，多一次重连。
  `dev-install.sh` 装到 `~/.config/autostart`，`install.sh` 与
  `packaging/stage.sh` 装到 `/etc/xdg/autostart`；脚本按 `XDG_CURRENT_DESKTOP`
  决定写 kwinrc 还是提示「登录后自动启动」，检测到 `cosmic-osk` 时给出关闭办法。
- **槽位冲突**：协议规定一个 seat 只能挂一个输入法。COSMIC 1.9+ 的屏幕键盘
  `cosmic-osk` 先绑定 `zwp_input_method_manager_v2`，后到的输入法只会收到
  `unavailable`。原实现一收到就 destroy + 重建 + 一次阻塞 `sync_roundtrip`，
  槽位长期被占时等于主循环每轮空转一次。改为 `SlotConflictGuard` 指数退避
  （1s → 2s → 5s → 10s 封顶），首次冲突 `warn!` 点明原因；daemon 侧在冲突
  持续 10s 后补一条带处置指引的 error（5 分钟重报），解除后自动清零。
- **防重复启动**：`request_name("org.xime.Xime")` 失败不再当成致命错误
  ——autostart 与 DBus 激活撞车时，第二份继续跑会去抢同一个 IM 槽位。改为
  记一条 info 后 `_exit(0)`（`exit()` 会撞 librime 静态析构段错误）。

**下一步**：在 Pop!_OS 24.04 虚机实测。本机只有 Plasma 6.7.4，COSMIC 相关
结论来自 wayland.app 合成器矩阵与上游 issue，**未在真机验证**。先确认 globals：
`wayland-info | grep -E "input_method|text_input|data_control"`。
尚未做：候选窗缩放（全仓无 `set_buffer_scale` / `wp_fractional_scale_v1`，
COSMIC 常见 125%/200%）；COSMIC 面板需手动加 Status Area applet 才看得到托盘；
`force_activate_im()` 在 COSMIC 下必然失败（只有 debug 日志，无害）。
平台限制（只能进文档）：XWayland 应用走 XIM 用不了；Qt < 6.7 未实现
text-input-v3（Pop!_OS 24.04 自带 6.4）；原生 libcosmic 应用 IME 不完整
（cosmic-epoch#2174）。

**上一项：修复「复制了却不在剪贴板历史里」：设置页快照不刷新**（2026-11-17 晚，上游
libimedesktop `6aaef86`）。

现象是用户复制后设置页「剪贴板」看不到新条目。实测**写入是好的**：日志有
`xime_clipboard::watcher: Clipboard captured: N chars`，`xime.db` 里也能查到
那一行。坏在读侧——设置程序是**单实例长驻**的，`clip_history` / `quick_send`
只在 `SettingsState::new()` 里 `load()` 一次；复制后再切到本页看到的是启动
那一刻的快照，重启设置程序也没用（第二个实例抢不到单实例锁，直接退出）。

改在上游 `xime-setup-lib`：新增 `pages::clipboard_page_index()`（按标题反查，
同 pair/voice），`Message::PageSelected` 进页时 `reload()` 历史与快捷发送；
`Message::WindowEvent(Focused)` 且正停在剪贴板页时也重读——「在别的应用里
复制 → 切回设置」这条最常见路径不必手点刷新。

**下一步**：
- 重开设置程序 →「剪贴板」：复制后进页应立刻看到新条目；停在页面上切出去再
  切回来也应刷新（焦点路径）。若 Wayland 下 iced 不派发 `Focused`，就只剩进页
  一条路径，主要场景仍覆盖，届时再考虑页面可见时定时轮询。

**上一项：修复 P2P 的两个隐患：对端连接状态、身份并发创建**（2026-11-17 晚）。

**隐患一：`peer_connected` 单个 bool**。原以为只在「多台设备同时在线」时出
问题，实测发现 `xime-p2p` 的 `Node` 本来就是**单连接模型**（`connect_peer_at`
发现已有连接直接 return，`serve` 里新连接用 `Outbound::Close` 顶掉旧连接）。
真实失效场景是**换对端**：新对端 `connected=true` 与旧连接被顶掉的
`connected=false` 会先后到达，单 bool 被后到的 false 抹掉 → 自动模式误判
「直连不可用」，立刻改推插件并在 `last_plugin_pull` 上每 2 秒拉一次。
改为 `peers_online: HashSet<did>`，只有一台都不剩才算离线；事件处理抽成
`on_peer_event`。三节点并行在那个模型下测不出来，改成直接注入「新对端
true + 旧对端 false」两条事件验证。

**隐患二：`identity.bin` 首启并发写**。libximep2p 的
`load_or_create_identity` 原来是「读不到 → 生成 → 整文件写」：daemon 与设置
程序同时首启会各生成一份私钥、后写覆盖先写，已配对的设备全部静默失效。
上游改为 `O_EXCL` 抢创建权（`1eddeb6`）：赢家生成并 `sync_all`，输家
25ms × 40 次重试读同一份；文件存在但不足 64 字节时先让位等待（可能是对方
正在写），等不到才按损坏原子替换。

**存储（「连接信息是 sqlite 还是 json」）**：`p2p/identity.bin`（64 字节
二进制私钥，0600）+ `p2p/peers.json`（已配对表，tmp+rename 原子写，解析失败
报错而不回落默认值）+ `clipboard_sync.toml`（通道选择）。**只有剪贴板历史**
在 `xime.db`（sqlite）。

**改动**：
1. libximep2p `1eddeb6`（已推送）：`pair_session.rs` 重写身份加载 + 两个测试
   （8 线程并发首启收敛到同一 did、截断文件仍能恢复）。
2. XimeChe `1c38c41` / libimedesktop `401dafd`：`xime-p2p` pin 同步升到
   `1eddeb6`。
3. daemon `clipboard_sync.rs`（`1d9ba0c`）：`peer_connected: bool` →
   `peers_online: HashSet<String>`，直连可用判断统一走 `p2p_online()`。

**验证**：workspace 测试全过（`clipboard_sync` 32 项，含新增换对端用例；
libximep2p 10 项）；两仓 `clippy --all-targets --all-features -D warnings`
干净；`cargo check --manifest-path crates/xime-setup/Cargo.toml --features
pair-page`（libimedesktop）通过。

**下一步**：
- 重新登录 Plasma 后确认双机同步仍正常（本机 loopback 已覆盖协议路径）。
- 待评估：`peers.json` 同样是 daemon（回写 `last_addr`）与设置程序（配对
  写入）两个进程 load→改→save，daemon 的整表覆盖会丢掉刚配好的设备。
  修法需要「save 前 reload 再合并本进程改动」，属上游 store 语义改动。

## 此前：剪贴板存储并轨到 xime.db（2026-11-17）
**剪贴板存储并轨到 xime.db（跟进 libimedesktop `cda319b`）**（2026-11-17）。

**背景**：libimedesktop 把剪贴板从 `clipboard.db` 迁进统一库 `xime.db`
（`xime-config::clipboard_store`，schema v7）。本仓 daemon 仍在写
`clipboard.db`，设置程序读 `xime.db`：设置页历史停在迁移快照，新复制的条目
永远不出现。迁移还会把旧库改名为 `clipboard.db.migrated`，而 daemon 已持有
该 inode，后续写入全落进改名后的文件 —— 全程无报错。

**改动**：
1. `xime-clipboard/src/store.rs` 改成转出 `xime_config::clipboard_store`
   （含 `init()` 单例，路径走 `default_db_path()`），删掉自建 schema/迁移/
   裁剪实现（约 -460 行）；`watcher`、`system_clipboard` 不动。
2. `xime-clipboard` 依赖从 `rusqlite` 换成 `xime-config`，`lib.rs` 去掉
   `default_db_dir()`；daemon `main.rs` 改 `store::init()` 无参。
3. 单测改为验证「两个独立连接共享同一库」（daemon 写 / 设置读的核心契约）
   与父目录自动创建；`clipboard_sync` 测试的临时库改名 `xime.db`。
4. 本机数据：备份 `~/.config/xime/xime.db.bak-20261117-202527` 后，把
   `clipboard.db.migrated` 里缺的条目补进 `xime.db`（1000 → 1002）。

**验证**：`cargo test --workspace` 135 项通过（含真实 P2P 环回），
`clippy --all-targets --all-features -D warnings` 干净，release 已安装。

**下一步**：
- 重新登录 Plasma 后确认：复制内容 → 设置页「剪贴板」能立刻看到；
  双机（设备互传）复制 → 对端面板与 Ctrl+V 都生效。

## 历史状态
**屏蔽语音输入，移除 sherpa-onnx**（2026-11-16）。

**背景**：libimedesktop 最新提交 `698547f` 把 `xime-speech` 的 sherpa-onnx 从
1.13.8 升到 2.0.1；本机访问 GitHub Releases 失败，`sherpa-onnx-sys` 的构建
脚本下载预编译包时直接 panic，`cargo check` 整条构建链中断。项目已决定本地
推理统一改用 candle（`xime-infer`），不再保留 sherpa。

**改动**：
1. libimedesktop 删除 `xime-speech`（唯一的 sherpa-onnx 消费者），从
   workspace members / default-members / README 同步移除；`xime-infer`
   （candle）保留。
2. XimeChe 移除 `xime-speech` 依赖；[speech.rs](crates/xime-daemon/src/speech.rs)
   换成占位实现——保留原来的 `SpeechEvent` / `SpeechState` / `toggle` /
   `drain_events` / `levels_snapshot` / `status_json` 契约，candle ASR 接入时
   只替换实现，wayland/daemon/setup 的接线不用重做。
3. **用户入口全部屏蔽**：设置页 `voice-page` 关闭；托盘「语音输入」菜单项、
   候选栏菜单 🎙️ 卡片、Ctrl+Alt+V 热键、听写模态分支、DBus
   `GetSpeechStatus` / `DownloadSpeechModel` / `DeleteSpeechModel` /
   `SelectSpeechModel` / `SpeechTestStart` / `SpeechTestStop` 全部移除。
4. 打包/CI/dev-install 不再要求 sherpa 运行库；daemon 的 rpath 去掉
   `$ORIGIN/../share/xime/lib`（该目录现已无内容）。

**验证**：`cargo check --workspace`、`clippy --all-targets --all-features
-- -D warnings`、`cargo test --workspace` 237 项全过；`cargo tree -p
xime-daemon` 无 sherpa-onnx。**待办**：candle ASR 接入后替换 `speech.rs`
占位实现，并随实现恢复设置页/托盘/候选栏入口。

## 此前：按键重复修复（2026-11-14）
**修复：按住方向键（左右）不能连续移动光标**（2026-11-14）。

**根因（实机日志确认）**：KWin 在 grab 期间**会**发重复按键——日志里
`key=105 state=Repeated` 每 ~40ms 一条；但 v1/v2 的 `pressed` 只匹配
`KeyState::Pressed`，`Repeated` 被当成**释放**转发给应用，所以按住方向键
只有首按移动一格，后续重复全被当成孤儿释放。KWin 的
`repeat_info(rate=0, delay=600)` 也印证了「重复由合成器负责」：rate=0 表示
客户端不需要自己重复。

**修复**：
- `Repeated` 按按下处理，并且**转发时保留 `state = 2`**：协议要求
  `zwp_input_method_context_v1.key` 的参数与 wl_keyboard 原事件一致；
  把 2 压成 1 会让客户端当成「同一个键又按了一次」而忽略，长按照样不动；
- 同时保留一个**兜底定时器**：若某个合成器只发 `repeat_info(rate>0)` 而
  不发 `Repeated`，daemon 按 rate/delay 自行重投；rate=0 时不动（KWin 属于
  这一类，由它自己的 Repeated 驱动，不会双发）。

**改动**：
1. `xime-wayland`：v1/v2 的 `InputMethodV1Data` / `InputMethodData` 保存
   `repeat_info`，`ImBackend::repeat_info()` 暴露给 daemon；没收到时用
   Wayland 常见默认 25 次/秒、600ms。`KeyEvent` 增加 `repeated` 字段，
   `forward_key` 改为传原始 state（v1 原样转发 2；v2 虚拟键盘只支持 0/1，
   压成按下）。
2. `xime-daemon/wayland.rs` 新增 `KeyRepeat` + `update_key_repeat`：
   - 真实按下（非修饰键、未被 IM 消费）开始计时，`rate` 换算间隔
     （上限 200Hz）、`delay` 限幅 1..5000ms；
   - 主循环每 1ms 检查，到点用**首按 serial + 递增 time** 重投一次
     `KeyEvent { pressed: true }`，走同一条 `handle_key_event` 管线，
     方向键、Backspace（非组合态）等会连续生效；
   - 修饰键不参与重复、也不打断已按住的键（Shift+方向键继续选择）；
   - 被 IM 消费的按下不重复（Ctrl+Space / 语音热键 / 面板导航重复投递
     会变成连续触发）；`rate = 0` 视为系统关闭重复；
   - 失焦、断连、重新激活时清空重复状态。
3. `xime-xkb::is_modifier_keysym`：过滤 Shift/Ctrl/Alt/Super/CapsLock/
   ISO_Level*，供重复逻辑判断。

**验证**：`cargo test --workspace` 243 项全过（新增 6 项：repeat_info
默认/更新、间隔与延迟限幅、按下/释放/切换键/修饰键不打断/被消费不重复）；
`clippy --all-targets --all-features -D warnings`、`cargo fmt --check` 干净；
dev-install 已装。**待实机**：重启 daemon 后按住左右方向键确认连续移动
（日志里应看到 `state=Repeated, pressed=true`，不再出现 `pressed=false`）。

## 此前：剪贴板同步接入（2026-11-11）

**接入：剪贴板同步的通道模型 / 系统剪贴板 / 自动模式**（2026-11-11）。

**背景**：libimedesktop 的剪贴板页已把「关闭 / 自动 / 同步插件 / 设备互传」改成
两个独立开关，配置从单选 `transport` 改为有序 `channels` 数组；libximep2p 也
补了公告角色、连上补发与发现阶段重读配对表。daemon 仍按旧契约读 `transport`，
选中「设备互传」会静默按插件跑；远端内容只进 `clipboard.db`，别的应用里
`Ctrl+V` 拿不到。

**改动**：
1. `SyncSelection` 增加 `channels`：`channels` 非空时完全以它为准，空时回退旧
   `transport` / `plugin_id`（存量配置行为不变）。新增 `SyncBackend::Auto`
   （直连 + 插件同时加载）：连上直连只走 P2P，掉线退回插件；装配失败时退化为
   可用的一侧，不再静默关闭。
2. 远端内容写回系统剪贴板：`xime-clipboard::system_clipboard`（arboard，Linux
   走 wl-clipboard-rs 的 data-control，懒初始化）。P2P 事件与插件 pull 统一经
   `apply_remote_text` 落库 + 写入；写回的 hash 进一次性回声窗口，watcher 再
   捕获到同一文本时不推回对端。
3. 插件通道 2s 定时拉取（对齐 Android），直连掉线立即拉一次；本地捕获更新
   `last_local_text`，直连恢复时由 `Event::Peer` 补推「断开期间复制」的内容
   （节点缓存里没有这条）。
4. `xime-p2p` 升到 `b19ecde`（公告角色 / 连上补发 / 发现重读 peers.json），
   `Cargo.lock` 从两份合并为一份。
5. 公告端口 UDP 47822 用 `SO_REUSEADDR` 共享：输入法常驻节点与设置程序
   「输入配对码」可同时监听。libximep2p `ca07a02` 已推送；workspace 的
   `xime-p2p` rev 指向它，libimedesktop 的 setup-lib pin 同步升到同一提交
   （`cda992c`），本地临时 patch 已移除。
6. `xime-setup` 的词典 `restore/export/import` 回调跟随 libimedesktop 改为
   `Result`（此前 `cargo build` 直接失败），DBus 失败原因会带回设置页。

**验证**：`cargo test --workspace` 全绿（clipboard_sync 31 项，含真实 P2P
loopback 的推送 / 回声 / 系统剪贴板 / 自动回退）；`clippy --all-targets
--all-features -D warnings` 干净；`cargo fmt --check` 干净。注意：本机
KWallet 锁着时插件配置加密会弹解锁框，测试需 `dbus-run-session -- cargo test`
（无 Secret Service 时降级明文，不阻塞）。

**仍缺**：
- **双机实测**：第二台设备配对、双向文本、断线重连、自动模式切换。
- 图片 / 文件同步仍不支持（本端只做文本，`supports_attachments=false` 语义）。
- 协议 v2 的 topic 消息（`Event::Message`）daemon 只忽略，未订阅。

## 此前：设备互传后端（2026-11-09）

**接入：剪贴板同步的「设备互传」（P2P）后端**（2026-11-09）。

**背景**：设置程序的「剪贴板」页早已能选「关闭 / 同步插件 / 设备互传」，
`clipboard_sync.toml` 也会写出 `transport = "p2p"`，但 daemon 的
`SyncSelection` 只有 `enabled` / `plugin_id`（serde 静默忽略 `transport`），
选中互传后仍按插件模式跑——没有插件就什么都不做，且无任何日志。

**改动**（`crates/xime-daemon/src/clipboard_sync.rs`）：
1. `SyncSelection` 增加 `transport`，缺省 `plugin`（老配置必须维持插件行为，
   默认 p2p 会让存量服务器用户升级后静默停同步）；与 setup 的
   `ClipboardSyncConfig` 字段名/取值完全对齐。
2. 后端收成显式枚举 `SyncBackend { Off, Plugins(..), P2p(..) }`：
   `scan_backend()` 按配置二选一，P2P 走 `p2p/identity.bin` +
   `p2p/peers.json`（与设置程序 `p2p_dir()` 同一目录，各算各的就会出现
   「设置里配对成功、输入法认为没配对」）。
3. 桥线程由阻塞 `recv()` 改为 `recv_timeout(200ms)` + 每轮
   `Node::poll_event()`（`xime-p2p` 是轮询式接口，入站内容不会自己变成
   `SyncMessage`）；切后端时 `Node::shutdown()` 释放 47821/47822。
4. 回声抑制复用 `last_pushed_hash`；新增 `last_local_text` + `peer_connected`：
   `Node::set_clipboard` 在无连接时直接丢指令，所以对端连上后补推一次最近内容
   （「先复制、后连上」也能同步）。
5. **配置热重载**：setup 改完配置只写文件、不通知 daemon，桥线程每轮比
   `clipboard_sync.toml` 的 mtime，变了就重选后端——否则要重启输入法才生效。
6. 依赖：workspace 增加 `xime-p2p`（git libximep2p，rev `bdf5f39`，与
   libimedesktop 的 pin 一致，cargo 才能合并成一份）。

**验证**：19 个 `clipboard_sync` 测试全过，其中两个是**真实 P2P 环回**
（本机起一对已配对节点，走 Noise IK 握手 + 加密帧）：A 推 `p2p hello` →
B 的 `clipboard.db` 收到；A 不收录自己的推送；另测配置 mtime 变化触发重载、
`transport = "p2p"` 时不再加载插件。`cargo test --workspace` 223 项通过，
`clippy --all-targets --all-features -D warnings` 干净。release 已装。

**仍缺**（下一个功能点）：
- **系统剪贴板写入**：远端内容目前只进 `clipboard.db`（面板/候选可选用），
  没有 `data-control` 的 `set_selection`，所以「另一台复制、这边 Ctrl+V」
  还不成立——这是 P2P 可用性的最后一块。
- 双机实测（P4）：需要第二台设备配对后才能验。
- `identity.bin` 首次生成的并发竞争：daemon 与 setup 同时首启时可能各生成
  一份，后写覆盖先写，导致配对身份错位（概率低，未处理）。

**此前：修复安装脚本写死 `target/release`**（2026-11-09）。

**现象**：`./dev-install.sh` 编译完成后报
`install: 对 'XimeChe/../libimedesktop/target/release/xime-sync-server' 调用 stat 失败`。

**根因**：`~/.cargo/config.toml` 设了全局 `[build] target-dir = /home/kkch/.cargo/target`，
所有 Rust 项目的产物都落在那里，而 `dev-install.sh` / `install.sh` /
`packaging/stage.sh` 一律按 `<repo>/target/release/...` 取文件。

**修复**：三个脚本都改成先用
`cargo metadata --format-version 1 --no-deps --manifest-path <manifest>` 读
`target_directory`（该字段已包含配置解析结果），读不到才回退 `<manifest 同级>/target`；
`dev-install.sh` 分别解析本仓与 libimedesktop 两套（同步服务端在后者）。
语音运行库的 `sherpa-onnx-prebuilt` 查找同步改为 `$TARGET_DIR` 下。

顺带修掉两个同源问题（都在全新机器上必现）：
- `dev-install.sh` / `uninstall.sh` 调 `kwriteconfig5`：Plasma 6 只装
  `kwriteconfig6`，`set -e` 下脚本在"安装其实已成功"之后仍以失败退出。
  改为按 `kwriteconfig6 → kwriteconfig5` 探测，都没有则打印手工设置提示。
- `install.sh` 的提示文案跟上（`kwriteconfig6`，并说明 Plasma 5 用 5）。

验证：`./dev-install.sh` 全流程跑通（4 个二进制进 `~/.local/bin`，语音库 7 个 .so
进 `~/.local/share/xime/lib`，kwinrc 写入 `VirtualKeyboard=xime-launcher.desktop`）；
`packaging/stage.sh /tmp/xime-stage /usr` 成功 stage 38 个文件；
`PREFIX=/tmp/xime-prefix ./install.sh` 通过；四个脚本 `bash -n` 干净。

**此前：libsqlite3-sys 链接冲突导致依赖解析失败**（2026-11-09）。

**现象**：`cargo build` / `cargo update` 直接失败，报
`libsqlite3-sys links to the native library sqlite3, but it conflicts with a
previous package`。

**根因**：`libimedesktop` 的 `xime-config` 已升级到 `rusqlite 0.41.1`
（`libsqlite3-sys 0.39.x`），而本仓 `xime-clipboard` 仍钉着 `rusqlite 0.32`
（`libsqlite3-sys 0.30.x`）。`libsqlite3-sys` 声明了 `links = "sqlite3"`，
依赖图里只允许一份，二者无法共存。

**修复**：
1. `xime-clipboard` 的 `rusqlite` 升到 `0.41.1`（features 仍为 `bundled`），
   Cargo.toml 里加注释说明与 `xime-config` 必须同版本；`store.rs` 的
   `Connection`/`params!`/`OptionalExtension` API 在 0.41 无破坏性变化，
   13 个既有测试全部通过。
2. 顺带修掉本地 `libimedesktop` 新版 `AppMetadata` 新增字段导致的编译错误：
   `xime-setup` 与 `xime-daemon` 补上 `settings_name` / `subtitle` /
   `tagline` / `homepage`（此前 `cargo update` 拉取新 git 提交后暴露）。

验证：`cargo build` 通过，`cargo clippy --all-targets --all-features -D warnings`
仅剩 `libimedesktop` 内部 `Nonce::from_slice` 的弃用告警（外部 crate，非本仓），
`cargo test -p xime-clipboard` 13 passed。

**此前：修复修饰键转发把系统级 Ctrl 卡死**（2026-10-27）。

**现象**：用户报"一切换到这个输入法，所有操作都带有 Ctrl 按下效果"。

**根因**：上一轮为修终端 Ctrl+C，在 daemon 里加了 `forward_modifiers`，
但用了两个错误设计：
1. 全局单值缓存 `Option<u32>` 记录"上次转发的修饰态"。KWin 会为多个
   窗口**同时**保留多个 `zwp_input_method_context_v1`，于是 Ctrl 的"按下"
   发给窗口 A、"松开"发给窗口 B，A 那侧永久残留 Ctrl 按下态。
2. 转发被门控在 `should_forward_key` 里——Rime 消费按键时整段跳过，
   修饰态变化直接丢失。丢一次"松开"就永久卡住；鼠标点击不产生按键
   事件，永远纠正不回来，只能重启 daemon。

**修复**：`im_v1.rs` 的 `wl_keyboard::Event::Modifiers` 分支里**收到就转发**，
不缓存、不判断、不看按键是否被转发。这是 fcitx5 的做法
（`waylandimserver.cpp::modifiersCallback` 直接 `ic_->modifiers(serial_, …)`，
并 `FCITX_UNUSED(serial)` 忽略回调自带 serial，一律用 commit_state 的
`serial_`）。一对一镜像合成器真值，状态天然收敛。

daemon 侧不再调用 `ImBackend::forward_modifiers`（方法保留但不可用）。

**未修的已知问题**：
- 多 context 共享单个 `state.serial`：KWin 为每个窗口各建一个 context，
  `commit_state` 是两条独立序列（实测 1494 : 902 交替），后写覆盖先写，
  约一半 `commit_string` 可能带错序列号被客户端丢弃（偶发选词不上屏）。
  正确修法要按 context 建索引，属结构性改动，未做。
- Alt+Tab 时 KWin 在 1ms 内连发多轮 ACTIVATE/DEACTIVATE，而 v1 的
  `grab_keyboard` 无 release、`context` 无 destroy，每次重复 grab 都在
  合成器侧留孤儿（全天 ACTIVATE 454 : DEACTIVATE 224）。客户端无解。
- 多 context 下修饰态仍是"最近活跃 context"接收，未按 context 隔离。

验证：`xime-wayland` 18 测试通过，`clippy --workspace -D warnings` 干净，
release 已装（md5 `09e0c693…`，上一版 `xime-daemon.broken9`）。

此前已完成：退出拆 IM 连接、禁止双 IM 连接、librime ABI 重编译
（均 2026-10-26）、Ctrl 快捷键被 Rime 吞掉（2026-10-23）。

## 本次变更（2026-10-23）：Ctrl 快捷键被输入法吞掉

**现象**：用户反馈"输入法好像占用了 Ctrl，所有 Ctrl 快捷键都失效"。

**根因**（用户日志 + 探针双重实锤）：
- `~/.config/xime/rime/default.custom.yaml`（来自 rime-wubi 上游）带 rime-prelude 的
  emacs 键绑定：`{ when: composing, accept: Control+a, send: Home }`，同组还有
  `Control+e/v/p/n/b/f/d/k/h/g`、`Alt+v`。
- 探针 `cargo run -p xime-daemon --example key_probe`：非组合态 Ctrl+A
  `consumed=false`，**组合态 `consumed=true`**。
- 用户日志 22:41:05：`keysym=97, modifiers=4` → `Rime result: true` → 老逻辑
  "被 Rime 消费就不转发"把事件吃掉，应用根本收不到 Ctrl+A。
- 对照 fcitx5-rime（`rimestate.cpp`）：它也是 `process_key` 返回 true 就
  `filterAndAccept()`，**没有** Ctrl 特判——差别只在它的默认配置里没有这组 emacs
  绑定。所以这不是"fcitx5 有魔法"，是配置差异。

**修复**：
- `should_forward_key` 增加 `system_shortcut`：带 Ctrl/Alt/Super 的组合键
  **一律**转发给应用（Alt 只算 Mod1，AltGr=Mod5 不受影响），Rime 仍可处理但不能独吞。
- `handle_ctrl_key`（按住 Ctrl 显示字根窗）不再消费 Ctrl 键本身，改成纯显示层。
- 新增两个单元测试：系统快捷键必转发（含释放）、`is_system_shortcut` 位判定。

**验证**：daemon 73 个单元测试通过；`clippy -D warnings`、`fmt --check` 通过；
探针复现并解释了根因。真机需要重新安装后验证（组合态按 Ctrl+A/C/V，且应用能收到）。

## 本次变更（2026-10-23）：多发行版打包

**目标**：发版时除 .deb 外，同时产出 RPM、Arch 包、便携 tarball 和源码包，
让各发行版用户不必自己编译。

**做法**：
- 新增 `packaging/stage.sh`：唯一安装布局脚本（.deb 仍走 cargo-deb，保持已验证
  的产物不动）；语音运行库从 `target/release` 收集到 `$PREFIX/share/xime/lib`，
  缺失时直接报错不静默出坏包，`XIME_SKIP_SPEECH=1` 可跳过。
- `packaging/rpm/xime.spec`：Fedora/RHEL/openSUSE 源码构建（含 suse 的 librime1 分支）。
- `packaging/arch/{PKGBUILD,xime.install}`：AUR 可直接用；rime-wubi 子模块在
  `prepare()` 里单独拉取，`post_install` 刷桌面/图标缓存并打印 KDE 启用提示。
- `.github/workflows/release.yml` 重构为 source / deb / rpm / arch / release：
  rpm 在 `fedora:latest` 容器、arch 在 `archlinux:base-devel` 容器里**原生编译**；
  arch job 还会 `pacman -U` 装一遍并用 `ldd` 验证 daemon 能按 rpath 找到
  随包分发的语音库，同时生成 `.SRCINFO` 打成 `xime-<ver>-aur.tar.gz`；
  rpm job 同样装一遍验证。支持 `workflow_dispatch` 手动试跑（不创建 Release）。
- 版本号以 tag 为准，并校验与 `Cargo.toml` 一致；源码包带子模块
  （GitHub 自动生成的源码包不含 rime-wubi，rpm/arch 构建依赖它）。
- 补了 deb 缺失的运行库依赖（libwayland-client0 / libdbus-1-3 / libbz2-1.0）。

**验证**：`stage.sh` 在临时目录做了 dry-run（正常布局、自定义 prefix、跳过语音、
缺二进制、缺语音库五种路径）；workflow YAML、PKGBUILD、install 脚本 `bash -n` 通过。
容器内的 rpm/arch 构建没法在本机验证（本机是 Debian，无 rpmbuild/makepkg），
只能等 CI 跑。

**未做**：Flatpak/Snap（沙箱拿不到 KWin 传的 WAYLAND_SOCKET fd，架构冲突）、
Alpine（sherpa-onnx 只提供 glibc 预编译库）、Nix flake（需要固定 hash，暂无 nix 环境）。
详见 `packaging/README.md`。

## 本次变更（2026-10-11）：dispatch 永久阻塞修复（按键黑洞根治）

**现象**：用户报"一些 app 里 Ctrl+A 无法全选文本（Android Studio logcat
页）"。排查链：Android Studio 为 Flatpak 原生 Wayland 客户端（无 DISPLAY、
wayland socket fd 实锤）；librime 探针（examples/key_probe.rs）实锤非组词
态 Ctrl+A **不**被消费（组词态被 emacs 绑定消费是 `when: composing` 设计）；
daemon 日志 7.5 小时零输出（连 ReloadStyle 必产的 INFO 都没有）→ Deploy
探针无桌面通知 → **gdb 栈实锤 wayland 线程卡死在
`roundtrip() → blocking_read()`**。

**根因**：KWin 侧停止应答后 wayland socket 不报错，阻塞 roundtrip 永久
挂起；主循环冻结 = 按键处理/DBus 命令/语音事件全停；IM 激活窗口的键盘
grab 把按键吸进黑洞。2026-10-05 的断连自愈只覆盖 dispatch **返回 Err** 的
场景，"dispatch 永不返回"是自愈的盲区。

**修复**（DECISIONS.md 2026-10-11 详述）：`dispatch_events` 三段式
（v1/v2 同构）——flush + dispatch_pending → prepare_read + poll(fd, 0)
+ read_events（0 超时保 1ms 按键延迟）→ 每 1s 发 `wl_display.sync`、
2s 未 ack 判楔死返回 Err，交 HealScheduler 走既有恢复链。新增
`Dispatch<WlCallback>`（done 事件清探针标记；done 是析构事件无需 destroy）。

**验证**：213 tests 全过、clippy -D warnings 全绿；真机重启后 Context
事件持续流入（serial 递增）、探针周期零误报；下次楔死会在 error 日志留
"connection wedged" 现场可取证。`log_level: debug` 已临时写入用户
xime.custom.yaml 供复测取证（排障后可关）。

## 本次变更（2026-10-11）：语音输入交互层（悬浮频谱 + 托盘/快捷键入口）

用户需求：语音转文本不该只有候选栏反馈，要有独立交互——托盘/组合键开启，
屏幕中间偏下显示半透明频谱悬浮层表示正在语音中，快捷键开关。

- **悬浮层绘制**（xime-ui/src/voice.rs 新模块）：固定 440×72 半透明圆角
  面板（SDF 背景 alpha 进预乘通道，`paint_rounded_panel_alpha` 变体，整体
  0.78 不透明度）；24 根镜像频谱条（主题高亮色，预乘实心矩形逐像素 over，
  `blend_solid_rect`）；iced 文本（🎙️ + partial 文本 + 「Ctrl+Alt+V 结束」
  状态行）；几何常量绘制/命中/单测同源（voice_bar_rect/text_zone_x）。
  `examples/voice_snapshot.rs` 渲染亮/暗 PNG 目检（注意：预乘数据被 PNG
  查看器当直通 alpha 显示会整体偏暗，真实合成器解释正确）。
- **音频电平**（speech.rs）：worker 每块（1024 样本 ≈ 64ms）算 RMS →
  增益 ×10 + 静音地板 + 衰减平滑（余音渐收）→ 共享环形缓冲
  （LEVEL_BARS=24 ≈ 1.5s 历史）；`levels_snapshot()` 左补零供悬浮层滚动。
- **悬浮层 surface**（im_v1.rs）：第二个 `zwp_input_panel_surface_v1`，
  `set_toplevel(output, center_bottom)` 钉屏幕底部居中（v1 协议唯一位置
  枚举；keyboard surface 只在 text-input 激活时显示，与语音会话的存活
  条件天然一致）；专属 buffer/pool 逐帧整幅重绘（~30fps 节拍，
  VOICE_FRAME_INTERVAL=33ms，事件间也滚动/衰减）。v2 无面板协议 →
  `supports_voice_overlay()==false` 回落 P10 候选栏实时反馈（trait 默认
  实现，v2 零改动）。
- **入口三路 + 停止四路**：托盘菜单新增「语音输入」（DBusMenu id 7 →
  `MenuAction::ToggleSpeech` → `DaemonCommand::ToggleSpeech`；IM 未激活时
  拒绝并桌面通知——commit 需要 text-input 上下文，盲录只会丢文本）；
  快捷键 Ctrl+Alt+V（IM 激活时键盘路径拦截，`is_voice_toggle_hotkey` 纯
  函数 + 测试；硬编码绑定，配置化等 libimedesktop hotkeys 缺键继承语义修复
  后一并做）；候选栏 🎙️ 卡片（原有）。听写中模态：Esc = 停止收尾，其余
  按键吞掉（孤儿释放抑制）；点击悬浮层 = 停止（im_v1 指针 Enter 判别
  来源 surface，`PointerEvent` 新增 `on_voice` 字段）。
- **失焦/停用清理**：deactivate、Ctrl+Space 停用、重新激活三处统一
  `speech::clear_events()`——会话收尾的 Committed 不允许迟到投递到下一个
  焦点窗口（A 窗说的话上屏到 B 窗）；电平缓冲一并清空（旧条形不滚入
  新会话）。语音会话进入时清组合/面板/候选栏（模态，不与上屏交织）。
- **验证**：213 tests 全过（+6：电平环形缓冲/归一化/快捷键判定/悬浮层
  渲染冒烟/几何）；clippy -D warnings 全绿；dev-install 真机重启，daemon
  经 launcher fd 连上（v1 路径），Speech bridge 初始化无错误。
  **待用户实测**：悬浮层 KWin 实际定位效果、说话时频谱动感、partial
  文本显示、托盘/快捷键/🎙️/点悬浮层四种启停路径。

## 本次变更一（2026-10-07）：面向分发的日志改造

- **log_level 配置项**（libimedesktop b955ba5）：`xime.yaml` 设
  `log_level: debug` 即可让自家 crate 出按键级日志——此前用户无法给
  DBus 激活进程设 RUST_LOG，"按键没反应"类问题无法从用户日志取证。
  三方库固定 info（cosmic_text 每帧 debug 会拖慢按键线程）；RUST_LOG
  优先且不被 ReloadStyle 热重载冲掉（不注册句柄）；ReloadStyle 触发
  热生效。libimedesktop 新增 `atomic_write`（见变更二）。
- **panic hook**：panic 落文件日志（DBus 激活进程 stderr 用户看不到；
  non_blocking 暴死丢缓冲），默认 hook 保留（journal 侧）。
- **启动日志带版本号**，用户提交日志可对版本。
- 测试：xime-config +3（级别解析/合并优先级/序列化）、daemon +1
  （过滤器规格可解析且三方库固定 info）。

## 本次变更二（2026-10-07）：全仓深度审查修复（5 个并行审查 + 修复）

审查发现并修复 7 个 P1 与一批 P2，全部经调用方/被调方核实后修改：

**XimeChe**
- [P1] xkb 修饰键索引错位（context.rs）：alt 用索引 1（实为 CapsLock）、
  super 用 3（实为 Alt）——CapsLock 开启时空格兜底误拦、字根窗误隐。
  按 XKB 固定序改为 alt=3(Mod1)、super=6(Mod4)。
- [P1] 托盘 Exit 退出竞争（main.rs）：Exit 后主线程 break 返回 → libc
  exit() 撞 librime 静态析构段错误，抢在 wayland 线程 _exit(0) 之前。
  改为循环后永久挂起。
- [P1] 菜单按钮命中几何失配：命中假设 [W-36,W)，实际画在 [W-48,W-12)
  （容器 [0,12] 内边距），窄栏（W 钳 320 而命中传未钳制宽）整个按钮
  点不中。命中公式与 iced_view 共用 CANDIDATE_BAR_H_PADDING，daemon
  传钳制宽度；+测试锁定"画得出来必须点得到"。
- [P1→修] redeploy 会话句柄顺序（rime.rs）：finalize 后才 drop 旧会话
  （赋值先求值右值），SessionId 即堆地址，可能 destroy 新会话 → 静默
  失灵。改为 take+drop 先于 finalize。
- [P2] 失活/Ctrl+Space 停用不清 candidate_cache：语音结束 redraw 会把
  A 窗候选栏复活到 B 窗。两处补清缓存。
- [P2] quick_send 接管态 Escape/方向键/Tab 的按下未记 consumed_presses，
  释放孤儿转发给应用。补 insert。
- [P2] quick_send.rime_count 未按 candidate_count 钳制：数字键会去选
  没显示的候选。钳制后存。
- [P2] Ctrl 释放恢复候选不裁剪不回写缓存：复用主渲染钳制 + 回写缓存。
- [P2] im_v1 Context Reset 被忽略：应用侧 reset（地址栏 Esc）后组合
  残留，commit 插进已重置上下文。置位 pending，daemon 轮询清理。
- [P2] 每键两次 RimeGetContext/get_input 全量拷贝：只在空格路径做。
- [P2] 词典操作重建会话后托盘不同步：新增 sync_tray_after_session_
  rebuild，SelectSchema 一并复用。
- [P2] sni 每次读 icon_pixmap 新建 FontSystem（全量扫描字体目录 ×3
  尺寸 ×每次中英切换）：全局缓存。
- [P2] blend_over 直通公式处理预乘数据（AA 边缘二次乘 alpha）：改
  premultiplied-over，+测试。
- [P2] im_v2 handle_unavailable 不清 candidate_surface：解锁后候选窗
  永不再现。补清理。
- [P2] 剪贴板 >1MiB 截断入库：多读 1 字节判超限整条拒绝；offer proxy
  drop 不发 destroy（每次复制泄漏合成器对象）：补 destroy()。
- [P2] dbusmenu 两个分隔线同 id=2：第二个改 6。
- [P2] schema_dict 缓存命中路径整读码表比签名 + 全量 clone：改 stat
  判定 + 借用过滤只 clone 命中子集。
- [P2] custom_phrase/recent_usage/speech 配置非原子写：统一走
  libimedesktop `atomic_write`（tmp+rename，0600）。
- [P2] speech：命令 drain 丢弃模型管理命令 → 回灌队列；删除守卫漏
  Loading → 改 state != Idle 拒绝；模型 id 未清洗拼路径 → sanitize；
  下载检查与占位 TOCTOU → 同锁内占位。

**libimedesktop**
- [P1] 插件 Promise settle 自旋不查 deadline：永不落定的 Promise 绕过
  全部超时机制忙等宿主线程。循环内补 deadline_expired。
- [P2] 沙箱 eval/Function 可经 Function.prototype.constructor 绕过：
  bootstrap 拆掉原型 constructor。
- [P2] 新增 `atomic_write`（xime-config）并应用到 config save、schema
  清单/宿主配置/插件配置与注册表等读-改-写路径（崩溃不再留半截文件）。
- [P1] setup http_client 无超时（reqwest blocking 默认总超时 30s）：
  133MB 模型/大备份必败。改 connect_timeout 30s + 总超时禁用。
- [P1] download_file 直写最终路径、失败不清理：改 .part + rename +
  失败清理。
- [P1] sync-server WS/SSE 把 broadcast Lagged 当服务停机踢客户端：
  Lagged 继续推流；SSE 先订阅广播再补发历史（闭合丢事件窗口，靠
  seq 去重）；WS binary 帧按 max_frame_size 复核（默认 64MiB 可绕过）。
- [P2] 含明文密码配置先 0644 再 chmod：改 0600 一步创建（两处）。
- [P2] delete_market_package 无下载/安装守卫：补齐。
- [P2] start_op 后台线程 panic 卡死 busy：catch_unwind 落结果。
- [P2] sync-store tmp 名仅 PID 并发互踩：加进程内原子计数。
- [P2] rime_deploy 复制失败静默 + 每启动整文件读比对：失败收集并
  warn 上报；(len,mtime) stat 短路（filetime 保留源 mtime）。
- [P2] xime-sync-domain Storage trait 新 clippy double_must_use（宏
  展开问题）：allow 修复（工具链更新导致的既有失败）。

**审查通过未动的已知设计**：1ms 轮询主循环、roundtrip dispatch、
block_on 托盘调用、单目录模型、clean_exit _exit(0)、launcher 看门狗。

**遗留（有意未修，需独立功能点/更评估）**：
- 每键 SHM buffer 全量重建（memfd+ftruncate+mmap，尺寸未变可复用）
- 每键候选栏 3 次完整 iced layout（measure/draw/candidate_width）
- sync-service SQLite 写在 async 上下文且持全局锁（spawn_blocking）
- 插件 push_backup 以 JSON 数字数组过桥（>2-3MB 触发 QuickJS OOM，
  应改 base64）；librime Context 的 &str 逃逸为 'static（当前调用方
  均安全，改 owned 是 API 重构）；merge_configs 的 style/hotkeys 缺键
  继承语义（改 Option 涉及 setup 保存流）
- xime-setup `sidebar_probe` 探针测试需 `--features voice-page` 才过
  （预先存在，与本批改动无关）

**验证**：两仓库 clippy -D warnings 零警告；XimeChe 203 测试全过；
libimedesktop 触及 crate 89 过 1（即上述预存探针）。真机回归项：菜单
按钮点击、CapsLock 场景空格/字根、托盘 Exit 无 coredump、语音中切窗。

## 本次变更（2026-10-07 早）：托盘中英状态同步修复

## 本次变更（2026-10-07）：托盘中英状态同步修复

用户报告"托盘里的中/en 有时候不变"。排查发现两条托盘状态与 Rime 实际
模式脱节的路径，均为状态机缺陷（非事件循环阻塞——2026-09-25 已用按键级
日志实锤 block_on 不冻结）：

- **Ctrl+Space 停/启循环后托盘卡 en**：停用分支把托盘设为 English（"直通"
  占位）但不动 `last_ascii_mode` 和 Rime ascii_mode；启用分支什么都不做。
  停/启一轮后托盘停在 en，而后续按键只在 ascii **变化**时刷新托盘，永远
  纠正不回来。修复：启用时读 Rime status，无条件按实际模式恢复托盘并同步
  `last_ascii_mode`（wayland.rs Ctrl+Space 分支）。
- **托盘菜单切方案后托盘不同步**：SelectSchema 只更新方案菜单 ✓，新方案
  回到默认中文时托盘停留旧显示。修复：切完后读 status，变化才刷托盘。
- 顺带把 ascii→托盘映射抽成 `tray_mode_for()`（键事件路径/ToggleMode 外
  的所有更新点共用）+ 单测 `test_tray_mode_for`。

**语义澄清**：Ctrl+Space = 启停整个 IM（fcitx 风格，停用=按键直通）；Shift
= 中英切换（Rime ascii_composer `Shift_L/R: commit_code`）。托盘更新链路 =
`process_key` 后读 `status.is_ascii_mode` 与缓存比对，变化才 set_mode。

**验证**：clippy -D warnings 零警告；xime-daemon 65 测试全过（+1）。
**已知未修**：IM 未激活（QQ/Chromium 138 不 enable text-input）时 Shift/
Ctrl+Space 本就收不到事件——那是 KWin 激活链路问题，托盘点击 forceActivate
是既有恢复通道，不属本次范围。

## 本次变更（2026-10-05）：断连死锁与退出崩溃修复

诊断结论（coredump + journal + KWin 源码取证）：
- **断连死锁**：daemon 与 KWin 的 Wayland 连接会静默断开（复制时最易
  触发——应用 disable text-input → KWin deactivate 的竞态窗口），此前
  dispatch 错误只打 debug 日志，conn=None 后永久干等 launcher 重传 fd；
  而 launcher 收完 fd 就 sleep 永不退出，KWin 看 launcher 活着就不重拉
  → 死锁，用户只能去设置里切换输入法恢复
- **KWin 侧约束**（源码实锤）：KWin 只在 IM 客户端 **CrashExit** 时重拉
  launcher（干净退出不重拉）；20 秒内崩溃计数到 5 则 stopInputMethod
  永久停用，计数器无崩溃 20 秒清零
- **Shutdown 段错误**：每次 DBus Shutdown 的 exit(0) 都在 librime 静态
  Service 析构（CleanupAllSessions → ConcreteEngine 释放 Translator）
  时 SIGSEGV，"正常退出"实际全是 CrashExit

修复内容：
- **可见化**：dispatch 错误升 error 落文件日志、handle_unavailable 升
  warn、启动日志带 pid、命令通道断开升 error
- **daemon 自愈**：HealScheduler（首次断连 1s 后动作，自愈杀 launcher
  间隔固定 25s > KWin 20s 清零窗口，永不触发崩溃保护）；断连后先试
  standalone 直连，失败则 pkill -TERM 滞留 launcher 逼 KWin 重拉传新 fd；
  启动后 fd 迟迟不到的死等也纳入自愈
- **launcher 看门狗**：每 3s 查询 org.xime.Xime 在总线上的存活，连续
  3 次消失（约 9s）后 SIGKILL 自杀——必须被信号杀死（CrashExit）KWin
  才会重拉；新 launcher 经 DBus 激活重建 daemon，daemon 崩溃也能全链
  自动恢复
- **clean_exit**：Shutdown/通道断开改为 sleep 150ms（排空 non-blocking
  日志）+ libc::_exit(0)，跳过 librime 静态析构，退出码回到干净的 0

验证：clippy -D warnings 零警告；xime-daemon 64 测试全过（含 4 个
HealScheduler 节奏测试）；实机演练「DBus Shutdown → 无 coredump →
看门狗自杀 → KWin 重拉 → DBus 激活新 daemon → fd 重连」整链恢复。


## 本次变更（2026-10-04）：P10-M2 模型管理归位设置程序

用户指正：候选栏 🎙️ 不该做模型下载——模型管理归 setup（扩展商店
基建所在），候选栏未就绪时只提示引导。重构为「daemon 数据源 + setup
镜像 UI」：
- **speech.rs 全局化**：SpeechBridge 拆成全局 statics（CMD_TX/EVENT_RX/
  VIEW），DBus 线程与 wayland 主循环共享；模型操作命令 DownloadModel/
  DeleteModel/SelectModel（下载在独立线程，134MB 不阻塞 🎙️）；选中
  模型持久化 ~/.config/xime/speech.json；**模型目录对齐 setup 的
  models_dir 约定 ~/.config/xime/models**（已迁移已下载模型）
- **候选栏去下载**：🎙️ 点击时模型未就绪 → 桌面通知「请打开设置程序的
  「语音转文本」页下载」；SpeechState::Downloading/Shutdown 死代码清理
- **DBus 新增 6 方法**：GetSpeechStatus（JSON 快照，字段逐字对齐
  speech_models::SpeechServerStatus）/ DownloadSpeechModel /
  DeleteSpeechModel / SelectSpeechModel / SpeechTestStart / SpeechTestStop
- **libimedesktop**：voice 页解除 Windows 门控（voice-page feature 即可；
  WinRT 听写保持 windows 双门）；SpeechServerStatus/Entry 补
  Deserialize；**librime-sys2 rpath 合并单条**（lld 下多条 -rpath 互相
  覆盖——曾致 daemon 链接系统 librime 启动崩溃，含 $ORIGIN 语音库位）
- **xime-setup 薄壳**：voice-page feature + 6 个语音回调注入（zbus
  blocking → daemon DBus，对齐现有 fn 指针模式）
- **验证**：GetSpeechStatus 快照（model_ready 命中）、未下载模型选择
  被拒、speech.json 持久化往返；194+25 tests / 两仓 clippy 全绿

## 本次变更（2026-10-04）：P10-M1 语音转文本核心链路

- **依赖**：workspace 引入 libimedesktop 的 xime-speech（patch 到本地）；
  daemon 增 reqwest(blocking)/tar/bzip2/libloading
- **crates/xime-daemon/src/speech.rs**（新）：
  - 模型管理：首次使用自动下载 ModelScope tar.bz2（UA 必带，ModelScope
    403 掉无 UA 客户端）→ 解压递归找四文件归位 → 校验
    `~/.local/share/xime/models/<id>/`（默认 x-asr-480ms-zh-en-punct-int8
    中英混输带标点 133.9MB）
  - 采集：内嵌 dlopen 绑定 pa_simple_new/read/free（16kHz mono s16ne，
    PipeWire 兼容；构建零系统依赖，缺失给可读错误）
  - 会话：单 worker 独占 StreamingRecognizer（非 Send 共享语义），
    命令进/事件出信箱；端点检测断句自动上屏；SpeechBridge 全 &self
    （内部可变性），主循环 drain_events 消费
- **接线**：🎙️ 卡片点击 = toggle（面板收起让位候选栏反馈）；听写中
  候选栏显示「🎙️ partial」实时文本；下载/装载进度同通道；Committed
  经主循环 commit_string 上屏；**听写中点菜单按钮 = 停止**；失焦自动
  停止；Error 走桌面通知兜底
- **运行库安装**：daemon rpath 加 `$ORIGIN/../share/xime/lib`；
  dev-install.sh 从 sherpa 构建缓存拷 libsherpa-onnx-c-api.so/
  libonnxruntime.so 到 ~/.local/share/xime/lib（ldd 验证命中）；
  系统包（xime-pack）同布局适用
- **验证**：模型下载→解压→四文件校验端到端通过；sherpa 装载 1.85s；
  193 tests（+3 speech）/ clippy 全绿；examples/model_setup.rs（CLI
  装模型）与 panel_snapshot/color_probe 同存供回归
- **待实机验证（需用户）**：麦克风实际说话的识别质量、端点断句体验、
  采集设备选择（默认源）

## 本次变更（2026-10-01 深夜）：候选栏面板完全重写（分支 panel-ximeyao-rewrite）

背景：用户反馈"候选栏菜单功能和 Windows 行为和 UI 都不一样"，要求**完全
重新移植，功能存在也要重新看**。旧实现（SearchPanel 搜索式表情面板 +
ListPanel 列表面板）整体废弃，按 XimeYao 现状重写：

- **xime-ui/menu.rs**（全新）：`PanelPage` 路由（Menu/Clipboard/QuickSend/
  Emoji/Symbol）、6 卡片菜单（📋🚀😀🔣🎙️⚙️）、列表子页（6 行/页 40 字截断
  + 编码列 + 翻页条）、网格子页（8×4 + 底部标签栏 表情 1 行/符号多行 9 列、
  最近使用标签）、`panel_hit` 纯函数（绘制与命中同一几何）；几何常量 1:1
  对齐 XimeYao（PANEL_HEADER_HEIGHT=36 等）
- **xime-ui/iced_view.rs**：draw_panel 按页渲染（页头返回钮/卡片页/列表页/
  网格页/标签栏/翻页条/品牌条）；neutral_row_bg 修复为主题色混合（原硬编码
  白底，暗色主题下错误）
- **xime-wayland**：ImBackend trait 换成 `show_panel(page,list,grid)`/
  `hide_panel()`，v1/v2 高度按页计算、宽度不小于 PANEL_MIN_WIDTH
- **xime-daemon**：PanelState{Closed,Open(page)} + PanelData 权威状态；
  open_panel_page（进页 reload 一次数据：剪贴板开页 pullOnce、表情重载
  插件、符号内置表）/ refresh_grid_cells / close_panel / load_panel_list；
  按键语义对齐 XimeYao 桌面（Esc 关、`;` 上屏分号面板保持、可打印键收起
  继续输入、修饰键不收起）；**`;` 中文态无组合时打开表情页**（重写中曾
  丢失，已从 main 恢复并补上 ascii/组合态门控）；网格点击上屏 + LRU
  recent_usage（32 条，JSON 落盘）+ 面板保持打开
- **测试**：menu.rs 几何/翻页/命中、daemon refresh_grid_cells 联动翻页/
  切标签；全仓 183 tests 通过，clippy -D warnings 干净
- **插队核对项核对结果**：「剪贴板拉取内容不入历史」代码已解决
  （handle_pull → upsert_and_trim 入库 + 回声抑制）；「中文态 Shift+符号键」
  维持待实测（rime-wubi 子模块已带 Shift 保持 commit_code 修复）

## 上次变更（2026-10-01 晚）：单目录模型迁移（详见 DECISIONS.md 同日条目）

- libimedesktop 新增 `xime_config::ensure_bundled_rime_data`（移植 XimeYao
  `ensure_rime_data`）：首装全量、升级强更非 custom、弃用方案不强更；4 组单测
- daemon/setup 启动时部署随包数据源 → `set_rime_paths(shared==user==rime 目录)`
- `schema_dict` 去掉目录数组回退（P4 的临时补丁），回单目录签名
- 真机迁移：方案文件全量落位 user 目录；userdb 96120 条词库、
  wubi86.custom.yaml、custom_phrase.txt 无损；词表 91397 条 40ms 正常

## UI 冻结审查与修复（2026-10-01 晚，libimedesktop 7fb9519）

审查全部 notify_* 回调调用上下文，修复两处实锤 UI 线程阻塞：
1. **RimeSyncNow**：iced update() 里同步等 DBus（0.66s~数秒）→ 后台线程 +
   RIME_SYNC_OUTCOME 信箱 + poll_background 回收；syncing 置灰防重入
2. **rfd 文件对话框**（词典恢复/导出/导入）：Linux xdg-portal 对话框是独立
   窗口，阻塞调用冻结设置窗口 → file_dialog 模块后台选路径 + 信箱 +
   IN_FLIGHT 防连点；Windows 保持原生模态不变
其余回调核实全部在 std::thread::spawn 内；已知接受的阻塞（切方案毫秒级
快速路径、daemon levers 操作期间按键暂停）记录在案。

## XimeYao 功能移植（2026-10-01，P0-P9 完成）

| # | 功能点 | 提交 | 验证 |
|---|--------|------|------|
| P0 | 修复 Linux 构建（词典机制解除 Windows 门控 → `any(windows, dict-page)`；sherpa default-members 隔离） | libimedesktop 9c25bb1 | 两仓构建全绿 |
| P1 | 词典读路径（DBus ListUserDicts/ListDictEntries + with_user_dict_closed） | 70aa2c0 / d3d11ca | wubi86 96120 条 0.25s |
| P2 | 词典写路径（UserDictOp：造词/删除 tombstone/备份/恢复/导出/导入） | a9569d5 | 造词→查→删→导出→备份→导入全链路 |
| P3 | 快捷短语（custom_phrase 整表编辑 + translator patch 注入） | c38b57e | 保存→patch 注入→Deploy |
| P4 | 方案词表只读浏览（BFS 合并 + 签名缓存） | 30ba3b9 | 91397 条，冷读 42ms/缓存 17ms |
| P5 | rime 用户资料同步（UserDictOp::Sync + backup 页启用） | 7e71d3b | sync 快照生成，会话恢复 |
| P6 | 托盘方案切换菜单（当前项 ✓，点击切换） | 5c3852b | 已上线（托盘目视待用户） |
| P7 | 部署结果桌面通知（freedesktop Notifications） | 6f024ce | Deploy 无错（弹窗待目视） |
| P8 | 剪贴板 DB v3→v4（Android 对齐：图片/类型 7 列 + imageHash 索引） | 9ac1b44 | 真机 DB 迁移 v4、老数据完好 |
| P9 | 插件配置加密 Linux keyring（Secret Service，AES-256-GCM 同格式） | libimedesktop a4d772d | 实机 enc: 加密+解密（KDE Wallet） |

**P10 语音转文本——下一个功能点**（本会话不做：端到端验证需用户对麦克风
说话，无法独立闭环）。实施蓝图：
- 原生库障碍已排除：sherpa-onnx-sys 1.13.8 build.rs 支持自动下载
  linux-x64 预编译库（shared ~XXMB，缓存在 target/sherpa-onnx-prebuilt）
- 链路：daemon 集成 xime-speech（StreamingRecognizer：装载→喂 pcm16→
  partial→finalize）；音频采集需选型（alsa crate 或 pipewire，16kHz mono
  pcm16 块喂流）；voice 页照词典页模式解除 windows 门控（speech_models 的
  server IPC 回调改 DBus 注入）；模型下载走 daemon（dbus 流度上报）
- XimeYao 参考：`winxime-server` speech 模块 + libimedesktop voice.rs UI

**插队核对项**（XimeYao 修过的 bug，Linux 是否同现待实测）：
「中文态 Shift+符号键无法上屏」「剪贴板拉取内容不入历史」。

**移植过程中实锤的两个跨平台差异**：
- librime levers 导出要求 userdb 独占（同进程会话持有 LevelDB 锁，
  必须关会话→导出→重建；XimeYao P1 读路径没关会话是侥幸）
- XimeChe 双目录模型：方案码表在只读 shared 目录，user 目录只有用户数据
  （XimeYao 单目录无此问题）——schema_dict 需要目录数组回退查找

## P1 实现要点（2026-10-01）

- **数据通道**：daemon DBus `ListUserDicts`（直调 levers iterator，不碰会话，
  实测安全）/ `ListDictEntries`（**必须经 command channel 在 wayland 线程执行**——
  levers 导出要求 userdb 独占，DBus 线程并发导出实锤失败
  "Failed to export user dict"；CLI 独立进程导出 96120 条成功证明 userdb 正常）
- **`RimeEngine::with_user_dict_closed`**：关会话→导出→重建会话，对齐
  librime CAVEAT / 安卓 withUserDictClosed / XimeYao P2。代价：正在输入的
  composition 会丢（词典浏览与打字互斥，如实接受）
- **zbus 陷阱**：object server 不在 tokio 上下文，`spawn_blocking` panic
  → 方法永不回包（busctl 超时实锤）；改 std::thread + tokio oneshot
- setup 薄壳注册 `set_notify_dict_list/entries` 回调走 DBus（JSON 传输，
  libimedesktop 结果类型补 `serde::Deserialize`）
- **实机验证**：wubi86 total=96120 词条 0.25s 返回；query=ni 命中 163；
  会话重建后 SelectSchema true；daemon 46 测试（+4）、全仓 185 全绿

## 诊断与修复（2026-09-29）：WebDAV 插件「测试连接」报 propfind 请求失败

**现象**：坚果云 WebDAV 配置正确（curl PROPFIND 207 正常），插件测试连接
报 "propfind 请求失败"；daemon push 也报 "请求失败 PUT …/current.json"。

**根因**（两处，均为 ureq 3 / ureq-proto 0.6.0 设计缺陷）：
1. `ureq-proto verify_version` 只放行 9 个 IANA 标准方法，WebDAV 扩展方法
   （PROPFIND/MKCOL/MOVE…）直接 `MethodVersionMismatch`——无任何配置可绕过
2. ureq 3 默认把 ≥400 状态码当 `Err(StatusCode)` → 宿主实现失败路径返回
   null → 插件只看到泛化 "请求失败"，401/404/503 的区分逻辑全部失效

**修复**（libimedesktop a06f864）：http 层迁移 `reqwest blocking`
（rustls-tls-native-roots + gzip，无方法白名单、任意状态码返回响应对象）：
- xime-plugin host.http.request：共享 OnceLock<Client>（blocking 实例内建
  runtime 线程须复用），超时改按请求 timeout（原 timeout_global 语义）
- xime-setup webdav.rs（云备份）：显式状态码判断（MKCOL 405/409、GET 404、
  PROPFIND 207/404），替代原先对 "HTTP xxx" 错误字符串的 contains 匹配
- xime-setup 商店方案/模型/插件 v2 索引 + download_file 一并迁移

**验证**：探针 PROPFIND → 207；真实插件+用户配置 testConnection → 成功；
145 测试 + clippy -D warnings 全绿；真机重装后 daemon plugin host 2/2、
Sync bridge 1/1、经 launcher fd 连接正常。修复经历两轮 dev-install：
KWin 崩溃重拉比 install 快，需核对进程启动时间晚于二进制 mtime 才算新代码。

## 本次变更（2026-09-28）：剪贴板同步插件下拉选择端到端生效（对齐 Android 端）

**问题**：设置程序「剪贴板同步」页的下拉只列**已启用**的插件（插件被禁用
后就选不到）；且下拉写入的 `plugin_id` daemon 完全不读——同步桥加载全部
已启用的 clipboard_sync 插件并逐个推送/拉取，下拉形同虚设。Android 端
`ClipboardSyncSettingsScreen` 的语义是：下拉列出全部已安装同步插件，选中
即激活（其余停用），引擎只跑选中的那个。

**libimedesktop 侧**（xime-setup）：
- `scan_clipboard_sync_plugins` 列出全部已安装 clipboard_sync 插件（不再
  过滤 enabled，对齐 Android `getAllInstalledPlugins` 按分类过滤），
  `ClipboardSyncPluginInfo` 新增 `enabled` 字段，下拉中停用项显示
  「（未启用）」后缀
- 下拉选项改为按 id 匹配（原按 name 回查下标，同名插件会选错）
- `select()`：写 plugin_id → `PluginManager::set_enabled(选中项, true)`
  （对齐 Android 单选激活）→ `notify_daemon_reload_plugins()` 立即生效；
  目录直装（无注册记录）插件的 NotFound 忽略（扫描默认视为启用）
- `set_enabled()`（总开关）也通知 daemon，状态消息不再谎称"数秒内生效"

**XimeChe 侧**（daemon clipboard_sync.rs）：
- 新增 `SyncSelection`（`~/.config/xime/clipboard_sync.toml`：`enabled` +
  `plugin_id`，与设置程序共享同一文件）
- `scan_descriptors` 重构为 `resolve_descriptors(root, sel)`：总开关关闭 →
  空；偏好插件有效 → 只加载它；偏好空/失效 → 回落首个已启用项（对齐
  Android `ActivePluginSelection.resolve` 的单插件语义）；push/pull 不再
  遍历全部插件
- 新增 5 个单元测试（开关关闭/偏好生效/空与失效回落/跳过停用与其他类型/解析）

**验证**：libimedesktop 145 测试 + clippy --all-features -D warnings 全绿；
XimeChe 全 workspace 测试（daemon 42，+5）+ clippy 全绿。**真机已验证**
（2026-09-28 晚 dev-install + DBus 重启）：写 toml enabled+plugin_id →
ReloadPlugins → 日志 `Sync bridge: 1/1`（仅选中插件）；enabled=false →
`0/0`。顺带把滞留的 Lua 时代 kaomoji 插件升级为 4.0.0（QuickJS 版），
plugin host 2/2 全绿；安装 webdav-clipboard-sync 1.1.0 供下拉选择。

## 插件系统迁移：Lua → QuickJS（2026-09-27）

**背景**：xime 3.0（Android）插件系统已从 Lua 换成 QuickJS（插件用 TS 编译成
IIFE main.js），libimedesktop 作为跨端契约单一来源必须跟进，否则两端插件生态割裂。

**libimedesktop 侧**（改动集中在 xime-plugin crate）：
- 依赖：mlua → quickjs-rusty 0.14.0（serde+bigint feature，0.14 的 serde 模块
  依赖 bigint 代码路径）；新增 sha1（Android 3.0 的 crypto.hmacSha1 契约）、
  libquickjs-ng-sys（中断处理器签名）
- runtime.rs 整体重写：入口为 IIFE 挂 `globalThis.plugin` 分组命名空间
  （emoji.listCategories、clipboardSync.push、backup.push、settings.schema、
  transform.candidates、panel.state、events.onTextCommitted…）；
  host API 对齐 Android 3.0 面（sdkVersion "3.0.0"、config.getJson、
  crypto 补 hmacSha1/epochSeconds、http.request 返回 {status,headers,body,text}、
  console/TextEncoder/TextDecoder/atob/btoa polyfill、XimeError、受限 require）
- 沙箱：屏蔽 eval/Function（require 用捕获的原始 Function 编译模块）、
  require 仅插件包内相对 .js（裸名回退 libs/，≤2MB，canonicalize 防穿越）、
  64MB 堆上限、契约调用硬超时（15ms transform / 5s 回调 / 180s 业务，
  interrupt handler 实现）且超时后运行时熔断降级
- 同步模型：host API 全部 Rust 侧阻塞实现（JS `await` 普通值合法，Android
  插件写法无感）；插件返回的 Promise 由 Rust 驱动 pending job + 轮询
  `__ximeSettle` 槽阻塞落定（上限防永不落定的 Promise 忙等）
- Rust API 面保持兼容：EmojiItem/SettingField/PluginRuntime::load 等签名不变；
  仅 `call_fn<T: FromLuaMulti>`（Lua 专属泛型）换成 `call_plugin_fn(path, args)`
- manifest.json 支持（from_dir/install_from_zip 优先 JSON，回落 manifest.yaml
  兼容存量包）；default_entry → main.js

**XimeChe 侧**（生产代码零改动，仅测试适配）：
- daemon 的 PluginHost（wayland 线程）/ SyncState（同步桥线程）线程模型
  天然满足 quickjs Context 的 !Send 约束，无需改造
- plugin_host 测试 fixture：Lua xipk → manifest.yaml + main.js（顺带验证
  YAML 兼容回落）；clipboard_sync 测试：FAKE_SYNC_LUA → JS 分组契约，
  call_fn → call_plugin_fn

**验证**：libimedesktop 33 个 xime-plugin 测试 + workspace 全量（含 xime-setup-lib）
全绿；XimeChe daemon 37 测试全绿；两仓库 clippy -D warnings 全绿。

**已知限制（后续阶段）**：ws/SSE/stream/ASR emit 桥未实现（流式 ASR 插件暂
不可用）；XimeUiNode 完整设置 schema（select/switch 等）待 xime-setup UI 升级；
能力门禁注入（quickSend.list/clipboard.get 真数据）待 daemon 接线；真实
Android .xipk 端到端安装验证需要 xipm 工具链产物。

## 诊断与修复（2026-09-25 晚）：复制后托盘消失、Shift/Ctrl+Space 全部无效

**用户现象**：切换到另一应用复制后，托盘图标直接消失；按 Shift / Ctrl+Space
均无法恢复，要很久才好。

**按键级日志实锤**（DEBUG daemon 全程录制，`/tmp/xime-debug4.log`）：
1. 14:08:57 DEACTIVATE（切应用，正常）→ 之后 **3 分 11 秒完全空白**：
   用户打字/按 Shift/Ctrl+Space，IM 零事件——按键全部直达应用，
   KWin 一直没发 ACTIVATE（聚焦的客户端未启用 text-input）
2. 14:11:45 剪贴板 watcher 正常捕获 2949 字符（复制发生在卡住期间）
3. 14:12:08 ACTIVATE 终于到达；Rime 恢复在 ascii_mode=true（英文，是
   用户 14:07 输版本号时主动切的残留状态）→ 造成"恢复后托盘显示 en"
4. 期间 IM 进程/线程/DBus/剪贴板全线健康，Shift 切换在激活态下工作正常
   （14:07:44 用户主动 Shift 切英文输 "3.0.0-beta2" 全程正常）

**结论**：非 daemon 缺陷。客户端（QQ = Chromium 138.0.7204.35，bug 在
139 修复；KWin bug 493098）聚焦输入框时不重新 enable text-input →
KWin 不激活 IM → 键盘事件绕过 IM。"卡住时 Shift/Ctrl+Space 无效"是
必然：那些键根本到不了 IM。

**曾经走错的方向**（记录避免重蹈）：曾把 Shift 切换误判为根因改为 noop，
用户指正其日常依赖 Shift 切换——已 revert（rime-wubi 040770a）。教训：
"按 X 无反应"要先确认事件是否到达 daemon，而不是怀疑 X 的绑定。

**改善（commit 050de44）**：
- 托盘图标常驻显示（fcitx5 风格）：失活不再隐藏。图标是 IM 未激活时
  唯一可达的控制通道（DBus 不经 Wayland 键盘路径）
- 托盘点击切换时若 IM 未激活 → 自动调用 KWin `forceActivate` 强制激活，
  给用户鼠标一键恢复手段（替代 alt-tab 碰运气）
- daemon 新增 DBus Shutdown 方法（优雅退出，避免 kill 触发 KWin 崩溃保护）

**根治路径**：QQ 升级 Chromium 139+（`strings /opt/QQ/qq | grep -oE
"Chrome/[0-9.]+" | head -1` 验证）；临时规避：卡住时点托盘图标，或
alt-tab 切走再切回。

## 诊断与修复（2026-09-25）：复制后托盘变 EN、"卡死"无法打中文【结论已被晚间诊断取代】

**此节结论错误**：把 Shift 切换误判为根因。实际用户日常依赖 Shift 切换，
且"按 Shift 无反应"的时段 KWin 根本没激活 IM（见上方晚间诊断）。
本节保留的有效信息：
- rime 配置两层结构：`default.custom.yaml` 补丁覆盖 `default.yaml`
  同名段，改 base 不生效（librime 通用坑）
- rime-wubi noop 改动已 revert（040770a），Shift_L/Shift_R 恢复 commit_code
- daemon 新增 DBus `Shutdown` 方法（优雅退出，避免 kill -15 被 KWin 记为
  QProcess::CrashExit 累积触发崩溃保护）

## 诊断与修复（2026-09-09）：开机不自启 + 复制后输入法异常

用户报告两个长期 bug，逐个实锤修复（均有真机证据）：

1. **开机不自启**（fix 6b8bb58）
   - 根因：KWin 在开机时先于 Plasma 托盘拉起输入法，`TrayManager::register()`
     里 `RegisterStatusNotifierItem` 因 `org.kde.StatusNotifierWatcher` 尚未
     上总线而 ServiceUnknown，`?` 传播使 daemon exit(1)。journal 实锤：
     开机 20:10:22 daemon 退出，20:12:23 KWin 二次拉起才成功——中间 2 分钟
     输入法不可用
   - 修复：注册失败改警告 + 后台指数退避重试（1s 起步、封顶 15s），
     托盘服务就绪后自动补注册，daemon 不再退出
2. **复制内容 → 输入法"死掉"**（fix 529308f）
   - 根因：clipboard watcher 的 Dispatch 对创建子对象的 `data_offer` 事件
     未实现 `event_created_child`，wayland-client 派发时 panic，且 panic
     位于不可展开调用栈直接 abort 进程。journal 实锤：systemd-coredump
     xime-daemon + "Missing event_created_child specialization for event
     opcode 0 of zwlr_data_control_device_v1"。ext/zwlr 两后端均已补特化
3. **剪贴板历史始终为空**（fix 4bf960e，调试 2 时顺带发现）
   - 根因：watcher 捕获时 `receive()` 只入队本地缓冲，原代码在阻塞
     `read_to_string` 之后才 `connection.flush()`——compositor 收不到
     receive 请求，源应用永不写 fd，监听线程首次 selection 事件即永久
     挂死（数据库 0 条记录佐证）
   - 修复：flush 提前到阻塞读之前 + 5s 读超时兜底；真机验证 daemon
     启动 24ms 内捕获当前剪贴板并入库
4. **"复制后需切换窗口才能输入中文"= QQ 客户端 bug，非 Xime 问题**（实锤）
   - DEBUG 日志时序证据：用户在 QQ 复制→点回输入框后，KWin 长时间
     （1.5~3.3s，多次）不发 ACTIVATE（期间按键直达应用、无 IM 参与）；
     每一次 ACTIVATE 到达后 daemon 均毫秒级响应处理按键。即 KWin 侧
     就没激活，daemon 侧状态机（失焦清理/重激活）无缺陷
   - 与 2026-08-28 诊断一致：QQ 3.2.29 内置 Chromium 138.0.7204.35 的
     text-input-v3 bug（disable 后不重新 enable，Chromium 139 修复，
     KWin bug 493098）。规避：QQ 内 alt-tab 切走再切回；根治等 QQ 升级
5. **日志系统**：`rolling::never` + 默认 DEBUG 使 `~/.config/xime/xime.log`
   膨胀至 772MB（cosmic_text 渲染日志刷屏）。改为按天轮转
   （xime.log.YYYY-MM-DD）+ 默认 INFO（RUST_LOG 可覆盖），旧文件已清理
6. **运维备忘**：手动 kill launcher/daemon 会被 KWin 记为 "Input Method
   crashed"（QProcess::CrashExit），多次后触发崩溃保护不再自动拉起，
   reconfigure/forceActivate 均无效，需注销重登。调试输入法进程时用
   DBus 退出路径（托盘 Exit → Shutdown）而非 kill

## 本次变更（2026-09-05）③：插件系统应用扩展（参照 Android 版）

遗留待验证：安装真实 webdav-clipboard-sync 插件跑通同步；快捷发送条目需先有 code
（面板 ＋ 按钮添加的条目 code 为空，编码管理 UI 待 xime-setup）。
1. **network.hosts 白名单强制**（libimedesktop xime-plugin，fail-closed）
   - 未声明网络能力 → host.http.request 全部拒绝；声明 hosts → 仅白名单域名
     （归一化比较：去 scheme/路径/端口、忽略大小写）；allowCustomHosts: true → 放行
   - PluginRuntime::load 签名改为 manifest 驱动；测试 4 个（含 Lua 层拒绝路径）
2. **clipboard_sync 同步桥**（daemon clipboard_sync.rs，对齐 Android ClipboardSyncBridge）
   - 独立线程 SyncBridge：捕获 → push（SHA-256 hash 去重，profile 字段对齐
     Android ClipboardProfile snake_case）；启动/ReloadPlugins/打开剪贴板面板 → pull
     （回声抑制：跳过自己刚推送的 hash；远端条目 upsert_and_trim 入库）
   - Lua 运行时在桥线程内创建；watcher 捕获经回调转发（spawn_watcher_with_callback）
   - 模拟远端插件测试：push 去重/pull 回声抑制/重载 5 个
3. **host.clipboard / host.quickSend 只读 API**（libimedesktop host_api.rs，能力门禁）
   - ClipboardReadApi/QuickSendReadApi trait（宿主实现、运行时消费，依赖反转）
   - manifest capabilities 强类型解析 RuntimeCaps；声明 clipboard_read/quick_send_read
     且宿主提供实现才注入，否则 host.* 不可见；daemon 侧 ClipboardStore 适配器
4. **text_committed 下行事件**（libimedesktop deliver_event + daemon 广播）
   - 仅 manifest capabilities.events 订阅且实现 onPluginEvent 的插件被调用
   - daemon 全部上屏路径广播：Rime 提交、表情/符号面板（键盘+点击）、
     剪贴板/快捷发送列表提交（键盘+点击）
5. **快捷发送编码注入候选栏**（daemon wayland.rs，对齐 Android quick-send-demo）
   - Rime 当页候选后追加编码前缀命中条目（comment 显示编码，总位数 ≤9）；
     数字键超出 Rime 候选数的部分宿主接管提交
   - Rime 无候选时完全接管：高亮导航/Return/Space/Esc；字母键落穿 Rime
   - 原始输入 = preedit[..sel_start]；孤儿释放抑制；无候选时清空候选缓存

## 本次变更（2026-09-05）①：主题样式接入 + 亮/暗色模式（移植自 XimeYi UiStyle/ui_colors）
1. **xime-ui 新增 `PanelTheme`**（theme.rs）
   - 字号/圆角/高亮色 + 亮暗两套配色（亮 bg #F5F5F7/暗 bg #24262B，取自 macOS 版 ui_colors）
   - `bar_height()`：候选栏高度随字号自适应（默认 ≤16 保持 36px 命中几何不变，大字号 2×字号+8，上限 72）
   - iced_view 全部硬编码颜色/字号/圆角替换为 theme 驱动；高亮块圆角 = corner_radius-2
2. **ImBackend 接口透传 theme**（v1/v2 同构）：show_candidate_window/show_root_window/candidate_width；
   show_menu_panel 去掉无用的 color 参数；SHM buffer 高度按 bar_height + 面板高度计算
3. **daemon**：从 xime.yaml 构建 theme（font_size/corner_radius/primary_color）；
   `style.candidate_count`（clamp 1..9）限制展示条数；candidate_cache 改存候选+高亮（主题以当前值为准）
4. **亮/暗色检测**：zbus 监听 `org.freedesktop.portal.Settings` 的 color-scheme（KDE/GNOME 标准接口），
   变化 → `DaemonCommand::DarkMode(bool)` → 重建 theme + 候选栏可见时重绘；portal 不可用保持亮色
5. **ReloadStyle 现在重建完整主题**（此前只有 primary_color 生效）
6. 菜单/命中测试几何带 bar_height 参数（menu_button_hit/menu_item_hit/content_item_hit）

## 本次变更（2026-09-05）②：剪贴板 + 快捷发送面板（移植自 XimeYi ximeyi-clipboard + 列表页面板）
1. **新增 `xime-clipboard` crate**
   - store.rs：SQLite 存储原样移植（表 `clipboard_entries`，`user_version=3` 对齐 Android Room v3；
     按 text 去重刷新置顶、上限 1000/20、置顶不裁剪）；db 在 `~/.config/xime/clipboard.db`；测试 11 个
   - watcher.rs：系统剪贴板监听（替代 macOS NSPasteboard 轮询）——独立 Wayland 连接 +
     `ext-data-control-v1`（优先）/`zwlr-data-control-v1`（回退），事件驱动无轮询；
     socketpair 接收 offer 文本（上限 1 MiB），text/plain;charset=utf-8 优先
2. **xime-ui 列表页面板**（menu.rs / iced_view.rs）
   - `PanelView::List { kind, items, highlighted }`，`ListKind::{Clipboard, QuickSend}`
   - 几何：标题栏 40 + 5 行（28+4 间隔）+ 查看全部 30 = 230px；最小宽度 360
   - `list_page_hit`：Back/Clear/More/Row{QuickSend,Remove,None}，绘制与点击共用几何；测试 4 个
   - 渲染：置顶 ★ 标记、超宽截断 `truncate_to_width`（…）、行内 ＋/× 圆角按钮、空态文案
   - `MenuAction::is_available()` 移除（4 个入口全部实现），置灰渲染逻辑删除
3. **ImBackend::show_list_panel**（v1/v2）：仅设置 PanelView 状态，渲染随 show_candidate_window 生效
4. **daemon 接线**
   - main.rs：初始化 store + spawn watcher 线程（常驻）
   - 菜单「剪切板/快捷发送」→ `PanelState::ListOpen(kind)`；空列表不开面板
   - 键盘：Esc 返回菜单页、↑↓ 移动高亮、Return/Space/数字 1-5 提交上屏、普通按键自动收起列表正常输入
   - 指针：行点击上屏（mark_consumed + update_timestamp）、＋ 加入快捷发送、× 删除、清空、← 菜单；
     「查看全部」暂无动作（待 xime-setup 管理页）
   - 提交/删除/清空后面板保持打开并重载列表；列表空时自动关闭

## 诊断记录（2026-08-28）：复制后某些窗口（QQ 最明显）无法输入中文
**现象**：复制内容后在 QQ 聊天窗口打不了中文，托盘图标消失；需切到可输入窗口启用后才恢复。

**根因**（日志 + KWin 6.3.6 源码 + 客户端版本三方实锤）：
1. 复制时点击消息气泡 → 输入框失焦 → QQ 的 Chromium 调 `text-input-v3.disable` → KWin 向 IM 发 DEACTIVATE（journal 可见 `State changed: active=false`，托盘 Passive，与"图标消失"吻合）
2. 点回输入框后 QQ 本应重新 `enable`，但 **QQ 3.2.29 内置 Chromium 138 有 bug：disable 后不再重新 enable**（KWin bug 493098，Chromium 139 修复）；KWin `refreshActive()` 只认客户端 enable → 永不 ACTIVATE
3. 切到其他窗口：那边的应用正常 enable → ACTIVATE 恢复；切回 QQ 时走窗口焦点切换路径才触发 QQ 重新 enable
4. 对照组：VS Code（Chromium/148）正常、Brave 正常——只有旧 Chromium 应用中招
5. journal 佐证：22:32:56 DEACTIVATE 后 15 秒零 ACTIVATE；当日 DEACTIVATE 386 次 vs ACTIVATE 773 次（双 context 异常比例）

**KWin 侧验证过的死路**：DBus `org.kde.kwin.VirtualKeyboard.forceActivate()` 虽存在，但客户端 text-input 处于 disabled 时，KWin 会把中文 commit 丢弃（fake-key 路径仅支持少量 ASCII 键），故 daemon 侧无法单独恢复中文上屏。

**用户级规避**：
- 复制后在 QQ 内 alt-tab 切走再切回（触发 Chromium 焦点路径重新 enable），比切到"能打的窗口"更快
- 等 QQ 升级到 Chromium ≥ 139 的版本；验证方法：`strings /opt/QQ/qq | grep -oE "Chrome/[0-9.]+" | head -1`

**遗留可选功能**（未实现）：daemon 检测死锁态 → DBus forceActivate + zwp_virtual_keyboard 自定义 keymap 合成按键上屏中文（工作量大，需独立功能点）

## 本次变更（2026-08-22）
**菜单面板升级为路由容器：表情/符号网格直接铺在面板区（不占候选栏），剪切板/快捷发送置灰**

## 本次变更（2026-08-22）
1. **Ctrl+Space 启停输入法**（fcitx 风格）
   - 任意状态下 Ctrl+Space 切换全局启停开关（`im_enabled`）
   - 停用：丢弃 rime 组合（`clear_composition` 原始 API）、清空 preedit、隐藏候选栏/菜单/Ctrl 字根、托盘显示英文
   - 停用态按键直接转发不做处理（被消费按下的释放仍抑制，避免孤儿释放）；再次 Ctrl+Space 恢复
   - rime-wubi 配置无 Ctrl+Space 绑定，此前该键被直接转发给应用（功能缺失）
2. **修复内容网格宽度不足**：单元格固定 36px 导致颜文字换行、排列错位
   - 按最宽项估算单元格宽（`content_text_width`：ASCII 10px/CJK 17px/零宽组合符 0，保守偏大 +16 内边距）
   - 列数在 660px 上限内自适应（4..=10 列）；面板宽度随内容变化（颜文字页 7 列 ≈645px，纯符号 10 列 414px）
   - 单元格文本 `Wrapping::None` 禁止换行兜底；渲染/命中测试共用同一纯函数保证一致
2. **面板路由化**（PanelView 状态机）
   - 面板区不再是纯菜单，而是可路由内容容器：`Closed / Menu(入口网格) / Content(表情或符号网格)`
   - 点「表情」「符号」→ 面板区直接铺开 10 列 × 3 行网格（不再走候选栏候选位）
   - 内容打开时点菜单按钮 → 路由回菜单视图；Esc → 关闭面板恢复候选栏
   - 点网格项直接上屏且面板保持打开（可连续选择）；数字键/Tab/方向键/回车均可选；`;` 上屏分号
   - 输入字符实时过滤（表情走插件搜索；符号走分类/关键词/字符匹配）；↑↓ 翻页（每页 30）
2. **xime-ui 内容网格**（menu.rs / iced_view.rs）
   - `PanelView`、`GridItem`、`content_capacity/content_panel_height/content_panel_width/content_item_hit` + 命中测试
   - `content_grid` 渲染：固定 10×3 网格，空位留白，高亮项着色；draw_panel 改收 `&PanelView`
3. **xime-wayland 面板视图**：v1/v2 状态 `menu_open: bool` → `panel_view: PanelView`；
   `show_content_panel()` 新接口；show_candidate_window 按视图决定增高（菜单 88px / 内容 120px）与最小宽度（内容 414px）
4. **daemon 路由状态**：`PanelState::ContentOpen`；SearchPanel 移除 page_size（每页 = 网格容量）；
   `show_content` 渲染（复用候选缓存，无缓存时空候选栏）；`redraw_menu_candidates` 无缓存时隐藏窗口
5. **测试**：content_item_hit/几何 3 个（xime-ui）、面板提交/翻页/符号模式 3 个（xime-daemon）

## 本次变更（2026-08-22）
1. **修复失焦后残留候选栏阻塞输入**（wayland.rs deactivate 分支）
   - 原 bug：切换窗口/输入框时只置标志 `candidate_window_visible = false`，从未调用 `hide_candidate_window()`
   - 残留候选栏 surface 继续显示并接收指针事件，吞掉新输入框的点击 → text-input 不重新 enable → 输入法"再也无法切换出来"
   - 修复：deactivate 时立即隐藏候选栏/菜单面板/Ctrl 字根窗口、关闭 emoji 面板、清空按键消费记录
   - 底层另有 KWin/Chromium text-input-v3 失焦失效 bug（KWin 493098，fcitx5 同样受影响，Chromium 139 才修复），本修复保证点击输入框即可恢复
2. **菜单入口接通**（此前点击只关菜单、无任何动作）
   - 「表情」：复用 `;` 触发的搜索面板（插件数据源）
   - 「符号」：新增 `crates/xime-daemon/src/symbols.rs` 内置符号表（17 类约 2000 符号，数据来自 Xime 安卓版 SymbolData.kt），支持分类/关键词/字符搜索
   - 「剪切板」「快捷发送」：未实现，`is_available() == false` 置灰显示、点击保持菜单打开
3. **SearchPanel 双模式改造**（wayland.rs）
   - `PanelMode::{Emoji, Symbols}`：表情模式第 1 位分号保留位、翻页每页 page_size-1；符号模式无保留位、每页 page_size
   - 符号模式刷新全量加载（分页浏览），表情模式维持 3 页上限
   - 菜单点击不再依赖按键循环，直接 `refresh_search_panel` 打开面板
4. **xime-ui 菜单置灰渲染**（iced_view.rs menu_cell）：不可用入口灰色 chip + 灰色文字
5. **单元测试**：symbols::search 5 个（空查询/分类 id/中文关键词/字符/top_k）、符号模式提交与翻页 1 个

## 本次变更（2026-08-15）
1. **菜单按钮改用用户提供的 SVG 图标**（crates/xime-ui/resources/menu.svg）
   - resvg/usvg 渲染（OnceLock 缓存），active 时着紫色、默认灰色
2. **菜单面板改为候选栏增高模式**（修复 KWin 下第二个 overlay panel 不显示）
   - 面板不再用独立 surface，而是候选栏 buffer 增高：上面面板、下面候选栏
   - 点击面板入口按 y 坐标命中（menu_item_hit 语义改为从面板顶部 0 起算）
   - daemon 缓存最近候选（candidate_cache），菜单开/关后立即重绘
3. **Wayland 指针事件接入**（crates/xime-wayland）
   - `PointerEvent` + v1/v2 绑定 `wl_pointer`，`pop_pointer_events()`
4. **菜单按钮 + 菜单面板**（crates/xime-ui/src/menu.rs）
   - 候选栏最右侧固定菜单按钮（36px）
   - 菜单面板（200x176）：表情/符号/剪切板/快捷发送 4 个入口
5. **daemon 面板状态机**：点击按钮开/关面板、点击入口进入功能页、按键自动关闭

## 本次变更（2026-08-15）
1. **插件热重载机制**
   - 设置程序插件变更（安装/卸载/启停）→ DBus `ReloadPlugins` → daemon `PluginHost::reload()`
   - 兜底：`;` 触发 emoji 面板前自动 reload，daemon 早于插件安装启动时也能用
   - libimedesktop 新增 `set_notify_reload_plugins` 回调，state.rs 插件任务完成后触发
2. **插件下载即安装**（libimedesktop xime-setup）
   - 插件下载改为下载到临时文件后立即 `install_from_zip`，删除 .xipk，不再需要手动"安装"
   - 修复 `download_file` 未创建父目录导致 "no such file or dir"
2. **daemon 插件宿主**（crates/xime-daemon/src/plugin_host.rs）
   - 新增 `PluginHost`：启动时扫描 `~/.config/xime/plugins/`，加载 enabled 插件（PluginRuntime + mlua 沙箱）
   - `query_emojis` / `emoji_plugin_count` 契约查询
   - 端到端测试：临时目录安装 .xipk → 加载 → 查询/搜索
3. **emoji 候选窗**（wayland.rs）
   - 中文态按 `;` 进入 emoji 面板（需已安装 emoji 类插件）
   - 字符实时搜索、BackSpace 删词、数字键选择上屏、Return/Space 高亮上屏、Escape 退出
   - `emoji_select_index` 纯函数 + 测试
4. **设置侧边栏新增"插件管理"页**（libimedesktop xime-setup）
   - 已安装插件列表：类型图标 + 名称 + 版本 + 启用开关 + 卸载（二次确认）

## 本次变更（2026-08-15）
1. **项目改名 XimeChe（曦码·澈输入法）**
   - git remote → `git@github.com:ximeiorg/XimeChe.git`
   - README/DECISIONS/PROGRESS 标题、Cargo.toml repository、desktop 文件中文名
2. **libimedesktop 应用元数据参数化**（crates/xime-config/src/metadata.rs）
   - 新增 `AppMetadata` + `set_app_metadata()`（默认 Xime 兼容）
   - 参数化配置路径（`~/.config/xime`、`/usr/share/xime`、`~/.local/share/xime`）、librime distribution/app 标识、`xime.yaml` 文件名、`Xime::SchemaConfigManager` generator_id
   - librime 新增 `deploy_all_with_config()`，保持 `deploy_all()` 兼容
   - xime-setup UI 文案未改（避免组件签名大规模改动）
3. **XimeChe 注入 metadata**（daemon + xime-setup 薄壳 main.rs）
   - 目录沿用 `xime`（兼容既有安装），distribution_name = XimeChe，显示名"曦码·澈输入法"

## 本次变更（2026-08-15）
1. **完整实现 zwp_input_method_v2 后端**（crates/xime-wayland）
   - 协议文件更新为上游版本：`input-method-unstable-v2.xml`（含 `zwp_input_popup_surface_v2`），新增 `virtual-keyboard-unstable-v1.xml`
   - 键盘 grab：`zwp_input_method_keyboard_grab_v2` 处理 keymap/key/modifiers/repeat_info
   - 按键转发：v2 无 forward_key，改用 `zwp_virtual_keyboard_v1.key()`（fcitx5 同款方案）
   - 提交语义：v2 请求是 double-buffered，commit_string/set_preedit_string 后需 `commit(serial)`，serial 为 done 事件计数
   - 候选窗：`zwp_input_popup_surface_v2`（合成器自动锚定文本光标）
   - `unavailable` 事件处理（GNOME 锁屏）：销毁并重建 input method 对象
2. **daemon 后端抽象**（crates/xime-daemon/src/wayland.rs）
   - 新增 `ImBackend` trait，v1/v2 统一接口，daemon 通过 `Box<dyn ImBackend>` 操作
   - `connect_im_from_fd(fd)`：launcher 模式，优先 v1（KWin 5.x），无则 v2（KWin 6/wlroots/GNOME）
   - `connect_im_to_env()`：新增直接连接模式，daemon 启动时连接 `$WAYLAND_DISPLAY`（GNOME 无 launcher 机制），KWin 下失败后等待 fd
3. **KeyEvent 提升到 lib.rs** 共享（v1/v2 同构）
4. **清理调试输出**：删除 im_v1.rs/renderer.rs 全部 13 处 `eprintln!`


## 本次变更（2026-08-09）
1. **libimedesktop 同步到 Iced 版本**（`xime-setup-lib` 用 `iced` 重写，自带 `[[bin]]`）
   - 本地 libimedesktop pull 到 origin/main
   - 修复 libimedesktop `Cargo.toml`：`windows` 依赖改为 `[target.'cfg(windows)']`，解决 Linux 上 windows-future 0.3.2 编译失败
2. **xime-setup 薄壳适配**（crates/xime-setup）
   - 移除 gpui/gpui_platform 依赖，改用 `iced` + `xime_setup_lib::run()`
   - main.rs 保留单例锁和 DBus 通知，新增 `set_notify_select_schema` 回调
3. **daemon 新增 SelectSchema DBus 方法**（`org.xime.Xime.Controller`）
   - `DaemonCommand::SelectSchema(String, oneshot::Sender<bool>)`
   - `RimeEngine::select_schema()` 调用 librime `session.select_schema()`
4. **删除 ximed**（剪切板同步 HTTP 服务）
   - xime-daemon 移除 `ximed` 依赖和 server 启动代码（端口 8370）
5. **rime-wubi 子模块更新到 2.1.2**
   - 2.1.2 删除了 `xime.custom.yaml`、`xime.yaml`、`rime.lua`
   - install.sh/dev-install.sh 移除对 `xime.custom.yaml` 的安装
   - 新增 handwriting.schema.yaml、t9_pinyin.schema.yaml（随通配符自动安装）
6. **Rime 数据目录参数化，仅使用 rime-wubi 方案**（libimedesktop dd5d54e）
   - xime-config 新增 `set_rime_paths(RimePaths)` 接口，shared/user 目录由宿主应用注入，移除 `/usr/share/rime-data` 硬编码
   - daemon main.rs / setup 薄壳 main.rs 解析 rime-wubi 目录（dev: `~/.local/share/xime/rime-data`，系统: `/usr/share/xime/rime-data`）并注入
   - install.sh/dev-install.sh 把 rime-wubi 完整安装（含 default.yaml/symbols.yaml + lua/）到 shared 目录
   - 验证：部署与 setup 方案列表仅含 rime-wubi 9 个方案，无系统内置 stroke/luna_pinyin

## 已完成功能
1. **候选栏绘制**
   - 圆角边框（8px 圆角，2px 边框）- tiny-skia 实现
   - 第一个候选词紫色背景高亮（0x8F73E2，圆角）
   - 候选词横向单行显示
   - 抗锯齿文本渲染（cosmic-text）
   - 阴影效果（偏移阴影）
   - 候选栏宽度动态计算（根据候选词内容）

2. **按键处理**
   - Rime 按键处理正确
   - 非输入按键（退格等）正确转发给应用
   - Shift 键切换中英模式（Shift_L inline_ascii，Shift_R commit_text）
   
3. **Wayland 集成**
   - zwp_input_method_v1 协议正确实现
   - 候选窗口刷新（damage_buffer）
   - 键盘 grab 和 keymap 加载
    
4. **修复的问题**
    - wayland-client panic（event_created_child 宏）
    - xkbcommon panic（升级到 0.9.0）
    - 按键转发问题
    - 候选词刷新问题
    - 输入编码延迟问题（preedit/commit 请求没有立即 flush）
    - Shift 键卡死问题（移除嵌套 sync_roundtrip、hide_candidate_window 后 flush、减少 sleep 间隔）
    - 颜色显示问题（tiny-skia 使用 RGBA 格式，需要转换成 BGRA/ARGB）

5. **渲染重构**
   - 移除 slint UI 依赖
   - 使用 cosmic-text 进行文本渲染
   - 使用 tiny-skia 进行背景绘制（圆角、边框）

6. **系统托盘**
   - 实现 StatusNotifierItem 协议（xime-tray crate）
   - 左键点击切换中英文模式（使用 Rime set_option API）
   - 右键菜单：切换中英文、重新部署、退出
   - 图标显示 "ZH"（紫色背景）或 "EN"（灰色背景）文字
   - tooltip 显示当前模式（中文输入/英文输入）
   - 模式随 Rime ascii_mode 状态同步变化
   - 托盘图标仅在输入法激活时显示（通过 NewStatus 信号控制 Active/Passive）

7. **Rime 配置**
   - 用户配置目录：`~/.config/xime/rime`
   - 支持右键菜单"重新部署"加载用户配置

8. **Ctrl 键显示字根功能**
   - 当候选框可见时，按下 Ctrl 显示最后输入键的字根
   - 例如：输入 "a" 后，按 Ctrl 显示 "a: 工匚戈艹廿龷七弋戈"
   - 使用 `set_toplevel(output, center_bottom)` 让窗口显示在屏幕底部
   - 松开 Ctrl 自动隐藏

10. **单元测试体系建立**
    - xime-xkb: 34 个测试（KeyBinding 解析、modifier 匹配、keysym 转换）
    - librime: 21 个测试（KeyEvent from_char、Traits builder pattern）
    - xime-config: 17 个测试（配置解析、颜色方案、合并逻辑）
    - xime-ui: 23 个测试（CandidateList 分页、导航、选择逻辑）
    - xime-tray: 8 个测试（状态切换、颜色设置）
    - 总计: 103 个测试，覆盖核心纯函数逻辑

11. **局域网剪切板同步服务 (xime-server)**
    - 基于 Axum 的 HTTP REST API 服务
    - 配对功能：6 位配对码 + HMAC-SHA256 Token 认证
    - 剪切板读写：hash 去重防循环
12. **WebDAV 配置同步 (xime-setup)**
    - 新增"同步"设置页，位于侧边栏"快捷键"和"关于"之间
    - 提供 WebDAV 配置表单：服务器地址、用户名、密码
    - 配置保存到 `~/.config/xime/webdav.yaml`（权限 600）
    - "上传到服务器"按钮：将 `~/.config/xime/rime/` 打包为 tar.gz 上传
    - "从服务器下载"按钮：下载 tar.gz 并解压到 rime 目录
    - 下载前自动备份旧配置，解压失败自动恢复
    - 使用 `tar` 命令打包/解压，`reqwest::blocking` 进行 HTTP 请求
    - 文本输入通过 `zenity` 对话框实现

    - 配对持久化：`~/.config/xime/pairs.json`
    - 端口：16888（硬编码，待配置化）
    - API Endpoints：
      - `POST /pair/request` - 发起配对请求
      - `GET /pair/status?code=xxx` - 查询配对状态
      - `POST /pair/confirm` - 确认配对
      - `GET /pair/list` - 列出已配对设备
      - `POST /pair/remove/{device_id}` - 移除设备
      - `GET /clipboard/read` - 读取剪切板（需 Token）
      - `POST /clipboard/write` - 写入剪切板（需 Token）
      - `GET /health` - 健康检查

## 待解决问题
1. **阴影效果优化** - 当前使用简单偏移阴影，可考虑添加模糊效果
2. **v2 实机验证** - 代码按 fcitx5 语义实现，需在 GNOME 45+ / KWin 6 / Sway 实机测试
3. **GNOME 自动启动** - daemon 直接连接模式已实现，但缺少 GNOME 下的自启动机制（autostart/systemd user unit）
4. ~~**v2 按键重复**~~ - 已修复（2026-11-14：daemon 按 repeat_info 自行合成重复）

## 待完成功能
1. 验证候选窗口使用正确的主题颜色
2. 验证托盘图标使用正确的主题颜色
3. 验证 Ctrl 键显示字根功能

## 技术栈
- `wayland-client` + `wayland-protocols` - Wayland IM 协议
- `xkbcommon 0.9` - 键码转换
- `librime` - 输入法引擎
- `cosmic-text` - 文本渲染
- `tiny-skia` - 背景/形状绘制
- `zbus` - DBus 通信（系统托盘）
- `serde_yaml` - 配置文件解析
- `axum` + `tower-http` - HTTP REST API 服务
- `hmac` + `sha2` - Token 签名认证

## 测试覆盖
- **xime-xkb**: 45 tests - KeyBinding 解析、keysym 转换、XKB Error 类型
- **librime**: 51 tests - KeyEvent、Traits builder、Error 类型、Status/Context/Commit 结构化测试
- **xime-config**: 46 tests - 配置解析、合并逻辑、schema 解析、config 合并、rime 配置提取
- **xime-ui**: 22 tests - CandidateList 状态机、渲染器、root_display 绘制、blend 边界、菜单/内容网格命中
- **xime-tray**: 28 tests - 状态切换、颜色设置、文字图标渲染、MenuAction、rounded_rect
- **xime-wayland**: 17 tests - IM 状态机、错误类型、KeyEvent 数据
- **xime-daemon**: 94 tests - DaemonCommand、插件宿主、symbols、面板、剪贴板同步（31 项，含真实 P2P loopback）
- **xime-predict**: 17 tests (1 个预先存在失败：test_predict_basic 分数断言)
- **xime-setup/launcher/pack**: 0 tests (UI 密集型，需集成测试)
- **workspace 合计**: 237 tests（`cargo test --workspace`）

## 下一步
1. **XIME_ENGINE=libxime 真机跑一遍**（部署、五笔候选、切方案、词典页、托盘
   中英状态），记录 libxime 首次部署耗时与方案覆盖
2. 确认 CI 能取到私有 libxime：把 `ximeiorg/libxime` 设为 public，或在仓库
   secrets 配置 `LIBXIME_TOKEN`（workflow 已自动做 git URL 重写）；随后跑一次
   Release workflow 验证四变体 + rpm/arch 的自动构建
3. 剪贴板同步双机实测（见下节；本机 loopback 已覆盖协议路径）
4. GNOME 实机验证 v2 后端（输入、候选窗定位、Shift 切换、锁屏恢复）
5. GNOME 自启动机制（XDG autostart 或 systemd user unit，直接启动 xime-daemon）
6. 测试 xime-setup（Iced 版）单例锁 + DBus 通知 + SelectSchema 切换方案
7. 测试 Ctrl 键字根显示功能
8. 修复 xime-predict 中 test_predict_basic 的分数范围断言

## 剪切板同步待完成功能
1. **双机实测**：第二台设备配对（含「已开同步再配第二台」的 47822 场景）、
   双向文本、断线重连、自动模式（直连掉线退插件 / 恢复切回）。
2. **托盘集成**：在 `xime-tray` 添加配对确认 / 已配对设备菜单
   - 收到配对请求时弹出菜单："xxx 设备请求配对，码 123456，允许？"
   - 添加"已配对设备"菜单项，支持查看/移除
3. **mDNS 发现**：添加 `mdns-sd` crate，PC 发布 `_xime-clip._tcp`，替代 UDP 广播
4. **协议 v2 topic**：需要「快捷发送 / 文本直传」等新功能时，再订阅
   `Event::Message` 并给 `Node::send_message` 接线
5. **图片 / 文件同步**：`Profile` 已有 `data` 字段，本端仍只处理文本
6. **端口配置**：从 `xime.yaml` 读取同步端口（当前协议固定 47821/47822）
