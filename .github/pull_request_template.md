## 概述

简要描述此 PR 的目的和改动内容。

## 关联 Issue

Closes #（填写关联 issue 号）

## 改动类型

- [ ] 新功能
- [ ] 功能优化
- [ ] Bug 修复
- [ ] 重构
- [ ] CI / 构建
- [ ] 文档

## 改动范围

- [ ] daemon / 按键处理（Wayland 协议、焦点、Rime 交互）
- [ ] 候选窗 / preedit / 自绘 UI
- [ ] 托盘 / 设置程序
- [ ] 剪贴板 / 语音 / 同步
- [ ] 打包 / CI / 依赖
- [ ] 文档

## 自测清单

- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --all-targets --all-features -- -D warnings`
- [ ] `cargo clippy --no-default-features --features libxime --all-targets -p xime-daemon -p xime-setup -- -D warnings`
- [ ] `cargo test --workspace`
- [ ] 已在真机上验证（重装并重启 daemon / KWin；环境：KDE Plasma / KWin 版本 ______、缩放 ______、输入框 ______）

## 备注

补充说明（如有：依赖/锁文件变更、影响面与回滚方式、手动验证步骤、改动前后截图或日志）。
