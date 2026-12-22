//! PanoCraft desktop app: thin Tauri layer over `panocore`.
//!
//! Each tab of the window is a document (`Doc`), known by the number the
//! interface gave it. Every long command runs on a blocking thread, reports
//! progress through the `progress` event (with the number of its document) and
//! can be interrupted with `cancel`.

#[cfg(target_os = "android")]
mod android;

use panocore::align::PanoInfo;
use panocore::crop::NRect;
use panocore::engine::{Engine, ToolStatus};
use panocore::file;
use panocore::fill::Inpainter;
use panocore::job::{is_cancelled, JobCtx, ProgressEvent};
use panocore::lama::{self, Lama};
use panocore::project::{self, ExportOptions, ExportResult, FillMode, Preview, Project, Source, StitchSettings, View};
use panocore::pto::Pto;
use panocore::video::{self, VideoInfo};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use tauri::{AppHandle, Emitter, Manager, State};

/// What a tab works on.
#[derive(Default)]
struct Doc {
    /// Held during the whole of a job: one at a time in each tab.
    work: Mutex<Work>,
    cancel: Arc<AtomicBool>,
}

#[derive(Default)]
struct Work {
    project: Option<Project>,
    preview: Option<Preview>,
    summary: Option<SourceSummary>,
}

impl Work {
    fn project(&mut self) -> anyhow::Result<&mut Project> {
        self.project.as_mut().ok_or_else(|| anyhow::anyhow!("aucun panorama ouvert"))
    }
}

struct AppState {
    engine: Engine,
    docs: Mutex<HashMap<u32, Arc<Doc>>>,
    lama: Mutex<Option<Lama>>,
    /// Held by the jobs that keep the whole computer busy: assembling and
    /// exporting several panoramas at once would only fill the memory.
    heavy: Mutex<()>,
    /// Files given on the command line (double-click on a project).
    given: Mutex<Vec<String>>,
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

#[derive(Clone, Serialize)]
struct DocProgress {
    doc: u32,
    #[serde(flatten)]
    event: ProgressEvent,
}

/// A panic in an earlier job must not lock its tab for good.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Waits for `m`, saying why, unless the job is cancelled.
fn wait_for<'a, T>(m: &'a Mutex<T>, why: &str, ctx: &JobCtx) -> anyhow::Result<MutexGuard<'a, T>> {
    let mut told = false;
    loop {
        match m.try_lock() {
            Ok(g) => return Ok(g),
            Err(TryLockError::Poisoned(e)) => return Ok(e.into_inner()),
            Err(TryLockError::WouldBlock) => {
                if !told {
                    ctx.report("wait", why, 0.0);
                    told = true;
                }
                ctx.check()?;
                std::thread::sleep(std::time::Duration::from_millis(150));
            }
        }
    }
}

/// On a phone, a long job shows a notification: Android then lets it go on
/// while another application, or nothing, is on screen. It leaves with the job.
#[derive(Clone)]
struct Notice {
    #[cfg(target_os = "android")]
    shown: Option<Arc<Shown>>,
}

#[cfg(target_os = "android")]
struct Shown(Mutex<std::time::Instant>);

#[cfg(target_os = "android")]
impl Drop for Shown {
    fn drop(&mut self) {
        android::working(None);
    }
}

#[cfg(target_os = "android")]
impl Notice {
    fn new(heavy: bool) -> Notice {
        if heavy {
            android::working(Some(("PanoCraft", "Préparation…", 0.0)));
        }
        Notice { shown: heavy.then(|| Arc::new(Shown(Mutex::new(std::time::Instant::now())))) }
    }

    fn tell(&self, e: &ProgressEvent) {
        let Some(shown) = &self.shown else { return };
        let mut last = lock(&shown.0);
        if last.elapsed().as_millis() > 1000 {
            *last = std::time::Instant::now();
            android::working(Some((&e.label, &e.detail, e.progress as f64)));
        }
    }
}

#[cfg(not(target_os = "android"))]
impl Notice {
    fn new(_: bool) -> Notice {
        Notice {}
    }

    fn tell(&self, _: &ProgressEvent) {}
}

const BUSY: &str = "En attente : un autre onglet utilise le moteur…";

/// Runs `f` on a blocking thread, on the document `doc` (created if needed).
async fn job<T: Send + 'static>(app: AppHandle, state: &Shared, doc: u32, heavy: bool, f: impl FnOnce(&AppState, &mut Work, &JobCtx) -> anyhow::Result<T> + Send + 'static) -> CmdResult<T> {
    let state = state.clone();
    let d = lock(&state.docs).entry(doc).or_default().clone();
    let notice = Notice::new(heavy);
    let told = notice.clone();
    let ctx = JobCtx::new(d.cancel.clone(), move |e| {
        told.tell(e);
        let _ = app.emit("progress", DocProgress { doc, event: e.clone() });
    });
    tauri::async_runtime::spawn_blocking(move || {
        let mut work = lock(&d.work);
        d.cancel.store(false, Ordering::SeqCst);
        let _notice = notice;
        let _turn = if heavy { Some(wait_for(&state.heavy, BUSY, &ctx)?) } else { None };
        f(&state, &mut work, &ctx)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(err)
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

/// Files the app was started with; only told once.
#[tauri::command]
fn given_files(state: State<'_, Shared>) -> Vec<String> {
    std::mem::take(&mut *lock(&state.given))
}

#[derive(Clone, Serialize, Deserialize)]
struct SourceSummary {
    kind: String,
    /// The files as the user knows them.
    files: Vec<String>,
    /// Small JPEGs: one per photo, or a strip of frames for a video.
    thumbs: Vec<String>,
    video: Option<VideoInfo>,
    /// The video of a saved project is not there any more.
    #[serde(default)]
    missing: bool,
}

fn text(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn thumb(src: &Path, dst: &Path) -> anyhow::Result<()> {
    let img = image::open(src)?;
    img.thumbnail(360, 360).to_rgb8().save(dst)?;
    Ok(())
}

#[tauri::command]
async fn open_sources(app: AppHandle, state: State<'_, Shared>, doc: u32, paths: Vec<String>) -> CmdResult<SourceSummary> {
    let app2 = app.clone();
    job(app, state.inner(), doc, false, move |st, work, ctx| {
        let files: Vec<PathBuf> = expand(paths.iter().map(PathBuf::from).collect());
        let project = Project::create(&st.engine, &files)?;
        let tdir = project.dir.join("thumbs");
        std::fs::create_dir_all(&tdir)?;
        let summary = match &project.source {
            Source::Photos { files } => {
                let done = std::sync::atomic::AtomicUsize::new(0);
                let thumbs: Vec<String> = files
                    .par_iter()
                    .enumerate()
                    .map(|(i, f)| {
                        let t = tdir.join(format!("t{i:04}.jpg"));
                        let made = thumb(f, &t).is_ok();
                        ctx.count("open", "Lecture des photos…", done.fetch_add(1, Ordering::Relaxed) + 1, files.len(), "photos");
                        if made { text(&t) } else { String::new() }
                    })
                    .collect();
                SourceSummary { kind: "photos".into(), files: files.iter().map(|f| text(f)).collect(), thumbs, video: None, missing: false }
            }
            Source::Video { file, info } => {
                // let the <video> element play the original file
                let _ = app2.asset_protocol_scope().allow_file(file);
                let n = 8;
                let mut thumbs = Vec::new();
                for k in 0..n {
                    ctx.check()?;
                    ctx.count("open", "Lecture de la vidéo…", k, n, "vignettes");
                    let t = info.duration * (k as f64 + 0.5) / n as f64;
                    let p = tdir.join(format!("v{k:02}.jpg"));
                    if video::thumbnail(&st.engine, file, t, &p, 320).is_ok() {
                        thumbs.push(text(&p));
                    }
                }
                SourceSummary { kind: "video".into(), files: vec![text(file)], thumbs, video: Some(info.clone()), missing: false }
            }
        };
        if let Some(old) = work.project.replace(project) {
            old.discard();
        }
        work.preview = None;
        work.summary = Some(summary.clone());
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
    view: View,
}

const PREVIEW_WIDTH: u32 = 2200;

#[tauri::command]
async fn stitch(app: AppHandle, state: State<'_, Shared>, doc: u32, settings: StitchSettings) -> CmdResult<StitchOutcome> {
    job(app, state.inner(), doc, true, move |st, work, ctx| {
        let project = work.project()?;
        // reading a video takes about as long as matching its images
        let ready = if matches!(project.source, Source::Video { .. }) { 0.4 } else { 0.05 };
        project.prepare(&st.engine, &settings, &ctx.sub(0.0, ready))?;
        let info = project.align(&st.engine, &settings, &ctx.sub(ready, 0.92))?;
        let shown = ctx.sub(0.92, 0.99).as_stage("preview");
        match project.prepare_views(&st.engine, PREVIEW_WIDTH, &shown) {
            Err(e) if is_cancelled(&e) => return Err(e),
            // the previews are rendered from the images instead
            _ => {}
        }
        let preview = project.preview(&st.engine, PREVIEW_WIDTH, &ctx.sub(0.99, 1.0).as_stage("preview"))?;
        let outcome = StitchOutcome { info, preview: preview.clone(), images: project.images.len(), view: project.view };
        work.preview = Some(preview);
        Ok(outcome)
    })
    .await
}

#[tauri::command]
async fn set_view(app: AppHandle, state: State<'_, Shared>, doc: u32, view: View) -> CmdResult<Preview> {
    job(app, state.inner(), doc, false, move |st, work, ctx| {
        let project = work.project()?;
        let previous = project.view;
        if let Err(e) = project.set_view(&st.engine, view, &ctx.sub(0.0, 0.2)) {
            // keep the last good view
            let _ = project.set_view(&st.engine, previous, &JobCtx::silent());
            return Err(e);
        }
        let preview = project.preview(&st.engine, PREVIEW_WIDTH, &ctx.sub(0.2, 1.0))?;
        work.preview = Some(preview.clone());
        Ok(preview)
    })
    .await
}

fn ensure_lama<'a>(st: &'a AppState, slot: &'a mut Option<Lama>, ctx: &JobCtx) -> anyhow::Result<&'a mut Lama> {
    if slot.is_none() {
        let ort = st.engine.onnxruntime.clone().ok_or_else(|| anyhow::anyhow!("ONNX Runtime absent de l'installation"))?;
        let model = lama::download_model(ctx)?;
        ctx.report("model", "Mise en route de l'IA…", 0.0);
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
async fn preview_fill(app: AppHandle, state: State<'_, Shared>, doc: u32, crop: NRect, mode: FillMode) -> CmdResult<FillPreview> {
    job(app, state.inner(), doc, false, move |st, work, ctx| {
        let preview = work.preview.clone().ok_or_else(|| anyhow::anyhow!("aucun aperçu"))?;
        let project = work.project()?;
        let (path, device) = if mode == FillMode::Ai {
            let mut slot = wait_for(&st.lama, BUSY, ctx)?;
            let l = ensure_lama(st, &mut slot, &ctx.sub(0.0, 0.3))?;
            let path = project.preview_fill(&preview, crop, Some(l as &mut dyn Inpainter), &ctx.sub(0.3, 1.0))?;
            (path, l.device.clone())
        } else {
            (project.preview_fill(&preview, crop, None, ctx)?, "rapide".into())
        };
        Ok(FillPreview { path: text(&path), crop, device })
    })
    .await
}

/// Async so that waiting for a job never blocks the UI thread.
#[tauri::command]
async fn full_size(app: AppHandle, state: State<'_, Shared>, doc: u32) -> CmdResult<(u32, u32)> {
    job(app, state.inner(), doc, false, |_, work, _| work.project()?.full_size()).await
}

#[tauri::command]
async fn export(app: AppHandle, state: State<'_, Shared>, doc: u32, options: ExportOptions) -> CmdResult<ExportResult> {
    job(app, state.inner(), doc, true, move |st, work, ctx| {
        let project = work.project()?;
        if options.fill != FillMode::Ai {
            return project.export(&st.engine, &options, None, ctx);
        }
        let mut slot = wait_for(&st.lama, BUSY, ctx)?;
        let l = ensure_lama(st, &mut slot, &ctx.sub(0.0, 0.03))?;
        project.export(&st.engine, &options, Some(l as &mut dyn Inpainter), &ctx.sub(0.03, 1.0))
    })
    .await
}

/// Saves the document as a PanoCraft project. `ui`: what the interface wants
/// to find again (crop, export settings…).
#[tauri::command]
async fn save_project(app: AppHandle, state: State<'_, Shared>, doc: u32, path: String, ui: serde_json::Value) -> CmdResult<String> {
    job(app, state.inner(), doc, false, move |_, work, ctx| {
        let mut path = PathBuf::from(path);
        if !file::is_project(&path) {
            path.as_mut_os_string().push(format!(".{}", file::EXTENSION));
        }
        let summary = work.summary.clone().ok_or_else(|| anyhow::anyhow!("rien à enregistrer"))?;
        let project = work.project.as_ref().ok_or_else(|| anyhow::anyhow!("rien à enregistrer"))?;
        let thumbs: Vec<PathBuf> = summary.thumbs.iter().map(PathBuf::from).collect();
        file::save(project, work.preview.as_ref(), &thumbs, serde_json::json!({ "summary": summary, "state": ui }), &path, ctx)?;
        #[cfg(target_os = "android")]
        if let Some(p) = &work.preview {
            let _ = android::keep_thumb(&path, p);
        }
        Ok(text(&path))
    })
    .await
}

/// Summary of a project saved without one, from the images it contains.
fn summary_of(project: &Project) -> anyhow::Result<SourceSummary> {
    let dir = project.dir.join("thumbs");
    std::fs::create_dir_all(&dir)?;
    let thumbs = |images: Vec<&PathBuf>| -> Vec<String> {
        images
            .par_iter()
            .enumerate()
            .map(|(i, f)| {
                let t = dir.join(format!("t{i:04}.jpg"));
                if thumb(f, &t).is_ok() { text(&t) } else { String::new() }
            })
            .collect()
    };
    Ok(match &project.source {
        Source::Photos { files } => SourceSummary { kind: "photos".into(), files: files.iter().map(|f| text(f)).collect(), thumbs: thumbs(files.iter().collect()), video: None, missing: false },
        Source::Video { file, info } => {
            let n = project.images.len();
            let some = (0..n.min(8)).map(|k| &project.images[k * n / n.min(8)]).collect();
            SourceSummary { kind: "video".into(), files: vec![text(file)], thumbs: thumbs(some), video: Some(info.clone()), missing: false }
        }
    })
}

#[derive(Serialize)]
struct OpenedProject {
    summary: SourceSummary,
    outcome: Option<StitchOutcome>,
    ui: serde_json::Value,
}

#[tauri::command]
async fn open_project(app: AppHandle, state: State<'_, Shared>, doc: u32, path: String) -> CmdResult<OpenedProject> {
    let app2 = app.clone();
    job(app, state.inner(), doc, false, move |_, work, ctx| {
        let mut o = file::open(Path::new(&path), ctx)?;
        let mut summary = match serde_json::from_value::<SourceSummary>(o.ui["summary"].take()) {
            Ok(mut summary) => {
                // thumbnails that could not be made have no file
                let mut thumbs = o.thumbs.iter();
                summary.thumbs = summary.thumbs.iter().map(|t| if t.is_empty() { String::new() } else { thumbs.next().map(|t| text(t)).unwrap_or_default() }).collect();
                summary
            }
            // saved by panocraft-cli
            Err(_) => summary_of(&o.project)?,
        };
        summary.missing = o.video_missing;
        if let Source::Video { file, .. } = &o.project.source {
            summary.files = vec![text(file)];
            if !o.video_missing {
                let _ = app2.asset_protocol_scope().allow_file(file);
            }
        }
        let outcome = match (&o.project.info, &o.preview) {
            (Some(info), Some(preview)) => Some(StitchOutcome { info: info.clone(), preview: preview.clone(), images: o.project.images.len(), view: o.project.view }),
            _ => None,
        };
        if let Some(old) = work.project.replace(o.project) {
            old.discard();
        }
        work.preview = o.preview;
        work.summary = Some(summary.clone());
        Ok(OpenedProject { summary, outcome, ui: o.ui["state"].take() })
    })
    .await
}

/// Forgets a document (its tab was closed) and its working files.
#[tauri::command]
fn close_doc(state: State<'_, Shared>, doc: u32) {
    if let Some(d) = lock(&state.docs).remove(&doc) {
        d.cancel.store(true, Ordering::SeqCst);
        // once its job has stopped
        std::thread::spawn(move || {
            if let Some(p) = lock(&d.work).project.take() {
                p.discard();
            }
        });
    }
}

/// Saves the current project for Hugin, pointing at the original photos
/// (video frames are copied next to the project).
#[tauri::command]
async fn save_hugin_project(app: AppHandle, state: State<'_, Shared>, doc: u32, path: String) -> CmdResult<()> {
    job(app, state.inner(), doc, false, move |_, work, ctx| {
        let project = work.project()?;
        let mut pto: Pto = project.current_pto()?;
        let dst = PathBuf::from(&path);
        // photos of a reopened project may only exist in its working folder
        let lasting = |f: &PathBuf| f.is_file() && !f.starts_with(&project.dir);
        let originals: Vec<PathBuf> = match &project.source {
            Source::Photos { files } if files.iter().all(lasting) => files.clone(),
            _ => {
                let dir = dst.with_extension("").with_file_name(format!("{}_images", dst.file_stem().unwrap_or_default().to_string_lossy()));
                std::fs::create_dir_all(&dir)?;
                let n = project.images.len();
                project
                    .images
                    .iter()
                    .enumerate()
                    .map(|(k, f)| {
                        ctx.count("save", "Copie des images…", k, n, "images");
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
fn cancel(state: State<'_, Shared>, doc: u32) {
    if let Some(d) = lock(&state.docs).get(&doc) {
        d.cancel.store(true, Ordering::SeqCst);
    }
}

/// Files among command line arguments (the first one is the program).
fn files_of(args: impl IntoIterator<Item = String>, cwd: &Path) -> Vec<String> {
    args.into_iter().skip(1).filter(|a| !a.starts_with("--")).map(|a| cwd.join(a)).filter(|p| p.exists()).map(|p| text(&p)).collect()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let mut app = tauri::Builder::default();
    // opening a project while PanoCraft is running: a new tab, not a new window
    #[cfg(windows)]
    {
        app = app.plugin(tauri_plugin_single_instance::init(|app, args, cwd| {
            let _ = app.emit("open-files", files_of(args, Path::new(&cwd)));
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
        }));
    }
    app = app.plugin(tauri_plugin_dialog::init()).plugin(tauri_plugin_opener::init());
    #[cfg(target_os = "android")]
    {
        app = app.plugin(android::plugin());
    }
    app.setup(|app| {
        #[cfg(target_os = "android")]
        android::prepare(app.handle())?;
        project::cleanup_old_projects(3);
        // previews live in the working folder, which may be outside the default asset scope
        let _ = app.asset_protocol_scope().allow_directory(project::work_root(), true);
        let given = files_of(std::env::args(), &std::env::current_dir().unwrap_or_default());
        let state: Shared = Arc::new(AppState { engine: Engine::discover(), docs: Default::default(), lama: Mutex::new(None), heavy: Mutex::new(()), given: Mutex::new(given) });
        app.manage(state);
        // the window is dark until the page is there: not on a light desktop
        #[cfg(desktop)]
        if let Some(w) = app.get_webview_window("main") {
            if matches!(w.theme(), Ok(tauri::Theme::Light)) {
                let _ = w.set_background_color(Some(tauri::window::Color(0xec, 0xec, 0xef, 0xff)));
            }
        }
        Ok(())
    })
    .on_window_event(|window, event| {
        if let tauri::WindowEvent::Destroyed = event {
            if let Some(st) = window.try_state::<Shared>() {
                let docs: Vec<Arc<Doc>> = lock(&st.docs).drain().map(|d| d.1).collect();
                docs.iter().for_each(|d| d.cancel.store(true, Ordering::SeqCst));
                // the tools under way are killed within a tenth of a second
                std::thread::sleep(std::time::Duration::from_millis(if docs.iter().any(|d| d.work.try_lock().is_err()) { 400 } else { 0 }));
                for d in docs {
                    if let Some(p) = d.work.try_lock().ok().and_then(|mut w| w.project.take()) {
                        p.discard();
                    }
                }
            }
        }
    })
    .invoke_handler(tauri::generate_handler![
        app_status,
        given_files,
        open_sources,
        stitch,
        set_view,
        preview_fill,
        full_size,
        export,
        save_project,
        open_project,
        close_doc,
        save_hugin_project,
        cancel,
        #[cfg(target_os = "android")]
        android::pick_files,
        #[cfg(target_os = "android")]
        android::export_path,
        #[cfg(target_os = "android")]
        android::publish,
        #[cfg(target_os = "android")]
        android::show_file,
        #[cfg(target_os = "android")]
        android::leave,
        #[cfg(target_os = "android")]
        android::list_projects,
        #[cfg(target_os = "android")]
        android::project_path,
        #[cfg(target_os = "android")]
        android::delete_project
    ])
    .run(tauri::generate_context!())
    .expect("erreur au lancement de PanoCraft");
}
