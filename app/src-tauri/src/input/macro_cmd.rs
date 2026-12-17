//! 按键宏：Win+R 运行框等组合操作，用于在被控机上开启服务。
//!
//! 只生成按键报告序列，不直接发送；由调用方（命令层）逐条发给 CH9329，
//! 并在结束时补充全松开报告。本模块无 IO、无全局状态。

use crate::ch9329::protocol::modifier;
use crate::input::keymap::text_to_reports;

/// Win+R 打开运行框 → 输入命令 → 回车 的按键报告序列。
///
/// 每项是“按下”报告，发送方随后应立即发送全部松开报告。
///
/// 参数：command 为要在运行框中输入的命令文本；空串时只打开运行框。
/// 返回：(修饰键掩码, HID 用法码) 列表。Win+R（0x15 是 R 键）在最前，
/// 命令中的不可映射字符会被 text_to_reports 静默跳过，非空命令末尾
/// 追加回车（0x28）。
pub fn run_dialog_reports(command: &str) -> Vec<(u8, u8)> {
    let mut reports = vec![(modifier::LEFT_GUI, 0x15)]; // Win+R
    if !command.is_empty() {
        reports.extend(text_to_reports(command));
        reports.push((0, 0x28)); // Enter
    }
    reports
}

// 测试集：Win+R 宏序列的结构。
// 覆盖：首项必须是 Win+R、非空命令以回车结尾且包含普通键、空命令只有
// 打开动作、无法映射的中文字符被跳过而不是报错。
#[cfg(test)]
mod tests {
    use super::*;
    use crate::ch9329::protocol::modifier;

    #[test]
    fn run_dialog_sequence_opens_types_and_enters() {
        let reports = run_dialog_reports("notepad");
        assert_eq!(reports[0], (modifier::LEFT_GUI, 0x15), "先 Win+R");
        assert_eq!(reports.last(), Some(&(0, 0x28)), "最后回车");
        assert!(reports.contains(&(0, 0x11)), "应包含 n 键");
    }

    #[test]
    fn empty_command_only_opens_dialog() {
        assert_eq!(run_dialog_reports(""), vec![(modifier::LEFT_GUI, 0x15)]);
    }

    #[test]
    fn unsupported_chars_are_skipped() {
        let reports = run_dialog_reports("a中b");
        assert!(reports.contains(&(0, 0x04)), "a");
        assert!(reports.contains(&(0, 0x05)), "b");
    }
}