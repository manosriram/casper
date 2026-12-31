pub mod claude;
pub mod store;
pub mod threads;

use std::sync::Arc;
use std::time::Duration;
use tauri::ipc::Channel;
use tauri::{Emitter, Manager as _, RunEvent, State};
use threads::{Manager, Summary, Update};

type App<'a> = State<'a, Arc<Manager>>;

const IDLE: Duration = Duration::from_secs(15 * 60);

#[tauri::command]
fn models() -> [&'static str; 4] {
    claude::MODELS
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
async fn create_thread(app: App<'_>, folder: String, model: String, text: String) -> Result<Summary, String> {
    app.create(&folder, &model, &text).await
}

#[tauri::command]
async fn send(app: App<'_>, id: i64, text: String) -> Result<(), String> {
    app.send(id, &text).await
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
                manager.path().await; // ready before the first message
                loop {
                    tokio::time::sleep(Duration::from_secs(60)).await;
                    manager.reap(IDLE);
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            models, threads, open_thread, create_thread, send, answer, stop, set_model
        ])
        .build(tauri::generate_context!())
        .expect("casper couldn't start")
        .run(|app, event| {
            if let RunEvent::Exit = event {
                app.state::<Arc<Manager>>().shutdown();
            }
        });
}
