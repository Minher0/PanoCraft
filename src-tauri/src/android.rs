//! What only exists on a phone: files behind a picker, the gallery, sharing,
//! and a notification that keeps long jobs alive with the screen off.
//! The other half is in Kotlin (gen/android/…/PhonePlugin.kt).

use crate::CmdResult;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use tauri::plugin::{Builder, PluginHandle, TauriPlugin};
use tauri::{AppHandle, Manager, Wry};

static PHONE: OnceLock<PluginHandle<Wry>> = OnceLock::new();

pub fn plugin() -> TauriPlugin<Wry> {
    Builder::new("phone")
        .setup(|_, api| {
            let _ = PHONE.set(api.register_android_plugin("app.panocraft", "PhonePlugin")?);
            Ok(())
        })
        .build()
}

fn call<T: serde::de::DeserializeOwned>(command: &str, args: impl Serialize) -> CmdResult<T> {
    let phone = PHONE.get().ok_or("téléphone indisponible")?;
    phone.run_mobile_plugin(command, args).map_err(|e| e.to_string())
}

async fn call_async<T: serde::de::DeserializeOwned + Send + 'static>(command: &'static str, args: serde_json::Value) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(move || call(command, args)).await.map_err(|e| e.to_string())?
}

/// Tells the engine where it may write; before anything else runs.
pub fn prepare(app: &AppHandle) -> anyhow::Result<()> {
    let (cache, data) = (app.path().app_cache_dir()?, app.path().app_data_dir()?);
    for d in [&cache, &data, &projects_dir(app)?] {
        std::fs::create_dir_all(d)?;
    }
    // copies of files chosen last time: projects hold what they need
    let _ = std::fs::remove_dir_all(cache.join("import"));
    let _ = std::fs::remove_dir_all(cache.join("export"));
    std::env::set_var("HOME", &data);
    std::env::set_var("TMPDIR", &cache);
    std::env::set_var("PANOCRAFT_WORK", cache.join("work"));
    // (tests: another place to ask for updates)
    if cfg!(debug_assertions) {
        if let Ok(at) = std::fs::read_to_string(data.join("updates.txt")) {
            std::env::set_var("PANOCRAFT_UPDATES", at.trim());
        }
    }
    // the sky model comes with the libraries: assets are not files
    let hugin = data.join("hugin");
    std::fs::create_dir_all(&hugin)?;
    if let Some(libs) = panocore::engine::library_dir() {
        let link = hugin.join("celeste.model");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(libs.join("libceleste_model.so"), &link)?;
    }
    std::env::set_var("HUGIN_DATA", &hugin);
    let _ = app.asset_protocol_scope().allow_directory(cache.join("import"), true);
    let _ = app.asset_protocol_scope().allow_directory(projects_dir(app)?.join(".vignettes"), true);
    Ok(())
}

pub fn projects_dir(app: &AppHandle) -> anyhow::Result<PathBuf> {
    Ok(app.path().app_data_dir()?.join("files").join("projets"))
}

#[derive(Deserialize)]
struct Picked {
    files: Vec<String>,
}

/// Lets the user choose `photos`, a `video` or a `project`; the files are
/// copied where the engine can read them. Empty when they give up.
#[tauri::command]
pub async fn pick_files(app: AppHandle, kind: String) -> CmdResult<Vec<String>> {
    let base = app.path().app_cache_dir().map_err(|e| e.to_string())?.join("import");
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let dir = base.join(n.to_string());
    let p: Picked = call_async("pick", serde_json::json!({ "kind": kind, "dir": dir })).await?;
    Ok(p.files)
}

/// Where an export is written before it goes to the gallery.
#[tauri::command]
pub fn export_path(app: AppHandle, name: String) -> CmdResult<String> {
    let dir = app.path().app_cache_dir().map_err(|e| e.to_string())?.join("export");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join(safe(&name)).to_string_lossy().into_owned())
}

/// A name that is one, whatever it is made from.
fn safe(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_control() || r#"/\:*?"<>|"#.contains(c) { '_' } else { c }).collect();
    match s.trim().trim_start_matches('.') {
        "" => "panorama".into(),
        s => s.into(),
    }
}

#[derive(Serialize, Deserialize)]
pub struct Published {
    uri: String,
}

/// Puts a picture in the gallery (Images › PanoCraft).
#[tauri::command]
pub async fn publish(path: String) -> CmdResult<Published> {
    let p: Published = call_async("publish", serde_json::json!({ "path": path })).await?;
    let _ = std::fs::remove_file(&path);
    Ok(p)
}

/// Opens a picture of the gallery, or the list of applications to share it
/// (or a file of ours) with.
#[tauri::command]
pub async fn show_file(target: String, share: bool) -> CmdResult<()> {
    call_async::<serde_json::Value>("show", serde_json::json!({ "target": target, "share": share })).await.map(|_| ())
}

#[derive(Serialize)]
pub struct Saved {
    path: String,
    name: String,
    /// Milliseconds since 1970.
    modified: u64,
    size: u64,
    thumb: Option<String>,
}

/// Leaves the screen to what was there before; the work goes on.
#[tauri::command]
pub async fn leave() -> CmdResult<()> {
    call_async::<serde_json::Value>("leave", serde_json::json!({})).await.map(|_| ())
}

/// Picture of a project for the library, beside the projects.
fn thumb_path(project: &Path) -> Option<PathBuf> {
    Some(project.parent()?.join(".vignettes").join(project.file_name()?).with_extension("jpg"))
}

/// Keeps a small picture of a project just saved: what has no empty part.
pub fn keep_thumb(project: &Path, preview: &panocore::project::Preview) -> anyhow::Result<()> {
    let to = thumb_path(project).ok_or_else(|| anyhow::anyhow!("projet sans dossier"))?;
    std::fs::create_dir_all(to.parent().unwrap())?;
    let img = image::open(&preview.path)?;
    let (w, h, r) = (img.width() as f64, img.height() as f64, preview.autocrop);
    let part = img.crop_imm((r.x * w) as u32, (r.y * h) as u32, ((r.w * w) as u32).max(1), ((r.h * h) as u32).max(1));
    part.thumbnail(1100, 600).to_rgb8().save(to)?;
    Ok(())
}

/// The projects kept in the application, last changed first.
#[tauri::command]
pub fn list_projects(app: AppHandle) -> CmdResult<Vec<Saved>> {
    let dir = projects_dir(&app).map_err(|e| e.to_string())?;
    let mut all: Vec<Saved> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| panocore::file::is_project(&e.path()))
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            let modified = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as u64;
            Some(Saved { path: e.path().to_string_lossy().into_owned(), name: e.path().file_stem()?.to_string_lossy().into_owned(), modified, size: m.len(), thumb: thumb_path(&e.path()).filter(|t| t.is_file()).map(|t| t.to_string_lossy().into_owned()) })
        })
        .collect();
    all.sort_by_key(|s| std::cmp::Reverse(s.modified));
    Ok(all)
}

/// A free name for a new project.
#[tauri::command]
pub fn project_path(app: AppHandle, name: String) -> CmdResult<String> {
    let dir = projects_dir(&app).map_err(|e| e.to_string())?;
    let name = safe(&name);
    let file = |n: &str| dir.join(format!("{n}.{}", panocore::file::EXTENSION));
    let free = std::iter::once(name.clone()).chain((2..).map(|k| format!("{name} {k}"))).map(|n| file(&n)).find(|p| !p.exists());
    Ok(free.unwrap_or_else(|| file(&name)).to_string_lossy().into_owned())
}

#[tauri::command]
pub fn delete_project(app: AppHandle, path: String) -> CmdResult<()> {
    let dir = projects_dir(&app).map_err(|e| e.to_string())?;
    let p = Path::new(&path);
    // only what this application keeps there
    if p.parent() != Some(dir.as_path()) || !panocore::file::is_project(p) {
        return Err("ce n'est pas un projet de l'application".into());
    }
    if let Some(t) = thumb_path(p) {
        let _ = std::fs::remove_file(t);
    }
    std::fs::remove_file(p).map_err(|e| e.to_string())
}

/// Opens Android's own screen to replace this application by `file`.
pub async fn install(file: PathBuf) -> CmdResult<()> {
    call_async::<serde_json::Value>("install", serde_json::json!({ "path": file })).await.map(|_| ())
}

/// Notification of the job under way: Android lets it go on with the screen
/// off. `None` when it is over.
pub fn working(state: Option<(&str, &str, f64)>) {
    let _: CmdResult<serde_json::Value> = match state {
        Some((title, text, progress)) => call("work", serde_json::json!({ "title": title, "text": text, "progress": (progress * 100.0).round() as i32 })),
        None => call("rest", serde_json::json!({})),
    };
}
