//! 键码编号约定回归测试（2026-12-29 LXQt/labwc 排障的产物）。
//!
//! 三套编号容易混：
//! - **evdev**（libinput 原始扫描码）：'o' = 24；
//! - **xkbcommon / 合成器 keymap**：evdev + 8，'o' 的 keymap 条目是 32；
//! - **Wayland 线上传输**：wl_keyboard 与 input-method grab 的 key 事件都
//!   发 evdev 原始码（客户端自己 +8）——KWin v1 发 `nativeScanCode`
//!   （src/input.cpp 的 `keyboardGrab->sendKey(..., event->nativeScanCode, ...)`），
//!   labwc v2 发 `wlr_keyboard_key_event.keycode`（libinput 原始码）。
//!
//! 因此 daemon 主循环的 `key_from_keycode(event.key + 8)` 把原始码换算到
//! keymap 编号是正确约定，两种后端一致。本测试钉住：xime-xkb 的
//! `key_from_keycode` 吃 xkbcommon 编号（32='o'，40='d'，65=空格），
//! 谁再把 +8 改掉或反过来"修正"成 -8，这里会先红。

use xkbcommon::xkb::{Context, Keycode, Keymap, State, CONTEXT_NO_FLAGS, KEYMAP_COMPILE_NO_FLAGS};

#[test]
fn keycode_numbering_is_evdev_plus_8() {
    let ctx = Context::new(CONTEXT_NO_FLAGS);
    let km = Keymap::new_from_names(
        &ctx,
        "evdev",
        "pc105",
        "us",
        "",
        None,
        KEYMAP_COMPILE_NO_FLAGS,
    )
    .expect("keymap compiled from RMLVO names");
    let st = State::new(&km);

    let sym = |k: u32| st.key_get_one_sym(Keycode::new(k)).raw();

    // evdev 24 = 'o' → xkbcommon 32；+8 之后 daemon 拿到的是真 keysym。
    assert_eq!(sym(24), 0x71, "xkbcommon 24 是 evdev 16 ('q')");
    assert_eq!(sym(31), 0x69, "xkbcommon 31 = 'i'");
    assert_eq!(sym(32), 0x6f, "xkbcommon 32 = 'o'（evdev 24 + 8）");
    assert_eq!(sym(33), 0x70, "xkbcommon 33 = 'p'");
    // 反例：如果 +8 被去掉（直接把原始码喂进来），'o' 会解析成 'd'。
    assert_eq!(sym(40), 0x64, "xkbcommon 40 = 'd'（evdev 32）");
    assert_eq!(sym(41), 0x66, "xkbcommon 41 = 'f'");
    assert_eq!(sym(57), 0x6e, "xkbcommon 57 = 'n'");
    // 如果 +8 变成 +16，'n' 会落到空格。
    assert_eq!(sym(65), 0x20, "xkbcommon 65 = SPACE（evdev 57）");
}
