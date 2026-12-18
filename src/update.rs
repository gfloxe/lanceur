//! Mise à jour automatique au démarrage, depuis la dernière version publiée sur GitHub.
//! Seul le launcher installé (par son installateur) se met à jour : jamais une version de développement.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::time::Duration;

const REPO: &str = "gfloxe/lanceur";

pub enum Msg {
    /// Avancement du téléchargement, en %.
    Downloading(u8),
    /// Installateur téléchargé : à lancer, puis fermer le launcher.
    Ready(PathBuf),
    /// Rien à faire (à jour, hors ligne, version de développement…).
    Done,
}

/// "v1.2.10" → [1, 2, 10], pour comparer les versions nombre par nombre.
fn version(s: &str) -> Vec<u32> {
    s.trim().trim_start_matches('v').split('.').map(|n| n.parse().unwrap_or(0)).collect()
}

/// Dans la réponse « dernière version » de GitHub : la version et l'adresse de l'installateur, si plus récente.
fn newer(release: &str, current: &str) -> Option<(String, String)> {
    let v: serde_json::Value = serde_json::from_str(release).ok()?;
    let tag = v["tag_name"].as_str()?;
    if version(tag) <= version(current) {
        return None;
    }
    let asset = v["assets"].as_array()?.iter().find(|a| {
        a["name"].as_str().is_some_and(|n| n.starts_with("LanceurSetup") && n.ends_with(".exe"))
    })?;
    let url = asset["browser_download_url"].as_str()?;
    // Seulement depuis GitHub lui-même.
    url.starts_with(&format!("https://github.com/{REPO}/releases/download/")).then(|| (tag.to_string(), url.to_string()))
}

/// Le launcher tourne-t-il depuis son dossier d'installation ? (l'installateur y met `unins000.exe`)
fn installed() -> bool {
    std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("unins000.exe").exists())).unwrap_or(false)
}

/// Cherche une mise à jour et la télécharge ; envoie l'avancement à `tx`.
pub fn run(tx: Sender<Msg>) {
    let found = installed().then(|| {
        let mut resp = crate::art::agent(Some(Duration::from_secs(4)))
            .get(&format!("https://api.github.com/repos/{REPO}/releases/latest"))
            .call()
            .ok()?;
        newer(&resp.body_mut().read_to_string().ok()?, env!("CARGO_PKG_VERSION"))
    });
    let Some(Some((tag, url))) = found else {
        let _ = tx.send(Msg::Done);
        return;
    };
    let _ = tx.send(match download(&url, &tag, &tx) {
        Ok(path) => Msg::Ready(path),
        Err(_) => Msg::Done, // échec : on démarre quand même, on réessaiera au prochain lancement
    });
}

fn download(url: &str, tag: &str, tx: &Sender<Msg>) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let mut resp = crate::art::agent(Some(Duration::from_secs(300))).get(url).call()?;
    let total = resp.headers().get("content-length").and_then(|v| v.to_str().ok()?.parse::<u64>().ok()).unwrap_or(0);
    let path = std::env::temp_dir().join(format!("LanceurSetup-{tag}.exe"));
    let part = path.with_extension("part");
    let (mut src, mut dst) = (resp.body_mut().with_config().limit(200 << 20).reader(), std::fs::File::create(&part)?);
    let (mut buf, mut done) = (vec![0u8; 1 << 16], 0u64);
    loop {
        let n = src.read(&mut buf)?;
        if n == 0 {
            break;
        }
        dst.write_all(&buf[..n])?;
        done += n as u64;
        if total > 0 {
            let _ = tx.send(Msg::Downloading((done * 100 / total) as u8));
        }
    }
    drop(dst);
    std::fs::rename(&part, &path)?;
    Ok(path)
}

/// Lance l'installateur sans fenêtre : il remplace le launcher puis le relance.
pub fn install(path: &std::path::Path) -> std::io::Result<()> {
    std::process::Command::new(path).args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"]).spawn().map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_newer_installer_only() {
        let rel = |tag: &str, url: &str| format!(r#"{{"tag_name":"{tag}","assets":[{{"name":"notes.txt","browser_download_url":"x"}},{{"name":"LanceurSetup-{tag}.exe","browser_download_url":"{url}"}}]}}"#);
        let gh = "https://github.com/gfloxe/lanceur/releases/download/v0.2.0/LanceurSetup-v0.2.0.exe";
        assert_eq!(newer(&rel("v0.2.0", gh), "0.1.0"), Some(("v0.2.0".into(), gh.into())));
        assert_eq!(newer(&rel("v0.1.0", gh), "0.1.0"), None);
        assert_eq!(newer(&rel("v0.1.10", gh), "0.1.9").map(|v| v.0), Some("v0.1.10".into()));
        assert_eq!(newer(&rel("v9.0.0", "https://exemple.com/LanceurSetup.exe"), "0.1.0"), None);
    }
}
