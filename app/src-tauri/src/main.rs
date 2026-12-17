// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// 文件：app/src-tauri/src/main.rs
// 职责：桌面应用的二进制入口（crate 根）。真正逻辑都在库 crate app_lib（src/lib.rs）。
// 这里只做两件事：release 构建时隐藏控制台窗口（上面的 cfg_attr），以及调用 app_lib::run()
// 启动 Tauri 事件循环。没有输入输出参数，进程退出码由 run() 内的 Tauri 运行时决定。

fn main() {
  app_lib::run();
}
