//! Updating from within the application, on a computer as on a phone: asking
//! (GitHub's releases), fetching, then handing the file to the system.

use crate::{err, lock, CmdResult};
use panocore::job::JobCtx;
use panocore::update::{self, Release};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, State};

#[derive(Default)]
pub struct Updates {
    found: Mutex<Option<Release>>,
    /// Fetched and checked.
    file: Mutex<Option<PathBuf>>,
}

#[derive(Serialize)]
pub struct Update {
    version: String,
    notes: String,
    size: u64,
}

fn folder(app: &AppHandle) -> CmdResult<PathBuf> {
    Ok(app.path().app_cache_dir().map_err(|e| e.to_string())?.join("update"))
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> anyhow::Result<T> + Send + 'static) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?.map_err(err)
}

/// The newer version, if there is one.
#[tauri::command]
pub async fn check_update(app: AppHandle, updates: State<'_, Updates>) -> CmdResult<Option<Update>> {
    let found = blocking(|| update::check(env!("CARGO_PKG_VERSION"))).await?;
    if found.is_none() {
        // the one just installed
        let _ = std::fs::remove_dir_all(folder(&app)?);
    }
    *lock(&updates.found) = found.clone();
    Ok(found.map(|r| Update { version: r.version, notes: r.notes, size: r.size }))
}

/// Fetches it; tells how far with the event `update-progress` (0 to 1).
#[tauri::command]
pub async fn download_update(app: AppHandle, updates: State<'_, Updates>) -> CmdResult<()> {
    let r = lock(&updates.found).clone().ok_or("aucune mise à jour")?;
    let dir = folder(&app)?;
    let ctx = JobCtx::new(Default::default(), move |e| {
        let _ = app.emit("update-progress", e.progress);
    });
    let file = blocking(move || update::download(&r, &dir, &ctx)).await?;
    *lock(&updates.file) = Some(file);
    Ok(())
}

/// Hands it to the system. On Windows the installer waits for nothing: the
/// window must close right after; it opens PanoCraft again when it is done.
#[tauri::command]
pub async fn install_update(updates: State<'_, Updates>) -> CmdResult<()> {
    let file = lock(&updates.file).clone().filter(|f| f.is_file()).ok_or("aucune mise à jour téléchargée")?;
    #[cfg(target_os = "android")]
    return crate::android::install(file).await;
    #[cfg(windows)]
    return std::process::Command::new(&file).args(["/P", "/R", "/UPDATE"]).spawn().map(|_| ()).map_err(|e| format!("installation impossible : {e}"));
    #[cfg(not(any(target_os = "android", windows)))]
    return Err(format!("installez {}", file.display()));
}
