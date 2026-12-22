## 这个 PR 做了什么

<!-- 一两句话说明背景和结果；修复 issue 请写 Fixes #123 -->


## 类型与范围

<!-- 勾选涉及的部分，方便 reviewers 决定看什么、跑什么 -->

类型：

- [ ] bug 修复
- [ ] 新功能
- [ ] 重构 / 清理
- [ ] 打包 / CI / 依赖
- [ ] 文档

模块：

- [ ] daemon / 按键处理（Wayland 协议、焦点、Rime 交互）
- [ ] 候选窗 / preedit / 自绘 UI（含缩放 / 主题）
- [ ] Rime 方案数据（升级时同步 `scripts/rime-wubi.sh` 的版本与 sha256）
- [ ] 托盘 / 设置程序
- [ ] 剪贴板 / 语音 / 同步
- [ ] 打包 / CI
- [ ] 文档

## 改动说明

<!-- 关键实现和取舍。涉及依赖/锁文件时写清原因：
     - libimedesktop / libxime 的版本或 API 变化
     - 是否因远端 main 变更更新了 Cargo.lock（getrandom / rusqlite 等）
     - 只改本仓逻辑，还是也影响打包变体（librime / libxime × CPU / CUDA） -->


## 验证

### 自动检查

<!-- 不适用的项写 N/A；请如实勾选，不要只凭"应该能过" -->

- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --all-targets --all-features -- -D warnings`
- [ ] `cargo clippy --no-default-features --features libxime --all-targets -p xime-daemon -p xime-setup -- -D warnings`
- [ ] `cargo test --workspace`
- [ ] 改了依赖/CI/打包：在**干净环境**（无本机 `~/.config/xime`、无本地 patch）下解析/构建过，或附 CI 结果

### 真机 / 手动验证

- [ ] 已重新安装（`./dev-install.sh` 或 `install.sh`）并重启 daemon / KWin，确认运行的是新二进制
  （例如 `readlink /proc/$(pgrep -x xime-daemon)/exe` 不指向 `(deleted)`）

环境：KDE Plasma / KWin 版本 ______ ，缩放 ______ ，输入框 ______

手动验证步骤：

1.
2.

预期结果：

实际结果：


## 影响面 / 风险

- 是否改动了**按键消费**、**输入焦点**、**安装布局**、**配置格式**或**公开接口/协议**？
  （这几类最容易出回归，请说明影响和兼容性）
- 回滚方式：

## 截图 / 日志

<!-- UI 改动贴前后对比（不同缩放/主题）；bug 修复贴修复前后日志片段。
     daemon 日志在 ~/.config/xime/xime.log -->


---

<!--
提交前自查（对应 AGENTS.md）：
- 一个 PR 只做一件事，没有顺手重构无关代码
- 新增行为有测试，或说明了为什么没法测；测试不依赖本机用户数据
- 没有留下调试用的临时改动（log_level: debug、临时打印、注释掉的代码）
-->
