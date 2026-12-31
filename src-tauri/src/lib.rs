mod acp;
pub mod agent;
mod claude;
pub mod machines;
pub mod mcp;
pub mod preview;
pub mod store;
pub mod threads;

use agent::{Info, Provider};
use machines::MachineStatus;
use mcp::IntegrationInfo;
use preview::{PreviewCapabilities, PreviewTarget};
use store::Machine;
use std::sync::Arc;
use std::time::Duration;
use tauri::ipc::Channel;
use tauri::{Emitter, Manager as _, RunEvent, State};
use threads::{Manager, Summary, Target, Update};

type App<'a> = State<'a, Arc<Manager>>;

const IDLE: Duration = Duration::from_secs(15 * 60);

#[tauri::command]
async fn providers(app: App<'_>) -> Result<Vec<Info>, String> {
    Ok(app.providers().await)
}

#[tauri::command]
async fn threads(app: App<'_>) -> Result<Vec<Summary>, String> {
    app.threads()
}

#[tauri::command]
async fn open_thread(app: App<'_>, id: i64, updates: Channel<Update>) -> Result<(), String> {
    app.open(id, Box::new(move |u| drop(updates.send(u))))
}

#[tauri::command]
async fn create_thread(
    app: App<'_>,
    folder: String,
    provider: Provider,
    model: String,
    text: String,
    then: Vec<Target>,
    machine_id: Option<i64>,
) -> Result<Summary, String> {
    app.create(&folder, provider, &model, &text, then, machine_id).await
}

#[tauri::command]
async fn hand_over(app: App<'_>, from: i64, to: Vec<Target>, text: String) -> Result<Summary, String> {
    app.hand_over(from, to, &text).await
}

#[tauri::command]
async fn send(app: App<'_>, id: i64, text: String, then: Vec<Target>) -> Result<(), String> {
    app.send(id, &text, then).await
}

#[tauri::command]
async fn answer(app: App<'_>, id: i64, item: i64, allow: bool) -> Result<(), String> {
    app.answer(id, item, allow)
}

#[tauri::command]
async fn stop(app: App<'_>, id: i64) -> Result<(), String> {
    app.stop(id);
    Ok(())
}

#[tauri::command]
async fn set_model(app: App<'_>, id: i64, model: String) -> Result<(), String> {
    app.set_model(id, &model)
}

#[tauri::command]
async fn complete_folder(app: App<'_>, prefix: String, machine_id: Option<i64>) -> Result<Vec<String>, String> {
    Ok(app.complete_folder_on(machine_id, &prefix).await)
}

#[tauri::command]
async fn rename_thread(app: App<'_>, id: i64, title: String) -> Result<Summary, String> {
    app.rename_thread(id, &title)
}

#[tauri::command]
async fn delete_thread(app: App<'_>, id: i64) -> Result<(), String> {
    app.delete_thread(id)
}

#[tauri::command]
async fn list_machines(app: App<'_>) -> Result<Vec<Machine>, String> {
    app.machines()
}

#[tauri::command]
async fn probe_machines(app: App<'_>) -> Result<Vec<MachineStatus>, String> {
    app.probe_machines().await
}

#[tauri::command]
async fn probe_machine(app: App<'_>, id: i64) -> Result<MachineStatus, String> {
    app.probe_machine(id).await
}

#[tauri::command]
async fn add_machine(
    app: App<'_>,
    name: String,
    host: String,
    user: String,
    port: Option<u16>,
    icon: String,
) -> Result<Machine, String> {
    app.add_machine(&name, &host, &user, port, &icon)
}

#[tauri::command]
async fn update_machine(
    app: App<'_>,
    id: i64,
    name: String,
    host: String,
    user: String,
    port: Option<u16>,
    icon: String,
) -> Result<Machine, String> {
    app.update_machine(id, &name, &host, &user, port, &icon)
}

#[tauri::command]
async fn delete_machine(app: App<'_>, id: i64) -> Result<(), String> {
    app.delete_machine(id)
}

#[tauri::command]
async fn install_cli(app: App<'_>, machine_id: i64, provider: Provider) -> Result<MachineStatus, String> {
    app.install_cli(machine_id, provider).await
}

#[tauri::command]
async fn list_integrations(app: App<'_>) -> Result<Vec<IntegrationInfo>, String> {
    app.integrations()
}

#[tauri::command]
async fn save_integration(
    app: App<'_>,
    id: String,
    enabled: bool,
    url: String,
    user: String,
    secret: Option<String>,
) -> Result<IntegrationInfo, String> {
    app.save_integration(&id, enabled, &url, &user, secret).await
}

#[tauri::command]
async fn test_integration(app: App<'_>, id: String) -> Result<String, String> {
    app.test_integration(&id).await
}

#[tauri::command]
async fn open_preview(app: App<'_>, machine_id: Option<i64>, port: u16, path: Option<String>) -> Result<PreviewTarget, String> {
    app.open_preview(machine_id, port, path.as_deref().unwrap_or("")).await
}

#[tauri::command]
async fn detect_ports(app: App<'_>, machine_id: Option<i64>) -> Result<Vec<u16>, String> {
    Ok(app.detect_ports(machine_id).await)
}

#[tauri::command]
async fn preview_capabilities(app: App<'_>) -> Result<PreviewCapabilities, String> {
    Ok(app.preview_capabilities().await)
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            // Development gets its own database, so it can't disturb the installed app's threads.
            let file = if cfg!(debug_assertions) { "casper-dev.db" } else { "casper.db" };
            let handle = app.handle().clone();
            let manager = Manager::new(
                store::Store::open(&dir.join(file))?,
                None,
                Box::new(move |s| drop(handle.emit("thread", s))),
            );
            app.manage(manager.clone());
            tauri::async_runtime::spawn(async move {
                let _ = manager.start_mcp().await;
                manager.path().await; // ready before the first message
                loop {
                    tokio::time::sleep(Duration::from_secs(60)).await;
                    manager.reap(IDLE);
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            providers,
            threads,
            open_thread,
            create_thread,
            hand_over,
            send,
            answer,
            stop,
            set_model,
            complete_folder,
            rename_thread,
            delete_thread,
            list_machines,
            probe_machines,
            probe_machine,
            add_machine,
            update_machine,
            delete_machine,
            install_cli,
            list_integrations,
            save_integration,
            test_integration,
            open_preview,
            detect_ports,
            preview_capabilities
        ])
        .build(tauri::generate_context!())
        .expect("casper couldn't start")
        .run(|app, event| {
            if let RunEvent::Exit = event {
                app.state::<Arc<Manager>>().shutdown();
            }
        });
}
