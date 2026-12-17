//! 键鼠输入：虚拟键码映射、全局钩子与热键。
//!
//! 子模块分工：keymap 负责 Windows 虚拟键码到 HID 用法码/修饰位的转换；
//! hook 安装全局低级钩子并处理 Ctrl+Alt+F12 热键与本地/远程模式切换；
//! macro_cmd 解析“按键组合”这类宏命令文本；watchdog 监控抓取线程与设备
//! 是否失联，必要时释放按键，避免远程端按键卡住。

pub mod keymap;
pub mod hook;
pub mod macro_cmd;
pub mod watchdog;
