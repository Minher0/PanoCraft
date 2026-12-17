//! PanoCraft desktop app: thin Tauri layer over `panocore`.
//!
//! Every long command runs on a blocking thread, reports progress through the
//! `progress` event and can be interrupted with `cancel`.

use panocore::align::PanoInfo;
use panocore::crop::NRect;
use panocore::engine::{Engine, ToolStatus};
use panocore::fill::Inpainter;
use panocore::job::{is_cancelled, JobCtx};
use panocore::lama::{self, Lama};
use panocore::project::{self, ExportOptions, ExportResult, FillMode, Preview, Project, Source, StitchSettings, View};
use panocore::pto::Pto;
use panocore::video::{self, VideoInfo};
use rayon::prelude::*;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, State};

struct AppState {
    engine: Engine,
    project: Mutex<Option<Project>>,
    preview: Mutex<Option<Preview>>,
    lama: Mutex<Option<Lama>>,
    cancel: Arc<AtomicBool>,
}

type Shared = Arc<AppState>;
type CmdResult<T> = Result<T, String>;

fn err(e: anyhow::Error) -> String {
    if is_cancelled(&e) {
        "cancelled".into()
    } else {
        format!("{e:#}")
    }
}

/// Runs `f` on a blocking thread with a fresh job context.
async fn job<T: Send + 'static>(app: AppHandle, state: &Shared, f: impl FnOnce(&AppState, &JobCtx) -> anyhow::Result<T> + Send + 'static) -> CmdResult<T> {
    let state = state.clone();
    state.cancel.store(false, Ordering::SeqCst);
    let ctx = JobCtx::new(state.cancel.clone(), move |e| {
        let _ = app.emit("progress", e);
    });
    tauri::async_runtime::spawn_blocking(move || f(&state, &ctx)).await.map_err(|e| e.to_string())?.map_err(err)
}

#[derive(Serialize)]
struct AppStatus {
    version: &'static str,
    tools: Vec<ToolStatus>,
    engine_ready: bool,
    ai_runtime: bool,
    ai_model: bool,
}

#[tauri::command]
fn app_status(state: State<'_, Shared>) -> AppStatus {
    let tools = state.engine.status();
    AppStatus {
        version: env!("CARGO_PKG_VERSION"),
        engine_ready: tools.iter().all(|t| t.found),
        tools,
        ai_runtime: state.engine.onnxruntime.as_ref().map_or(false, |p| p.is_file()),
        ai_model: lama::model_available(),
    }
}

#[derive(Serialize)]
struct SourceSummary {
    kind: &'static str,
    files: Vec<String>,
    /// Small JPEGs: one per photo, or a strip of frames for a video.
    thumbs: Vec<String>,
    video: Option<VideoInfo>,
}

fn thumb(src: &Path, dst: &Path) -> anyhow::Result<()> {
    let img = image::open(src)?;
    img.thumbnail(360, 360).to_rgb8().save(dst)?;
    Ok(())
}

#[tauri::command]
async fn open_sources(app: AppHandle, state: State<'_, Shared>, paths: Vec<String>) -> CmdResult<SourceSummary> {
    let app2 = app.clone();
    job(app, state.inner(), move |st, ctx| {
        let files: Vec<PathBuf> = expand(paths.iter().map(PathBuf::from).collect());
        let project = Project::create(&st.engine, &files)?;
        let tdir = project.dir.join("thumbs");
        std::fs::create_dir_all(&tdir)?;
        let summary = match &project.source {
            Source::Photos { files } => {
                ctx.report("prepare", "Lecture des photos…", 0.0);
                let thumbs: Vec<String> = files
                    .par_iter()
                    .enumerate()
                    .map(|(i, f)| {
                        let t = tdir.join(format!("t{i:04}.jpg"));
                        match thumb(f, &t) {
                            Ok(()) => t.to_string_lossy().into_owned(),
                            Err(_) => String::new(),
                        }
                    })
                    .collect();
                SourceSummary { kind: "photos", files: files.iter().map(|f| f.to_string_lossy().into_owned()).collect(), thumbs, video: None }
            }
            Source::Video { file, info } => {
                // let the <video> element play the original file
                let _ = app2.asset_protocol_scope().allow_file(file);
                let n = 8;
                let mut thumbs = Vec::new();
                for k in 0..n {
                    ctx.check()?;
                    let t = info.duration * (k as f64 + 0.5) / n as f64;
                    let p = tdir.join(format!("v{k:02}.jpg"));
                    if video::thumbnail(&st.engine, file, t, &p, 320).is_ok() {
                        thumbs.push(p.to_string_lossy().into_owned());
                    }
                    ctx.report("prepare", "Lecture de la vidéo…", (k + 1) as f32 / n as f32);
                }
                SourceSummary { kind: "video", files: vec![file.to_string_lossy().into_owned()], thumbs, video: Some(info.clone()) }
            }
        };
        if let Some(old) = st.project.lock().unwrap().replace(project) {
            old.discard();
        }
        *st.preview.lock().unwrap() = None;
        Ok(summary)
    })
    .await
}

/// Folders dropped on the window are expanded to the photos/videos they contain.
fn expand(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for p in paths {
        if p.is_dir() {
            if let Ok(rd) = std::fs::read_dir(&p) {
                let mut v: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|f| project::is_image(f) || video::is_video(f)).collect();
                v.sort();
                out.extend(v);
            }
        } else {
            out.push(p);
        }
    }
    out
}

#[derive(Serialize)]
struct StitchOutcome {
    info: PanoInfo,
    preview: Preview,
    images: usize,
}

const PREVIEW_WIDTH: u32 = 2200;

#[tauri::command]
async fn stitch(app: AppHandle, state: State<'_, Shared>, settings: StitchSettings) -> CmdResult<StitchOutcome> {
    job(app, state.inner(), move |st, ctx| {
        let mut guard = st.project.lock().unwrap();
        let project = guard.as_mut().ok_or_else(|| anyhow::anyhow!("aucune source ouverte"))?;
        project.prepare(&st.engine, &settings, &ctx.sub(0.0, 0.2))?;
        let info = project.align(&st.engine, &settings, &ctx.sub(0.2, 0.9))?;
        let preview = project.preview(&st.engine, PREVIEW_WIDTH, &ctx.sub(0.9, 1.0))?;
        *st.preview.lock().unwrap() = Some(preview.clone());
        Ok(StitchOutcome { info, preview, images: project.images.len() })
    })
    .await
}

#[tauri::command]
async fn set_view(app: AppHandle, state: State<'_, Shared>, view: View) -> CmdResult<Preview> {
    job(app, state.inner(), move |st, ctx| {
        let mut guard = st.project.lock().unwrap();
        let project = guard.as_mut().ok_or_else(|| anyhow::anyhow!("aucun panorama"))?;
        let previous = project.view;
        if let Err(e) = project.set_view(&st.engine, view, &ctx.sub(0.0, 0.2)) {
            // keep the last good view
            let _ = project.set_view(&st.engine, previous, &JobCtx::silent());
            return Err(e);
        }
        let preview = project.preview(&st.engine, PREVIEW_WIDTH, &ctx.sub(0.2, 1.0))?;
        *st.preview.lock().unwrap() = Some(preview.clone());
        Ok(preview)
    })
    .await
}

fn ensure_lama<'a>(st: &'a AppState, slot: &'a mut Option<Lama>, ctx: &JobCtx) -> anyhow::Result<&'a mut Lama> {
    if slot.is_none() {
        let ort = st.engine.onnxruntime.clone().ok_or_else(|| anyhow::anyhow!("ONNX Runtime absent de l'installation"))?;
        let model = lama::download_model(ctx)?;
        ctx.report("fill", "Chargement du modèle IA…", 0.0);
        *slot = Some(Lama::load(&ort, &model)?);
    }
    Ok(slot.as_mut().unwrap())
}

#[derive(Serialize)]
struct FillPreview {
    path: String,
    crop: NRect,
    device: String,
}

#[tauri::command]
async fn preview_fill(app: AppHandle, state: State<'_, Shared>, crop: NRect, mode: FillMode) -> CmdResult<FillPreview> {
    job(app, state.inner(), move |st, ctx| {
        let preview = st.preview.lock().unwrap().clone().ok_or_else(|| anyhow::anyhow!("aucun aperçu"))?;
        let guard = st.project.lock().unwrap();
        let project = guard.as_ref().ok_or_else(|| anyhow::anyhow!("aucun panorama"))?;
        let mut lama_slot = st.lama.lock().unwrap();
        let (inp, device): (Option<&mut dyn Inpainter>, String) = if mode == FillMode::Ai {
            let l = ensure_lama(st, &mut lama_slot, ctx)?;
            let d = l.device.clone();
            (Some(l as &mut dyn Inpainter), d)
        } else {
            (None, "rapide".into())
        };
        let path = project.preview_fill(&preview, crop, inp, ctx)?;
        Ok(FillPreview { path: path.to_string_lossy().into_owned(), crop, device })
    })
    .await
}

/// Async so that waiting for the project lock never blocks the UI thread.
#[tauri::command]
async fn full_size(state: State<'_, Shared>) -> CmdResult<(u32, u32)> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let guard = state.project.lock().unwrap();
        guard.as_ref().ok_or_else(|| "aucun panorama".to_string())?.full_size().map_err(err)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn export(app: AppHandle, state: State<'_, Shared>, options: ExportOptions) -> CmdResult<ExportResult> {
    job(app, state.inner(), move |st, ctx| {
        let guard = st.project.lock().unwrap();
        let project = guard.as_ref().ok_or_else(|| anyhow::anyhow!("aucun panorama"))?;
        let mut lama_slot = st.lama.lock().unwrap();
        let inp: Option<&mut dyn Inpainter> = if options.fill == FillMode::Ai { Some(ensure_lama(st, &mut lama_slot, &ctx.sub(0.0, 0.05))? as &mut dyn Inpainter) } else { None };
        project.export(&st.engine, &options, inp, ctx)
    })
    .await
}

#[tauri::command]
async fn download_model(app: AppHandle, state: State<'_, Shared>) -> CmdResult<()> {
    job(app, state.inner(), |_, ctx| lama::download_model(ctx).map(|_| ())).await
}

/// Saves the current project for Hugin, pointing at the original photos
/// (video frames are copied next to the project).
#[tauri::command]
async fn save_hugin_project(app: AppHandle, state: State<'_, Shared>, path: String) -> CmdResult<()> {
    job(app, state.inner(), move |st, _ctx| {
        let guard = st.project.lock().unwrap();
        let project = guard.as_ref().ok_or_else(|| anyhow::anyhow!("aucun panorama"))?;
        let mut pto: Pto = project.current_pto()?;
        let dst = PathBuf::from(&path);
        let originals: Vec<PathBuf> = match &project.source {
            Source::Photos { files } => files.clone(),
            Source::Video { .. } => {
                let dir = dst.with_extension("").with_file_name(format!("{}_images", dst.file_stem().unwrap_or_default().to_string_lossy()));
                std::fs::create_dir_all(&dir)?;
                project
                    .images
                    .iter()
                    .map(|f| {
                        let to = dir.join(f.file_name().unwrap());
                        std::fs::copy(f, &to)?;
                        Ok(to)
                    })
                    .collect::<anyhow::Result<Vec<_>>>()?
            }
        };
        for (img, orig) in pto.images_mut().into_iter().zip(&originals) {
            img.set_str("n", &orig.to_string_lossy());
        }
        pto.save(&dst)
    })
    .await
}

#[tauri::command]
fn cancel(state: State<'_, Shared>) {
    state.cancel.store(true, Ordering::SeqCst);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    project::cleanup_old_projects(3);
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            // previews live in the working folder, which may be outside the default asset scope
            let _ = app.asset_protocol_scope().allow_directory(project::work_root(), true);
            let state: Shared = Arc::new(AppState { engine: Engine::discover(), project: Mutex::new(None), preview: Mutex::new(None), lama: Mutex::new(None), cancel: Arc::new(AtomicBool::new(false)) });
            app.manage(state);
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::Destroyed = event {
                if let Some(st) = window.try_state::<Shared>() {
                    st.cancel.store(true, Ordering::SeqCst);
                    if let Ok(mut p) = st.project.try_lock() {
                        if let Some(p) = p.take() {
                            p.discard();
                        }
                    }
                }
            }
        })
        .invoke_handler(tauri::generate_handler![app_status, open_sources, stitch, set_view, preview_fill, full_size, export, download_model, save_hugin_project, cancel])
        .run(tauri::generate_context!())
        .expect("erreur au lancement de PanoCraft");
}
