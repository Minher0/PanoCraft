//! A newer PanoCraft, from the releases of the project on GitHub.
//!
//! Asking tells GitHub nothing but the address the question comes from. The
//! file is checked against the SHA-256 GitHub computed when it was published;
//! on a phone, Android also refuses an application signed with another key.

use crate::job::JobCtx;
use anyhow::{anyhow, bail, Context, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

const LATEST: &str = "https://api.github.com/repos/Minher0/PanoCraft/releases/latest";
const FILES: &str = "https://github.com/Minher0/PanoCraft/releases/download/";
/// Another address to ask, for the tests.
const TEST: &str = "PANOCRAFT_UPDATES";

/// How the file for this computer ends; none where PanoCraft is not published.
pub const SUFFIX: Option<&str> = if cfg!(target_os = "android") {
    Some("_android.apk")
} else if cfg!(windows) {
    Some("_x64-setup.exe")
} else {
    None
};

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    /// What changes, in Markdown.
    pub notes: String,
    pub name: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Deserialize)]
struct Published {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
    digest: Option<String>,
    browser_download_url: String,
}

/// The system's secure connections (SChannel on Windows) and the authorities it
/// trusts: those of an antivirus or of a company that looks into connections
/// are among them. On Android, native code cannot reach them: ours are used.
pub(crate) fn agent(whole: Option<Duration>) -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    let (provider, roots) = if cfg!(target_os = "android") { (TlsProvider::Rustls, RootCerts::WebPki) } else { (TlsProvider::NativeTls, RootCerts::PlatformVerifier) };
    let tls = TlsConfig::builder().provider(provider).root_certs(roots).build();
    ureq::Agent::config_builder().tls_config(tls).user_agent("PanoCraft").timeout_connect(Some(Duration::from_secs(20))).timeout_global(whole).build().into()
}

fn numbers(version: &str) -> Option<[u32; 3]> {
    let mut parts = version.trim_start_matches('v').split('.').map(|n| n.parse().ok());
    let v = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(v)
}

/// The release described by GitHub's answer, if it is newer than `current` and
/// has a file for this computer.
fn newer(answer: &str, current: &str, suffix: &str, files: &str) -> Result<Option<Release>> {
    let p: Published = serde_json::from_str(answer).context("réponse inattendue de GitHub")?;
    let (Some(theirs), Some(ours)) = (numbers(&p.tag_name), numbers(current)) else { return Ok(None) };
    if theirs <= ours {
        return Ok(None);
    }
    let Some(a) = p.assets.into_iter().find(|a| a.name.ends_with(suffix)) else { return Ok(None) };
    let sha256 = a.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")).filter(|d| d.len() == 64).map(str::to_lowercase);
    let sha256 = sha256.ok_or_else(|| anyhow!("la mise à jour n'a pas d'empreinte à vérifier"))?;
    if !a.browser_download_url.starts_with(files) || a.name.contains(['/', '\\']) {
        bail!("la mise à jour ne vient pas de PanoCraft");
    }
    // the notes of the version, without how to install it
    let notes = p.body.unwrap_or_default().replace("\r\n", "\n");
    let notes = notes.split("\n## Installation").next().unwrap_or_default().trim().to_string();
    Ok(Some(Release { version: p.tag_name.trim_start_matches('v').into(), notes, name: a.name, url: a.browser_download_url, size: a.size, sha256 }))
}

/// Asks GitHub for a version newer than `current`.
pub fn check(current: &str) -> Result<Option<Release>> {
    let Some(suffix) = SUFFIX else { return Ok(None) };
    let test = std::env::var(TEST).ok();
    let (from, files) = match &test {
        Some(t) => (t.as_str(), "http"),
        None => (LATEST, FILES),
    };
    let unreachable = |e: ureq::Error| anyhow!("impossible de joindre GitHub : {e}");
    let answer = agent(Some(Duration::from_secs(30))).get(from).header("Accept", "application/vnd.github+json").call().map_err(unreachable)?.into_body().read_to_string().map_err(unreachable)?;
    newer(&answer, current, suffix, files)
}

fn sum(path: &Path) -> Result<String> {
    let mut h = Sha256::new();
    std::io::copy(&mut std::fs::File::open(path)?, &mut h)?;
    Ok(format!("{:x}", h.finalize()))
}

/// Brings the file of `r` in `dir`, whole and checked.
pub fn download(r: &Release, dir: &Path, ctx: &JobCtx) -> Result<PathBuf> {
    const LABEL: &str = "Téléchargement de la mise à jour…";
    let dst = dir.join(&r.name);
    if dst.is_file() && sum(&dst)? == r.sha256 {
        return Ok(dst);
    }
    // what an earlier one left
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir)?;
    ctx.report("update", LABEL, 0.0);
    let part = dst.with_extension("part");
    let mut from = agent(None).get(&r.url).call().map_err(|e| anyhow!("téléchargement impossible : {e}"))?.into_body().into_reader();
    let mut to = std::io::BufWriter::new(std::fs::File::create(&part)?);
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    let mut total = 0u64;
    loop {
        ctx.check()?;
        let n = from.read(&mut buf).context("téléchargement interrompu")?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > r.size {
            break;
        }
        h.update(&buf[..n]);
        to.write_all(&buf[..n])?;
        ctx.report("update", LABEL, total as f32 / r.size.max(1) as f32);
    }
    to.flush()?;
    drop(to);
    if total != r.size || format!("{:x}", h.finalize()) != r.sha256 {
        let _ = std::fs::remove_file(&part);
        bail!("le fichier reçu est incomplet ou abîmé : réessayez");
    }
    std::fs::rename(&part, &dst)?;
    Ok(dst)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(tag: &str, digest: &str, url: &str) -> String {
        serde_json::json!({ "tag_name": tag, "body": "### Corrections\r\n\r\n- **Une** chose.\r\n\r\n## Installation\r\n\r\nWindows…", "assets": [
            { "name": "PanoCraft_0.5.0_x64-setup.exe", "size": 5, "digest": digest, "browser_download_url": url },
            { "name": "PanoCraft_0.5.0_android.apk", "size": 5, "digest": digest, "browser_download_url": url },
        ] })
        .to_string()
    }

    #[test]
    fn only_newer_releases_of_panocraft() {
        let sha = format!("sha256:{}", "ab".repeat(32));
        let url = format!("{FILES}v0.5.0/PanoCraft_0.5.0_android.apk");
        let ask = |tag: &str, current: &str| newer(&answer(tag, &sha, &url), current, "_android.apk", FILES).unwrap();
        let r = ask("v0.5.0", "0.4.1").unwrap();
        assert_eq!((r.version.as_str(), r.name.as_str(), r.notes.as_str()), ("0.5.0", "PanoCraft_0.5.0_android.apk", "### Corrections\n\n- **Une** chose."));
        assert!(ask("v0.10.0", "0.9.9").is_some());
        for (tag, current) in [("v0.5.0", "0.5.0"), ("v0.4.9", "0.5.0"), ("v0.9.0", "0.10.0"), ("bêta", "0.4.1")] {
            assert!(ask(tag, current).is_none(), "{tag} {current}");
        }
        // nothing for this computer yet, no sum, another address
        assert!(newer(&answer("v0.5.0", &sha, &url), "0.4.1", ".dmg", FILES).unwrap().is_none());
        assert!(newer(&answer("v0.5.0", "", &url), "0.4.1", "_android.apk", FILES).is_err());
        assert!(newer(&answer("v0.5.0", &sha, "https://exemple.fr/v.apk"), "0.4.1", "_android.apk", FILES).is_err());
    }

    /// Serves `body` once for each request.
    fn serve(body: &'static [u8], times: usize) -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("http://{}/f", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for s in l.incoming().take(times).flatten() {
                let (mut s, mut b) = (s, [0u8; 2048]);
                let _ = s.read(&mut b);
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = s.write_all(body);
            }
        });
        at
    }

    #[test]
    fn a_damaged_file_is_refused() {
        let dir = std::env::temp_dir().join(format!("panocraft-maj-{}", std::process::id()));
        let good = format!("{:x}", Sha256::digest(b"PanoCraft"));
        let r = |sha: &str, size| Release { version: "9.0.0".into(), notes: String::new(), name: "p.apk".into(), url: serve(b"PanoCraft", 1), size, sha256: sha.into() };
        let ctx = JobCtx::silent();
        assert!(download(&r(&"00".repeat(32), 9), &dir, &ctx).is_err());
        assert!(download(&r(&good, 8), &dir, &ctx).is_err());
        assert!(!dir.join("p.apk").exists());
        let file = download(&r(&good, 9), &dir, &ctx).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"PanoCraft");
        // already there: not fetched again
        let gone = Release { url: "http://127.0.0.1:1/".into(), ..r(&good, 9) };
        assert_eq!(download(&gone, &dir, &ctx).unwrap(), file);
        let _ = std::fs::remove_dir_all(dir);
    }
}
