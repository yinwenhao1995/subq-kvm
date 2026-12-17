// 文件：app/src-tauri/build.rs
// 职责：Tauri 的 Cargo 构建脚本（build script）。在编译 src-tauri 之前由 Cargo 执行，
// 属于 Rust 后端构建流程的最外层。
// 作用：tauri_build::build() 读取 tauri.conf.json、生成权限/能力（capabilities）与
// 资源清单等编译期代码，并设置链接所需的 cfg 与 Windows 资源。此文件没有运行时逻辑，
// 也不处理用户输入；若 tauri.conf.json 配置有误，会在这里以编译错误的形式暴露。

fn main() {
  tauri_build::build()
}
