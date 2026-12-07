//! 按键消费探针：验证 Rime 对特定组合键（如 Ctrl+A）在「非组词态」
//! 与「组词态」的处理结果——排查"某些应用 Ctrl+A 无法全选"。
//!
//! 用克隆的用户配置目录（运行中的 daemon 持有 userdb 锁，探针不能共用）。
//! 用法：cargo run -p xime-daemon --example key_probe
//!
//! 引擎后端跟随本 crate 的 feature（默认 librime；`--no-default-features
//! --features libxime` 时用纯 Rust 引擎）。

use xime_rime::key::{K_CONTROL_MASK, K_RELEASE_MASK};
use xime_rime::RimeEngine;

fn main() -> anyhow::Result<()> {
    let home = std::env::var("HOME").unwrap();
    // 克隆用户 rime 目录（含 default.custom.yaml 的 key_binder 绑定）
    let probe_dir = std::path::Path::new("/tmp/xime-key-probe");
    let _ = std::fs::remove_dir_all(probe_dir);
    std::fs::create_dir_all(probe_dir)?;
    let src = format!("{home}/.config/xime/rime");
    let status = std::process::Command::new("cp")
        .args(["-r", &format!("{src}/."), probe_dir.to_str().unwrap()])
        .status()?;
    anyhow::ensure!(status.success(), "克隆 rime 目录失败");

    xime_rime::rime_init(probe_dir, probe_dir, "XimeProbe")?;
    let mut engine = RimeEngine::new_session()?;
    engine.deploy();

    let schema = engine.get_current_schema().unwrap_or_default();
    println!("当前方案: {schema}");

    // ── 非组词态（空组合）────────────────────────────────────────
    let consumed = engine.process_key(0x61, K_CONTROL_MASK as i32); // Ctrl+A 按下
    println!("[空组合] Ctrl+A 按下 consumed={consumed}");
    let consumed_rel = engine.process_key(0x61, K_CONTROL_MASK as i32 | K_RELEASE_MASK as i32);
    println!("[空组合] Ctrl+A 释放 consumed={consumed_rel}");

    // ── 组词态（有组合输入）──────────────────────────────────────
    engine.process_key('n' as i32, 0);
    engine.process_key('i' as i32, 0);
    let input = engine.get_input().unwrap_or_default();
    println!("[组词中] input={input:?}");
    let consumed = engine.process_key(0x61, K_CONTROL_MASK as i32);
    println!("[组词中] Ctrl+A 按下 consumed={consumed}");
    let input = engine.get_input().unwrap_or_default();
    println!("[组词中] Ctrl+A 后 input={input:?}");

    Ok(())
}
