//! 库 crate 根：组装所有后端模块并启动 Tauri 应用。

pub mod ai;
pub mod audit;
pub mod capture;
pub mod ch9329;
pub mod commands;
pub mod input;
pub mod net;
pub mod settings;

use tauri::Manager;

/// 启动 Tauri 应用：注册共享状态、全部前端命令与生命周期回调，然后进入事件循环。
///
/// 参数：无。
/// 返回：无；通过 `.run(...)` 阻塞当前线程，直到窗口全部关闭或进程退出。
/// 错误：构建失败时 `.expect(...)` 会 panic；插件初始化失败由 setup 闭包以
/// `?` 返回错误，最终同样使启动失败。
/// 副作用：创建窗口与 WebView；退出时调用 `AppState::release_all()` 释放
/// CH9329 上仍按住的键鼠，避免远程电脑按键卡死。
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
  tauri::Builder::default()
    .manage(commands::AppState::default())
    .invoke_handler(tauri::generate_handler![
      commands::capture_devices,
      commands::capture_start,
      commands::capture_frame,
      commands::capture_stop,
      commands::capture_stats,
      commands::capture_snapshot,
      commands::capture_ocr,
      commands::ch9329_ports,
      commands::ch9329_connect,
      commands::ch9329_disconnect,
      commands::ch9329_key,
      commands::ch9329_mouse,
      commands::ch9329_release_all,
      commands::ch9329_wheel,
      commands::ch9329_mouse_rel,
      commands::ch9329_type_text,
      commands::ch9329_run_dialog,
      commands::ch9329_key_repeat,
      commands::file_server_start,
      commands::file_server_stop,
      commands::ai_configure,
      commands::settings_load,
      commands::settings_save,
      commands::secret_status,
      commands::secret_delete,
      commands::ai_models,
      commands::ai_usage,
      commands::ai_chat,
      commands::ai_describe_frame,
      commands::ai_task,
      commands::bios_entry_plan,
      commands::wake_on_lan,
      commands::audit_recent,
      commands::hook_start,
      commands::set_remote_mode,
      commands::remote_mode,
      commands::probe_target,
      commands::launch_rdp,
      commands::winrm_run,
      commands::pxe_start,
      commands::pxe_stop,
      commands::share_write_text,
      commands::totp_configure,
    ])
    .setup(|app| {
      if cfg!(debug_assertions) {
        app.handle().plugin(
          tauri_plugin_log::Builder::default()
            .level(log::LevelFilter::Info)
            .build(),
        )?;
      }
      Ok(())
    })
    .build(tauri::generate_context!())
    .expect("error while building tauri application")
    .run(|app_handle, event| {
      if matches!(
        event,
        tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit
      ) {
        if let Some(state) = app_handle.try_state::<commands::AppState>() {
          state.release_all();
        }
      }
    });
}
