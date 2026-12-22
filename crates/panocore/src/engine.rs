//! Locating and running the external tools (Hugin command line tools, enblend, ffmpeg).

use crate::job::{Cancelled, JobCtx};
use anyhow::{anyhow, bail, Result};
use std::collections::VecDeque;
use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

/// Where the external tools live.
///
/// Layout of a bundled engine folder (what `scripts/fetch-engine.ps1` produces):
/// ```text
/// engine/
///   hugin/bin/{cpfind,nona,enblend,...}.exe   + hugin/share/hugin/data/celeste.model
///   ffmpeg/bin/ffmpeg.exe
///   onnxruntime/onnxruntime.dll, DirectML.dll
/// ```
#[derive(Debug, Clone, Default)]
pub struct Engine {
    pub hugin_bin: Option<PathBuf>,
    pub ffmpeg_bin: Option<PathBuf>,
    pub onnxruntime: Option<PathBuf>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ToolStatus {
    pub name: String,
    pub found: bool,
}

pub const HUGIN_TOOLS: &[&str] = &["pto_gen", "cpfind", "cpclean", "linefind", "autooptimiser", "pano_modify", "nona", "enblend", "verdandi"];

impl Engine {
    /// Finds the engine folder: `$PANOCRAFT_ENGINE`, then `engine/` next to the
    /// executable (or one/two levels up, for dev builds), else tools from `PATH`.
    pub fn discover() -> Engine {
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Some(p) = std::env::var_os("PANOCRAFT_ENGINE") {
            candidates.push(PathBuf::from(p));
        }
        if let Ok(exe) = std::env::current_exe() {
            let mut dir = exe.parent().map(Path::to_path_buf);
            for _ in 0..4 {
                if let Some(d) = dir {
                    candidates.push(d.join("engine"));
                    dir = d.parent().map(Path::to_path_buf);
                }
            }
        }
        for c in candidates {
            if c.join("hugin").join("bin").is_dir() {
                return Engine::from_dir(&c);
            }
        }
        #[cfg(target_os = "android")]
        if let Some(libs) = library_dir() {
            return Engine { onnxruntime: Some(libs.join("libonnxruntime.so")).filter(|p| p.is_file()), ffmpeg_bin: Some(libs.clone()), hugin_bin: Some(libs) };
        }
        // development setup: tools on PATH, ONNX Runtime given explicitly
        Engine { onnxruntime: std::env::var_os("ORT_DYLIB_PATH").map(PathBuf::from), ..Engine::default() }
    }

    pub fn from_dir(dir: &Path) -> Engine {
        let ort_name = if cfg!(windows) { "onnxruntime.dll" } else if cfg!(target_os = "macos") { "libonnxruntime.dylib" } else { "libonnxruntime.so" };
        // installed app: next to the executable (so DirectML.dll is found by the
        // standard DLL search); development: engine/onnxruntime
        let candidates = [dir.parent().map(|p| p.join(ort_name)), Some(dir.join("onnxruntime").join(ort_name))];
        let ort = candidates.into_iter().flatten().find(|p| p.is_file());
        Engine {
            hugin_bin: Some(dir.join("hugin").join("bin")),
            ffmpeg_bin: Some(dir.join("ffmpeg").join("bin")).filter(|p| p.is_dir()),
            onnxruntime: ort.or_else(|| std::env::var_os("ORT_DYLIB_PATH").map(PathBuf::from)),
        }
    }

    fn exe_name(name: &str) -> String {
        if cfg!(windows) {
            format!("{name}.exe")
        } else {
            name.to_string()
        }
    }

    /// Full path of a tool, or its bare name to be resolved through `PATH`.
    pub fn tool_path(&self, name: &str) -> PathBuf {
        let dir = if name == "ffmpeg" || name == "ffprobe" { &self.ffmpeg_bin } else { &self.hugin_bin };
        if let Some(d) = dir {
            // (in an Android application, programs can only be run from the
            // folder of its libraries, under a library's name)
            for file in [Self::exe_name(name), format!("lib{name}.so")] {
                let p = d.join(file);
                if p.is_file() {
                    return p;
                }
            }
        }
        PathBuf::from(Self::exe_name(name))
    }

    fn resolve(&self, name: &str) -> Option<PathBuf> {
        let p = self.tool_path(name);
        if p.is_absolute() {
            return Some(p);
        }
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path).map(|d| d.join(&p)).find(|c| c.is_file())
    }

    /// Which required tools are missing.
    pub fn status(&self) -> Vec<ToolStatus> {
        HUGIN_TOOLS
            .iter()
            .chain(["ffmpeg"].iter())
            .map(|n| ToolStatus { name: n.to_string(), found: self.resolve(n).is_some() })
            .collect()
    }

    pub fn ensure_ready(&self) -> Result<()> {
        let missing: Vec<String> = self.status().into_iter().filter(|s| !s.found).map(|s| s.name).collect();
        if missing.is_empty() {
            Ok(())
        } else {
            bail!("Moteur incomplet, outils introuvables : {}", missing.join(", "))
        }
    }

    /// A `Command` for a tool, configured not to pop up console windows on Windows.
    pub fn command(&self, name: &str) -> Command {
        let mut cmd = Command::new(self.tool_path(name));
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        cmd.stdin(Stdio::null());
        // By default the threads of Hugin's tools wait for each other by
        // spinning: on a busy computer, enblend gets more than ten times slower.
        if std::env::var_os("OMP_WAIT_POLICY").is_none() {
            cmd.env("OMP_WAIT_POLICY", "passive");
        }
        cmd
    }

    /// Runs a tool to completion, streaming its output lines (split on `\n` and `\r`)
    /// to `on_line`. Kills it if the job is cancelled. Errors carry the last lines of output.
    pub fn run<S: AsRef<OsStr>>(&self, name: &str, args: &[S], cwd: &Path, ctx: &JobCtx, on_line: &mut dyn FnMut(&str)) -> Result<()> {
        let mut cmd = self.command(name);
        cmd.args(args).current_dir(cwd).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| anyhow!("impossible de lancer {name} ({}) : {e}", self.tool_path(name).display()))?;
        let (tx, rx) = mpsc::channel::<String>();
        let readers: Vec<_> = [child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>), child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>)]
            .into_iter()
            .flatten()
            .map(|r| {
                let tx = tx.clone();
                std::thread::spawn(move || split_lines(r, |l| {
                    let _ = tx.send(l);
                }))
            })
            .collect();
        drop(tx);
        let mut tail: VecDeque<String> = VecDeque::new();
        let status = loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(line) => {
                    on_line(&line);
                    if tail.len() == 30 {
                        tail.pop_front();
                    }
                    tail.push_back(line);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break wait_or_kill(&mut child, ctx)?,
            }
            if ctx.is_cancelled() {
                kill(&mut child);
                return Err(Cancelled.into());
            }
        };
        for r in readers {
            let _ = r.join();
        }
        if !status.success() {
            let lines: Vec<String> = tail.into_iter().filter(|l| !l.trim().is_empty()).collect();
            bail!("{name} a échoué ({status}) :\n{}", lines.join("\n"));
        }
        Ok(())
    }

    /// Runs a tool and returns all of its output.
    pub fn run_capture<S: AsRef<OsStr>>(&self, name: &str, args: &[S], cwd: &Path, ctx: &JobCtx) -> Result<String> {
        let mut out = String::new();
        self.run(name, args, cwd, ctx, &mut |l| {
            out.push_str(l);
            out.push('\n');
        })?;
        Ok(out)
    }
}

/// Where Android unpacked the libraries of the application: the folder this
/// very code was loaded from.
#[cfg(target_os = "android")]
pub fn library_dir() -> Option<PathBuf> {
    let maps = std::fs::read_to_string("/proc/self/maps").ok()?;
    maps.lines()
        .filter_map(|l| l.find('/').map(|i| Path::new(&l[i..])))
        .filter(|p| p.extension().is_some_and(|e| e == "so"))
        .filter_map(Path::parent)
        .find(|d| d.join("libcpfind.so").is_file())
        .map(Path::to_path_buf)
}

fn wait_or_kill(child: &mut Child, ctx: &JobCtx) -> Result<std::process::ExitStatus> {
    loop {
        if let Some(s) = child.try_wait()? {
            return Ok(s);
        }
        if ctx.is_cancelled() {
            kill(child);
            return Err(Cancelled.into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn kill(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn split_lines(mut r: impl Read, mut emit: impl FnMut(String)) {
    let mut buf = [0u8; 8192];
    let mut cur: Vec<u8> = Vec::new();
    loop {
        match r.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                for &b in &buf[..n] {
                    if b == b'\n' || b == b'\r' {
                        if !cur.is_empty() {
                            emit(String::from_utf8_lossy(&cur).into_owned());
                            cur.clear();
                        }
                    } else {
                        cur.push(b);
                    }
                }
            }
        }
    }
    if !cur.is_empty() {
        emit(String::from_utf8_lossy(&cur).into_owned());
    }
}
