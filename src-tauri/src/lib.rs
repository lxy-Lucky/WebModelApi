//! Tauri 桌面壳。
//!
//! 职责只有三件：
//! 1. 打开窗口承载 React 控制面
//! 2. 在同一个 Tokio runtime 里把 Axum 数据面（`wma-server`）拉起来
//! 3. 数据面起不来时**弹原生对话框**说明原因 —— release 版没有控制台，
//!    只写 tracing 会让错误彻底看不见（打包后连不上就是这么来的）
//!
//! 前端通过 `http://127.0.0.1:<bind>` 调 `/admin/*`，
//! 数据面照常对外提供 `/v1/chat/completions`。

use std::path::PathBuf;
use std::sync::OnceLock;

use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::Manager;
use tauri_plugin_dialog::DialogExt;

/// 数据面实际监听地址。release 版前端要靠它拿绝对 URL ——
/// 内嵌前端跑在 `http://tauri.localhost`，相对路径打不到 127.0.0.1。
static BASE_URL: OnceLock<String> = OnceLock::new();

fn set_base_url(bind: &str) {
    let _ = BASE_URL.set(format!("http://{bind}"));
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![server_info])
        .setup(|app| {
            // 不传路径时由 load_config 逐级向上找 config.toml
            // （tauri dev / cargo run 的 cwd 是 src-tauri/，安装版靠 exe 目录）
            let hint: Option<PathBuf> = std::env::var("WMA_CONFIG").ok().map(PathBuf::from);

            // 日志：优先用找到的配置，找不到也先把 stdout 日志架起来
            let log_dir = match wma_server::load_config(hint.as_deref()) {
                Ok((path, cfg)) => {
                    wma_server::tracing_init::init(&cfg.logging);
                    tracing::info!(config = %path.display(), "logging ready");
                    Some(cfg.logging.dir.clone())
                }
                Err(e) => {
                    let _ = tracing_subscriber::fmt().with_target(false).try_init();
                    tracing::error!("config load failed: {e}");
                    None
                }
            };

            match wma_server::init(hint.as_deref()) {
                Ok(state) => {
                    let bind = state.config.server.bind.clone();
                    set_base_url(&bind);
                    let router = wma_server::build_router(state);
                    tauri::async_runtime::spawn(async move {
                        match tokio::net::TcpListener::bind(&bind).await {
                            Ok(listener) => {
                                tracing::info!(%bind, "axum data plane listening");
                                if let Err(e) = axum::serve(listener, router).await {
                                    tracing::error!("axum exited: {e}");
                                }
                            }
                            Err(e) => tracing::error!("bind {bind} failed: {e}"),
                        }
                    });
                }
                Err(e) => {
                    tracing::error!("init failed: {e}");
                    let mut msg = format!("数据面启动失败：\n\n{e}");
                    msg.push_str("\n\n配置查找顺序：");
                    msg.push_str("\n  1. 环境变量 WMA_CONFIG");
                    msg.push_str("\n  2. 当前目录及其上级");
                    msg.push_str("\n  3. 程序所在目录及其上级");
                    msg.push_str("\n  4. %APPDATA%\\WebModelApi\\config.toml");
                    if let Some(d) = &log_dir {
                        msg.push_str(&format!("\n\n日志目录：{d}"));
                    }
                    msg.push_str("\n\n修好配置后重启程序。");
                    app.dialog()
                        .message(msg)
                        .title("WebModelApi 启动失败")
                        .show(|_| {});
                }
            }

            // ---- 托盘 + 关窗隐藏 ----
            // 点右上角 ✕ 不退出，而是藏进托盘：隐藏窗口在 Windows 上没有任务栏按钮，
            // 这样后台运行时就不占任务栏了。要退出只能走托盘菜单。
            if let Some(win) = app.get_webview_window("main") {
                let win_for_event = win.clone();
                win.on_window_event(move |event| {
                    if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                        api.prevent_close();
                        let _ = win_for_event.hide();
                        tracing::info!("window hidden to tray");
                    }
                });
            }

            if let Some(icon) = app.default_window_icon() {
                let show = MenuItem::with_id(app, "show", "显示主界面", true, None::<&str>)?;
                let hide = MenuItem::with_id(app, "hide", "隐藏到托盘", true, None::<&str>)?;
                let quit = MenuItem::with_id(app, "quit", "退出", true, None::<&str>)?;
                let menu = Menu::with_items(app, &[&show, &hide, &quit])?;

                let builder = TrayIconBuilder::with_id("main")
                    .icon(icon.clone())
                    .tooltip("WebModelApi")
                    .menu(&menu)
                    .show_menu_on_left_click(false)
                    .on_menu_event(|app, event| match event.id.as_ref() {
                        "show" => restore_window(app),
                        "hide" => {
                            if let Some(w) = app.get_webview_window("main") {
                                let _ = w.hide();
                            }
                        }
                        "quit" => app.exit(0),
                        _ => {}
                    })
                    .on_tray_icon_event(|tray, event| {
                        // 左键单击 = 显示 / 隐藏 切换
                        if let TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        } = event
                        {
                            let app = tray.app_handle();
                            match app.get_webview_window("main") {
                                Some(w) if w.is_visible().unwrap_or(false) => {
                                    let _ = w.hide();
                                }
                                Some(w) => {
                                    let _ = w.show();
                                    let _ = w.unminimize();
                                    let _ = w.set_focus();
                                }
                                None => {}
                            }
                        }
                    });

                if let Err(e) = builder.build(app) {
                    tracing::error!("tray icon failed: {e}");
                }
            } else {
                tracing::warn!("no window icon, tray disabled");
            }

            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

/// 托盘菜单「显示主界面」：取消隐藏 + 取消最小化 + 聚焦。
fn restore_window(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

/// 前端启动时取一次服务地址，其余数据一律走 HTTP。
#[tauri::command]
fn server_info() -> serde_json::Value {
    serde_json::json!({
        "base_url": BASE_URL.get().cloned().unwrap_or_else(|| "http://127.0.0.1:3897".into()),
        "admin_api": "/admin",
        "data_api": "/v1",
    })
}
