//! LaMa (Large Mask Inpainting, Apache-2.0) through ONNX Runtime.
//!
//! ONNX Runtime is loaded dynamically (`onnxruntime.dll` shipped next to the
//! app, DirectML build on Windows so any DX12 GPU is used, CPU otherwise).
//! The 200 MB model is downloaded on first use and verified by SHA-256.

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
    let tls = ureq::tls::TlsConfig::builder().provider(ureq::tls::TlsProvider::NativeTls).build();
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

pub struct Lama {
    session: Session,
    pub device: String,
}

impl Lama {
    /// Loads the model. `ort_lib`: path of onnxruntime.dll / libonnxruntime.so.
    pub fn load(ort_lib: &Path, model: &Path) -> Result<Lama> {
        let env = environment(ort_lib)?;
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        #[cfg(windows)]
        {
            let gpu = Session::builder(env)
                .map_err(|e| anyhow!("{e}"))?
                .with_execution_providers([ort::ep::DirectML::default().build().error_on_failure()])
                .map_err(|e| anyhow!("{e}"))
                .and_then(|mut b| b.commit_from_file(model).map_err(|e| anyhow!("{e}")));
            if let Ok(session) = gpu {
                return Ok(Lama { session, device: "GPU (DirectML)".into() });
            }
        }
        let session = Session::builder(env)
            .map_err(|e| anyhow!("{e}"))?
            .with_intra_threads(threads)
            .map_err(|e| anyhow!("{e}"))?
            .commit_from_file(model)
            .map_err(|e| anyhow!("{e}"))
            .with_context(|| format!("chargement du modèle {}", model.display()))?;
        Ok(Lama { session, device: "CPU".into() })
    }
}

impl Inpainter for Lama {
    fn inpaint(&mut self, rgb: &[f32], mask: &[f32]) -> Result<Vec<f32>> {
        let image = Tensor::from_array(([1usize, 3, TILE, TILE], rgb.to_vec())).map_err(|e| anyhow!("{e}"))?;
        let m = Tensor::from_array(([1usize, 1, TILE, TILE], mask.to_vec())).map_err(|e| anyhow!("{e}"))?;
        let outputs = self.session.run(ort::inputs!["image" => image, "mask" => m]).map_err(|e| anyhow!("inférence LaMa : {e}"))?;
        let (_, data) = outputs[0].try_extract_tensor::<f32>().map_err(|e| anyhow!("{e}"))?;
        // this export outputs 0..255
        Ok(data.iter().map(|v| (v / 255.0).clamp(0.0, 1.0)).collect())
    }

    fn max_work_size(&self) -> u32 {
        // ~3 s per tile on a CPU: keep exports reasonable
        if self.device == "CPU" {
            640
        } else {
            1024
        }
    }
}
