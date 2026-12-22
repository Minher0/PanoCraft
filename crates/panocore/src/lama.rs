//! LaMa (Large Mask Inpainting, Apache-2.0) through ONNX Runtime.
//!
//! ONNX Runtime is loaded dynamically (`onnxruntime.dll` shipped next to the
//! app, DirectML build on Windows so any DX12 GPU is used, CPU otherwise).
//! The 200 MB model is downloaded on first use and verified by SHA-256.
//!
//! The downloaded file only provides the weights. Its own graph spells out
//! Fourier transforms as products of 5-dimensional tensors, which DirectML
//! refuses (error 80070057 on the first one). The graph shipped with PanoCraft
//! (`assets/lama_graph.onnx`, made by `scripts/lama_graph.py`) computes the
//! same thing with ordinary matrix products, and reads the weights from the
//! downloaded file. It is also twice as fast on a processor.

use crate::fill::{Inpainter, TILE};
use crate::job::JobCtx;
use anyhow::{anyhow, bail, Context, Result};
use ort::session::Session;
use ort::value::Tensor;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const MODEL_URL: &str = "https://huggingface.co/Carve/LaMa-ONNX/resolve/main/lama_fp32.onnx";
pub const MODEL_SHA256: &str = "1faef5301d78db7dda502fe59966957ec4b79dd64e16f03ed96913c7a4eb68d6";
pub const MODEL_SIZE: u64 = 208_044_816;
pub const MODEL_FILE: &str = "lama_fp32.onnx";

/// Where the model is stored: `%LOCALAPPDATA%\PanoCraft\models` on Windows.
pub fn model_path() -> PathBuf {
    dirs::data_local_dir().unwrap_or_else(std::env::temp_dir).join("PanoCraft").join("models").join(MODEL_FILE)
}

pub fn model_available() -> bool {
    std::fs::metadata(model_path()).map(|m| m.len() == MODEL_SIZE).unwrap_or(false)
}

/// Downloads the model (resumable by restarting, verified by SHA-256).
pub fn download_model(ctx: &JobCtx) -> Result<PathBuf> {
    let dst = model_path();
    if model_available() {
        return Ok(dst);
    }
    std::fs::create_dir_all(dst.parent().unwrap())?;
    let tmp = dst.with_extension("part");
    ctx.report("download", "Téléchargement du modèle IA…", 0.0);
    // system TLS stack (SChannel on Windows): no bundled crypto library
    let provider = if cfg!(target_os = "android") { ureq::tls::TlsProvider::Rustls } else { ureq::tls::TlsProvider::NativeTls };
    let tls = ureq::tls::TlsConfig::builder().provider(provider).build();
    let agent: ureq::Agent = ureq::Agent::config_builder().tls_config(tls).build().into();
    let resp = agent.get(MODEL_URL).call().map_err(|e| anyhow!("téléchargement impossible : {e}"))?;
    let mut reader = resp.into_body().into_reader();
    let mut f = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    let mut total = 0u64;
    loop {
        ctx.check()?;
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        f.write_all(&buf[..n])?;
        total += n as u64;
        ctx.report("download", "Téléchargement du modèle IA…", total as f32 / MODEL_SIZE as f32);
    }
    f.flush()?;
    drop(f);
    let digest = format!("{:x}", hasher.finalize());
    if digest != MODEL_SHA256 {
        let _ = std::fs::remove_file(&tmp);
        bail!("Le modèle téléchargé est corrompu (somme de contrôle invalide).");
    }
    std::fs::rename(&tmp, &dst)?;
    Ok(dst)
}

static ENV: OnceLock<std::result::Result<ort::environment::Environment, String>> = OnceLock::new();

fn environment(ort_lib: &Path) -> Result<&'static ort::environment::Environment> {
    let r = ENV.get_or_init(|| {
        ort::init_from(ort_lib)
            .map_err(|e| e.to_string())
            .and_then(|b| b.with_name("panocraft").build().map_err(|e| e.to_string()))
    });
    r.as_ref().map_err(|e| anyhow!("ONNX Runtime indisponible ({}) : {e}", ort_lib.display()))
}

/// Graph of the model; the weights are in [`MODEL_FILE`], next to it.
static GRAPH: &[u8] = include_bytes!("../assets/lama_graph.onnx");

/// Writes the graph next to the weights and returns its path.
fn install_graph(model: &Path) -> Result<PathBuf> {
    let path = model.with_file_name("lama_graph.onnx");
    if std::fs::read(&path).map_or(true, |b| b != GRAPH) {
        std::fs::write(&path, GRAPH).with_context(|| format!("écriture de {}", path.display()))?;
    }
    Ok(path)
}

pub struct Lama {
    session: Session,
    pub device: String,
    ort_lib: PathBuf,
    model: PathBuf,
}

const CPU: &str = "processeur";

impl Lama {
    /// Loads the model. `ort_lib`: path of onnxruntime.dll / libonnxruntime.so.
    /// The graphics card is used if it proves able to run it.
    pub fn load(ort_lib: &Path, model: &Path) -> Result<Lama> {
        #[cfg(windows)]
        if let Ok(l) = Lama::on_gpu(ort_lib, model) {
            return Ok(l);
        }
        Lama::on_cpu(ort_lib, model)
    }

    #[cfg(windows)]
    fn on_gpu(ort_lib: &Path, model: &Path) -> Result<Lama> {
        let session = Session::builder(environment(ort_lib)?)
            .map_err(|e| anyhow!("{e}"))?
            .with_memory_pattern(false)
            .map_err(|e| anyhow!("{e}"))?
            .with_execution_providers([ort::ep::DirectML::default().build().error_on_failure()])
            .map_err(|e| anyhow!("{e}"))?
            .commit_from_file(install_graph(model)?)
            .map_err(|e| anyhow!("{e}"))?;
        let mut l = Lama { session, device: "carte graphique".into(), ort_lib: ort_lib.into(), model: model.into() };
        // a driver can accept the model and fail (or answer nonsense) afterwards
        l.try_out()?;
        Ok(l)
    }

    fn on_cpu(ort_lib: &Path, model: &Path) -> Result<Lama> {
        let env = environment(ort_lib)?;
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        let open = |file: &Path| -> Result<Session> {
            Session::builder(env)
                .map_err(|e| anyhow!("{e}"))?
                .with_intra_threads(threads)
                .map_err(|e| anyhow!("{e}"))?
                .commit_from_file(file)
                .map_err(|e| anyhow!("{e}"))
                .with_context(|| format!("chargement du modèle {}", file.display()))
        };
        // the downloaded file works by itself on a processor
        let session = install_graph(model).and_then(|g| open(&g)).or_else(|_| open(model))?;
        Ok(Lama { session, device: CPU.into(), ort_lib: ort_lib.into(), model: model.into() })
    }

    /// Runs the model on a small known picture and checks the answer.
    pub fn try_out(&mut self) -> Result<()> {
        let hole = |i: usize| (200..300).contains(&(i % TILE)) && (200..300).contains(&(i / TILE));
        let mask: Vec<f32> = (0..TILE * TILE).map(|i| hole(i) as u8 as f32).collect();
        let rgb: Vec<f32> = (0..3 * TILE * TILE).map(|i| if hole(i % (TILE * TILE)) { 0.0 } else { 0.3 + 0.4 * (i % TILE) as f32 / TILE as f32 }).collect();
        let out = self.run(&rgb, &mask)?;
        // the picture itself comes back unchanged, and the hole looks like it
        let good = out.len() == rgb.len() && out.iter().enumerate().all(|(i, v)| if hole(i % (TILE * TILE)) { (0.1..0.9).contains(v) } else { (v - rgb[i]).abs() < 0.02 });
        if !good {
            let part = |inside: bool| {
                let v: Vec<f32> = out.iter().enumerate().filter(|(i, _)| hole(i % (TILE * TILE)) == inside).map(|(_, v)| *v).collect();
                let (lo, hi) = v.iter().fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
                format!("{lo:.3} à {hi:.3}, moyenne {:.3}", v.iter().sum::<f32>() / v.len().max(1) as f32)
            };
            bail!("réponse incohérente du modèle IA (dans le trou : {} ; autour : {})", part(true), part(false));
        }
        Ok(())
    }

    fn run(&mut self, rgb: &[f32], mask: &[f32]) -> Result<Vec<f32>> {
        let image = Tensor::from_array(([1usize, 3, TILE, TILE], rgb.to_vec())).map_err(|e| anyhow!("{e}"))?;
        let m = Tensor::from_array(([1usize, 1, TILE, TILE], mask.to_vec())).map_err(|e| anyhow!("{e}"))?;
        let outputs = self.session.run(ort::inputs!["image" => image, "mask" => m]).map_err(|e| anyhow!("inférence LaMa : {e}"))?;
        let (_, data) = outputs[0].try_extract_tensor::<f32>().map_err(|e| anyhow!("{e}"))?;
        if data.iter().any(|v| !v.is_finite()) {
            bail!("inférence LaMa : résultat invalide");
        }
        // this export outputs 0..255
        Ok(data.iter().map(|v| (v / 255.0).clamp(0.0, 1.0)).collect())
    }
}

impl Inpainter for Lama {
    fn inpaint(&mut self, rgb: &[f32], mask: &[f32]) -> Result<Vec<f32>> {
        match self.run(rgb, mask) {
            Err(_) if self.device != CPU => {
                // memory full, driver restarted…: slower, but it works
                *self = Lama::on_cpu(&self.ort_lib, &self.model)?;
                self.run(rgb, mask)
            }
            r => r,
        }
    }

    fn max_work_size(&self) -> u32 {
        // a second or two per tile on a processor: keep exports reasonable
        if self.device == CPU {
            640
        } else {
            1024
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs the model and ONNX Runtime (`ORT_DYLIB_PATH`): skipped without them.
    #[test]
    fn graph_matches_the_downloaded_model() {
        let Some(lib) = std::env::var_os("ORT_DYLIB_PATH").map(PathBuf::from).filter(|p| p.is_file()) else { return };
        if !model_available() {
            return;
        }
        let model = model_path();
        let mut ours = Lama::on_cpu(&lib, &model).unwrap();
        ours.try_out().unwrap();
        let mut theirs = Lama { session: Session::builder(environment(&lib).unwrap()).unwrap().commit_from_file(&model).unwrap(), device: CPU.into(), ort_lib: lib, model };
        let hole = |i: usize| i / TILE < 50 || (100..240).contains(&(i % TILE)) && (150..260).contains(&(i / TILE));
        let mask: Vec<f32> = (0..TILE * TILE).map(|i| hole(i) as u8 as f32).collect();
        let rgb: Vec<f32> = (0..3 * TILE * TILE).map(|i| if hole(i % (TILE * TILE)) { 0.0 } else { 0.5 + 0.4 * ((i % TILE) as f32 * 0.07).sin() * ((i / TILE) as f32 * 0.011).cos() }).collect();
        let (a, b) = (ours.run(&rgb, &mask).unwrap(), theirs.run(&rgb, &mask).unwrap());
        assert!(a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 0.004));
    }
}
