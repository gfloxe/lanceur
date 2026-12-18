//! Bannières des jeux que leur boutique ne fournit pas (Riot, War Thunder, jeux ajoutés…) :
//! cherchées sur le Steam Store d'après le nom du jeu, ou choisies à la main en glissant une image.
//! Gardées dans `images/` du dossier du launcher.

use std::fs;
use std::path::{Path, PathBuf};

const EXTS: [&str; 3] = ["jpg", "jpeg", "png"];

fn dir() -> Option<PathBuf> {
    eframe::storage_dir("Lanceur").map(|d| d.join("images"))
}

/// Nom de jeu → nom de fichier sûr : « War Thunder » → `war-thunder`.
pub fn key(name: &str) -> String {
    let mut k = String::new();
    for c in name.to_lowercase().chars() {
        if c.is_alphanumeric() {
            k.push(c);
        } else if !k.ends_with('-') && !k.is_empty() {
            k.push('-');
        }
    }
    k.trim_end_matches('-').to_string()
}

fn find(dir: &Path, stem: &str) -> Option<PathBuf> {
    EXTS.iter().map(|e| dir.join(format!("{stem}.{e}"))).find(|p| p.exists())
}

/// Bannière (jaquette) et grande image déjà connues pour ce jeu.
pub fn cached(name: &str) -> (Option<PathBuf>, Option<PathBuf>) {
    let (Some(dir), k) = (dir(), key(name)) else { return (None, None) };
    (find(&dir, &format!("{k}.cover")), find(&dir, &format!("{k}.hero")))
}

/// Déjà cherché sur Steam sans résultat : on ne redemande pas à chaque lancement.
pub fn known_missing(name: &str) -> bool {
    dir().is_some_and(|d| d.join(format!("{}.introuvable", key(name))).exists())
}

/// Image choisie à la main : devient la bannière et la grande image du jeu.
pub fn set_custom(name: &str, image: &Path) -> std::io::Result<()> {
    let dir = dir().ok_or_else(|| std::io::Error::other("dossier du launcher introuvable"))?;
    fs::create_dir_all(&dir)?;
    let k = key(name);
    let ext = image.extension().and_then(|e| e.to_str()).unwrap_or("jpg").to_lowercase();
    for part in ["cover", "hero"] {
        for e in EXTS {
            let _ = fs::remove_file(dir.join(format!("{k}.{part}.{e}")));
        }
        fs::copy(image, dir.join(format!("{k}.{part}.{ext}")))?;
    }
    Ok(())
}

/// Une image qu'on peut glisser sur le launcher pour en faire une bannière.
pub fn is_image(path: &Path) -> bool {
    path.extension().is_some_and(|e| EXTS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// Nom réduit à ses lettres et chiffres, pour comparer « War Thunder » et « WAR THUNDER™ ».
fn plain(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Dans une réponse de recherche du Steam Store, le jeu qui porte exactement ce nom.
fn steam_match(search: &str, name: &str) -> Option<u64> {
    let v: serde_json::Value = serde_json::from_str(search).ok()?;
    let want = plain(name);
    v["items"].as_array()?.iter().find(|i| i["name"].as_str().is_some_and(|n| plain(n) == want))?["id"].as_u64()
}

/// Client HTTPS (chiffrement de Windows, fonctionnalité « native-tls ») ; `timeout` borne toute la requête.
pub fn agent(timeout: Option<std::time::Duration>) -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder().provider(ureq::tls::TlsProvider::NativeTls).build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_connect(Some(std::time::Duration::from_secs(5)))
        .timeout_global(timeout)
        .user_agent("Lanceur")
        .build()
        .into()
}

fn get(url: &str) -> Result<Vec<u8>, String> {
    let mut resp = agent(Some(std::time::Duration::from_secs(30))).get(url).call().map_err(|e| e.to_string())?;
    resp.body_mut().with_config().limit(30 << 20).read_to_vec().map_err(|e| e.to_string())
}

/// Écrit à côté puis renomme : jamais d'image à moitié écrite.
fn save(dir: &Path, k: &str, part: &str, ext: &str, bytes: &[u8]) -> Result<(), String> {
    let tmp = dir.join(format!("{k}.{part}.part"));
    fs::write(&tmp, bytes).and_then(|_| fs::rename(&tmp, dir.join(format!("{k}.{part}.{ext}")))).map_err(|e| e.to_string())
}

/// Dans la fiche d'un jeu sur l'Epic Games Store, sa plus grande image en paysage (taille lue dans l'adresse,
/// comme `…-2560x1440-….jpg`).
fn epic_wide_image(product: &str) -> Option<String> {
    fn strings<'a>(v: &'a serde_json::Value, out: &mut Vec<&'a str>) {
        match v {
            serde_json::Value::String(s) => out.push(s),
            serde_json::Value::Array(a) => a.iter().for_each(|x| strings(x, out)),
            serde_json::Value::Object(o) => o.values().for_each(|x| strings(x, out)),
            _ => {}
        }
    }
    let v: serde_json::Value = serde_json::from_str(product).ok()?;
    let mut all = Vec::new();
    strings(&v, &mut all);
    let size = |url: &str| {
        url.split(['-', '_', '/']).find_map(|part| {
            let (w, h) = part.split_once('x')?;
            Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?))
        })
    };
    all.into_iter()
        .filter(|u| u.starts_with("https://") && [".jpg", ".jpeg", ".png"].iter().any(|e| u.to_lowercase().ends_with(e)))
        .filter_map(|u| size(u).filter(|&(w, h)| w * 10 >= h * 14).map(|(w, _)| (w, u)))
        .max_by_key(|&(w, _)| w)
        .map(|(_, u)| u.to_string())
}

/// Cherche le jeu sur le Steam Store, puis sur l'Epic Games Store, et télécharge ses images.
/// Seul le nom du jeu est envoyé. Renvoie `true` si des images ont été trouvées.
pub fn fetch(name: &str) -> Result<bool, String> {
    let dir = dir().ok_or("dossier du launcher introuvable")?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let k = key(name);
    let term: String = name.chars().map(|c| if c.is_alphanumeric() { c.to_string() } else { "+".into() }).collect();
    let search = get(&format!("https://store.steampowered.com/api/storesearch/?term={term}&l=french&cc=FR"))?;
    if let Some(id) = steam_match(&String::from_utf8_lossy(&search), name) {
        let cdn = format!("https://cdn.cloudflare.steamstatic.com/steam/apps/{id}");
        for (file, part) in [("header.jpg", "cover"), ("library_hero.jpg", "hero")] {
            if let Ok(bytes) = get(&format!("{cdn}/{file}")) {
                save(&dir, &k, part, "jpg", &bytes)?;
            }
        }
        return Ok(true);
    }
    // Pas sur Steam (VALORANT…) : la fiche Epic porte le nom du jeu en minuscules, mots séparés par des tirets.
    let epic = get(&format!("https://store-content-ipv4.ak.epicgames.com/api/en-US/content/products/{k}")).ok();
    if let Some(url) = epic.and_then(|p| epic_wide_image(&String::from_utf8_lossy(&p))) {
        let bytes = get(&url)?;
        let ext = if url.to_lowercase().ends_with(".png") { "png" } else { "jpg" };
        save(&dir, &k, "cover", ext, &bytes)?;
        save(&dir, &k, "hero", ext, &bytes)?;
        return Ok(true);
    }
    let _ = fs::write(dir.join(format!("{k}.introuvable")), "");
    Ok(false)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_matching() {
        assert_eq!(key("War Thunder"), "war-thunder");
        assert_eq!(key("  VALORANT™ "), "valorant");
        let search = r#"{"total":2,"items":[{"id":1,"name":"War Thunder: Pack"},{"id":236390,"name":"War Thunder"}]}"#;
        assert_eq!(steam_match(search, "WAR THUNDER"), Some(236390));
        assert_eq!(steam_match(search, "Valorant"), None);
        assert!(is_image(Path::new("fond.PNG")) && !is_image(Path::new("jeu.exe")));
        let epic = r#"{"pages":[{"data":{"about":{"image":{"src":"https://cdn2.unrealengine.com/egs-valorant-s2-1200x1600-a.jpg"}},"hero":{"backgroundImageUrl":"https://cdn2.unrealengine.com/egs-valorant-s1-2560x1440-b.jpg"},"gallery":["https://cdn2.unrealengine.com/egs-valorant-g1c-00-1920x1080-c.jpg","https://cdn2.unrealengine.com/egs-valorant-ic1-400x400-d.png"]}}]}"#;
        assert_eq!(epic_wide_image(epic).as_deref(), Some("https://cdn2.unrealengine.com/egs-valorant-s1-2560x1440-b.jpg"));
    }
}
