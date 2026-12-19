//! Détection automatique des jeux installés (Steam, Epic, GOG, Battle.net) et lancement.

use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;

// shortcut: chemins par défaut uniquement ; lire HKCU\Software\Valve\Steam\SteamPath pour un Steam installé ailleurs.
const STEAM_ROOT: &str = r"C:\Program Files (x86)\Steam";
const EPIC_MANIFESTS: &str = r"C:\ProgramData\Epic\EpicGamesLauncher\Data\Manifests";
const STEAM_REDIST_APPID: &str = "228980"; // « Steamworks Common Redistributables », pas un jeu
const GOG_KEY: &str = r"SOFTWARE\WOW6432Node\GOG.com\Games";
const UNINSTALL_KEYS: [&str; 2] = [
    r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
];
// shortcut: emplacement par défaut du client Battle.net ; le lire dans sa clé Uninstall s'il est installé ailleurs.
const BNET_EXE: &str = r"C:\Program Files (x86)\Battle.net\Battle.net.exe";

/// Identifiant d'installation Battle.net (`--uid=`) → code produit accepté par `--exec="launch …"`.
const BNET_CODES: [(&str, &str); 10] = [
    ("prometheus", "Pro"),
    ("wow", "WoW"),
    ("diablo3", "D3"),
    ("fenris", "Fen"),
    ("osi", "OSI"),
    ("s2", "S2"),
    ("s1", "S1"),
    ("heroes", "Hero"),
    ("hs_beta", "WTCG"),
    ("w3", "W3"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Store {
    Steam,
    Epic,
    Gog,
    BattleNet,
    Riot,
    /// Autres launchers (War Thunder…) et jeux ajoutés à la main.
    Other,
}

impl Store {
    pub const ALL: [Store; 6] = [Store::Steam, Store::Epic, Store::Gog, Store::BattleNet, Store::Riot, Store::Other];
    pub fn name(self) -> &'static str {
        match self {
            Store::Steam => "Steam",
            Store::Epic => "Epic",
            Store::Gog => "GOG",
            Store::BattleNet => "Battle.net",
            Store::Riot => "Riot",
            Store::Other => "Autres",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Launch {
    /// Lien ouvert par le launcher de la boutique (steam://, com.epicgames.launcher://, battlenet://).
    Url(String),
    /// Programme lancé directement.
    Program { exe: PathBuf, args: Vec<String>, dir: Option<PathBuf> },
    /// Fichier ouvert comme d'un double-clic (raccourci .lnk/.url ou .exe ajouté à la main).
    Open(PathBuf),
}

/// État d'un jeu tel que sa boutique le décrit (seul Steam le dit, dans ses manifestes).
#[derive(Clone, Debug, PartialEq, Default)]
pub enum Status {
    #[default]
    Ready,
    /// Mise à jour à télécharger (octets restants).
    UpdateNeeded(u64),
    /// Téléchargement en cours (en %).
    Updating(u8),
    UpdatePaused,
    Problem(String),
}

impl Status {
    pub fn label(&self) -> Option<String> {
        match self {
            Status::Ready => None,
            Status::UpdateNeeded(0) => Some("Mise à jour requise".into()),
            Status::UpdateNeeded(b) if *b < 1_000_000_000 => Some(format!("Mise à jour requise · {} Mo", (b / 1_000_000).max(1))),
            Status::UpdateNeeded(b) => Some(format!("Mise à jour requise · {:.1} Go", *b as f64 / 1e9)),
            Status::Updating(pct) => Some(format!("Mise à jour… {pct} %")),
            Status::UpdatePaused => Some("Mise à jour en pause".into()),
            Status::Problem(p) => Some(p.clone()),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Game {
    pub name: String,
    pub store: Store,
    pub launch: Launch,
    pub size: u64,
    /// Bannière horizontale (jaquette de la grille).
    pub cover: Option<PathBuf>,
    /// Grande image large (vignette du haut).
    pub hero: Option<PathBuf>,
    pub status: Status,
    /// Dossier d'installation : un programme lancé depuis ce dossier veut dire que le jeu tourne.
    pub dir: Option<PathBuf>,
}

impl Game {
    /// Valeur stable dérivée du nom : sert à donner à chaque jeu sa couleur.
    pub fn seed(&self) -> u64 {
        let mut h = DefaultHasher::new();
        self.name.hash(&mut h);
        h.finish()
    }
}

/// `manual` : raccourcis et programmes ajoutés à la main (glissés sur le launcher).
pub fn scan_all(manual: &[PathBuf]) -> Vec<Game> {
    let mut games = steam_games(Path::new(STEAM_ROOT));
    games.extend(epic_games(Path::new(EPIC_MANIFESTS)));
    games.extend(registry_games(&[GOG_KEY], gog_game));
    let bnet = Path::new(BNET_EXE);
    let mut blizzard = registry_games(&UNINSTALL_KEYS, |v| bnet_game(v, bnet));
    // Un même jeu peut figurer dans les deux vues du registre.
    blizzard.sort_by(|a, b| a.name.cmp(&b.name));
    blizzard.dedup_by(|a, b| a.name == b.name);
    games.extend(blizzard);
    games.extend(registry_games(&UNINSTALL_KEYS, launcher_game));
    games.extend(manual.iter().filter_map(|p| manual_game(p)));
    games.sort_by_key(|g| g.name.to_lowercase());
    games
}

pub fn launch(how: &Launch) -> std::io::Result<()> {
    let mut cmd = match how {
        // rundll32 plutôt que `cmd /C start` : cmd interprète les `&` de l'URL Epic.
        #[cfg(windows)]
        Launch::Url(url) => {
            let mut c = Command::new("rundll32");
            c.args(["url.dll,FileProtocolHandler", url]);
            c
        }
        #[cfg(not(windows))]
        Launch::Url(url) => {
            let mut c = Command::new("xdg-open");
            c.arg(url);
            c
        }
        #[cfg(windows)]
        Launch::Open(path) => return shell_open(path),
        #[cfg(not(windows))]
        Launch::Open(path) => {
            let mut c = Command::new("xdg-open");
            c.arg(path);
            c
        }
        Launch::Program { exe, args, dir } => {
            let mut c = Command::new(exe);
            c.args(args);
            if let Some(dir) = dir {
                c.current_dir(dir);
            }
            c
        }
    };
    cmd.spawn().map(|_| ())
}

/// Ouvre un fichier comme Windows le ferait d'un double-clic, depuis son dossier.
#[cfg(windows)]
fn shell_open(path: &Path) -> std::io::Result<()> {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{HSTRING, PCWSTR};
    let dir = path.parent().map(|d| HSTRING::from(d.as_os_str()));
    // SAFETY : chaînes valides pendant l'appel.
    let r = unsafe {
        ShellExecuteW(
            None,
            &HSTRING::from("open"),
            &HSTRING::from(path.as_os_str()),
            PCWSTR::null(),
            dir.as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
            SW_SHOWNORMAL,
        )
    };
    // ShellExecute renvoie une valeur > 32 en cas de succès.
    if r.0 as isize > 32 { Ok(()) } else { Err(std::io::Error::other(format!("Windows refuse d'ouvrir le fichier (code {})", r.0 as isize))) }
}

/// Lit chaque sous-clé de `<path>`, dans HKLM puis HKCU (installations « pour moi seul »),
/// et la passe à `parse`, qui reçoit un lecteur de valeurs texte.
#[cfg(windows)]
fn registry_games(paths: &[&str], parse: impl Fn(&dyn Fn(&str) -> Option<String>) -> Option<Game>) -> Vec<Game> {
    use winreg::{RegKey, enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE}};
    let hives = [RegKey::predef(HKEY_LOCAL_MACHINE), RegKey::predef(HKEY_CURRENT_USER)];
    let parse = &parse;
    hives
        .iter()
        .flat_map(|hive| paths.iter().filter_map(move |p| hive.open_subkey(p).ok()))
        .flat_map(|root| {
            let subkeys: Vec<String> = root.enum_keys().flatten().collect();
            subkeys.into_iter().filter_map(move |name| {
                let key = root.open_subkey(&name).ok()?;
                parse(&|v| key.get_value::<String, _>(v).ok().filter(|s| !s.trim().is_empty()))
            })
        })
        .collect()
}

#[cfg(not(windows))]
fn registry_games(_: &[&str], _: impl Fn(&dyn Fn(&str) -> Option<String>) -> Option<Game>) -> Vec<Game> {
    Vec::new()
}

/// Une clé `GOG.com\Games\<id>` : on lance l'exécutable du jeu directement (pas besoin de GOG Galaxy).
fn gog_game(val: &dyn Fn(&str) -> Option<String>) -> Option<Game> {
    let exe = PathBuf::from(val("exe")?);
    let work = val("workingDir").or_else(|| val("path")).map(PathBuf::from);
    Some(Game {
        name: val("gameName")?,
        store: Store::Gog,
        dir: val("path").map(PathBuf::from).or_else(|| work.clone()),
        launch: Launch::Program { exe, args: Vec::new(), dir: work },
        size: 0,
        cover: None,
        hero: None,
        status: Status::Ready,
    })
}

/// Une clé Uninstall dont le désinstalleur est celui de Battle.net (`--uid=<produit>`).
fn bnet_game(val: &dyn Fn(&str) -> Option<String>, bnet_exe: &Path) -> Option<Game> {
    let uninstall = val("UninstallString")?;
    if !uninstall.contains("Battle.net") {
        return None;
    }
    let uid = uninstall.split("--uid=").nth(1)?.split(|c: char| c.is_whitespace() || c == '"').next()?;
    let launch = match BNET_CODES.iter().find(|(u, _)| *u == uid) {
        Some((_, code)) => Launch::Program { exe: bnet_exe.to_path_buf(), args: vec![format!("--exec=launch {code}")], dir: None },
        // Jeu inconnu de la table : on ouvre au moins Battle.net, le joueur clique sur Jouer.
        None => Launch::Url("battlenet://".into()),
    };
    let dir = val("InstallLocation").map(PathBuf::from);
    Some(Game { name: val("DisplayName")?, store: Store::BattleNet, launch, size: 0, cover: None, hero: None, status: Status::Ready, dir })
}

/// Une clé Uninstall d'un autre launcher reconnu : jeux Riot (via le Riot Client) et Gaijin (War Thunder…).
fn launcher_game(val: &dyn Fn(&str) -> Option<String>) -> Option<Game> {
    let uninstall = val("UninstallString").unwrap_or_default();
    let arg = |name: &str| {
        let v = uninstall.split(&format!("--{name}=")).nth(1)?.split(|c: char| c.is_whitespace() || c == '"').next()?;
        safe_id(v).then(|| v.to_string())
    };
    let (store, launch) = if uninstall.contains("RiotClientServices.exe") {
        // Le Riot Client lui-même a aussi une entrée (produit Riot_Client) : ce n'est pas un jeu.
        let product = arg("uninstall-product").filter(|p| !p.eq_ignore_ascii_case("Riot_Client"))?;
        let exe = PathBuf::from(uninstall.split('"').nth(1)?);
        let args = vec![format!("--launch-product={product}"), format!("--launch-patchline={}", arg("uninstall-patchline")?)];
        (Store::Riot, Launch::Program { exe, args, dir: None })
    } else if val("Publisher").is_some_and(|p| p.starts_with("Gaijin")) {
        // Le jeu se lance par son anti-triche BattlEye (`beac_<jeu>_mlauncher.exe`), exactement comme le fait
        // le bouton PLAY du launcher Gaijin. À défaut, on ouvre ce launcher.
        let dir = PathBuf::from(val("InstallLocation")?);
        let beac = fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.path()).find(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("beac_") && n.ends_with("_mlauncher.exe"))
        });
        let launch = match beac {
            Some(exe) => Launch::Program { exe, args: vec!["-forcestart".into(), "-nosteam".into()], dir: Some(dir) },
            None => Launch::Program { exe: dir.join("launcher.exe"), args: Vec::new(), dir: Some(dir) },
        };
        (Store::Other, launch)
    } else {
        return None;
    };
    let name = val("DisplayName")?;
    let name = name.trim().trim_end_matches(" Launcher").to_string();
    let dir = val("InstallLocation").map(PathBuf::from);
    Some(Game { name, store, launch, size: 0, cover: None, hero: None, status: Status::Ready, dir })
}

/// Un jeu ajouté à la main : son nom est celui du fichier (raccourci ou programme).
pub fn manual_game(path: &Path) -> Option<Game> {
    let name = path.file_stem()?.to_string_lossy().trim().to_string();
    // shortcut: un raccourci .lnk/.url n'est pas suivi jusqu'au jeu, donc « en jeu » n'est vu que pour un .exe ajouté.
    let dir = path.extension().filter(|e| e.eq_ignore_ascii_case("exe")).and(path.parent()).map(Path::to_path_buf);
    Some(Game { name, store: Store::Other, launch: Launch::Open(path.to_path_buf()), size: 0, cover: None, hero: None, status: Status::Ready, dir })
}

/// Programmes du jeu parmi ceux qui tournent : lancés depuis son dossier, sauf ses launchers,
/// téléchargeurs, désinstalleurs et rapports de plantage (le jeu n'est pas lancé pour autant).
pub fn game_pids(dir: &Path, procs: &[(u32, PathBuf)]) -> Vec<u32> {
    let norm = |p: &Path| p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase();
    let dir = format!("{}\\", norm(dir));
    // Un dossier trop court (C:\) engloberait tout.
    if dir.matches('\\').count() < 2 {
        return Vec::new();
    }
    const NOT_GAME: [&str; 4] = ["launcher", "downloader", "unins", "crashpad"];
    procs
        .iter()
        .filter(|(_, exe)| {
            let name = exe.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
            norm(exe).starts_with(&dir) && !NOT_GAME.iter().any(|w| name.contains(w))
        })
        .map(|(pid, _)| *pid)
        .collect()
}

/// Programmes qui tournent : (numéro, chemin de l'exécutable). Ceux qu'on ne peut pas lire sont ignorés.
#[cfg(windows)]
pub fn processes() -> Vec<(u32, PathBuf)> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
    let mut out = Vec::new();
    // SAFETY : chaque handle est fermé ; les tampons vivent pendant les appels.
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snap, &mut e).is_ok();
        while more {
            if let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, e.th32ProcessID) {
                let mut buf = [0u16; 1024];
                let mut len = buf.len() as u32;
                if QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut len).is_ok() {
                    out.push((e.th32ProcessID, PathBuf::from(String::from_utf16_lossy(&buf[..len as usize]))));
                }
                let _ = CloseHandle(h);
            }
            more = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    out
}

#[cfg(not(windows))]
pub fn processes() -> Vec<(u32, PathBuf)> {
    Vec::new()
}

/// Ferme de force un programme.
#[cfg(windows)]
pub fn kill(pid: u32) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};
    // SAFETY : handle fermé après usage.
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, pid) {
            let _ = TerminateProcess(h, 1);
            let _ = CloseHandle(h);
        }
    }
}

#[cfg(not(windows))]
pub fn kill(_: u32) {}

/// Fichiers qu'on peut ajouter comme jeu en les glissant sur le launcher.
pub fn can_add(path: &Path) -> bool {
    path.extension().is_some_and(|e| ["exe", "lnk", "url"].iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// `"clé"   "valeur"` → (clé, valeur) : le format texte de Valve (VDF/ACF).
fn kv(line: &str) -> Option<(&str, &str)> {
    let mut parts = line.split('"');
    parts.next()?;
    let key = parts.next()?;
    parts.next()?;
    Some((key, parts.next()?))
}

/// Les identifiants vont dans une URL de lancement : on refuse tout caractère inattendu.
fn safe_id(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

fn steam_libraries(root: &Path) -> Vec<PathBuf> {
    let vdf = fs::read_to_string(root.join("steamapps").join("libraryfolders.vdf")).unwrap_or_default();
    let mut libs: Vec<PathBuf> = vdf
        .lines()
        .filter_map(kv)
        .filter(|(k, _)| *k == "path")
        .map(|(_, v)| PathBuf::from(v.replace(r"\\", r"\")))
        .collect();
    if libs.is_empty() {
        libs.push(root.to_path_buf());
    }
    libs
}

/// Un fond téléchargé dans Wallpaper Engine (Steam Workshop de l'appli 431960).
pub struct Wallpaper {
    pub title: String,
    /// Le `project.json`, que Wallpaper Engine prend pour afficher ce fond.
    pub project: PathBuf,
    pub preview: Option<PathBuf>,
    /// Classé autre que « Everyone » (Questionable, Mature).
    pub adult: bool,
    /// Fond vidéo : son fichier, lisible tel quel. Les autres (scènes, pages web) ne se lisent qu'avec Wallpaper Engine.
    pub video: Option<PathBuf>,
}

pub struct WallpaperEngine {
    pub exe: PathBuf,
    pub wallpapers: Vec<Wallpaper>,
}

/// Wallpaper Engine et ses fonds téléchargés, s'il est installé dans une bibliothèque Steam.
pub fn wallpaper_engine() -> Option<WallpaperEngine> {
    let libs = steam_libraries(Path::new(STEAM_ROOT));
    let exe = libs
        .iter()
        .flat_map(|l| ["wallpaper64.exe", "wallpaper32.exe"].map(|e| l.join(r"steamapps\common\wallpaper_engine").join(e)))
        .find(|p| p.exists())?;
    let mut wallpapers: Vec<Wallpaper> = libs
        .iter()
        .flat_map(|l| fs::read_dir(l.join(r"steamapps\workshop\content\431960")).into_iter().flatten().flatten())
        .filter_map(|e| parse_wallpaper(&e.path(), &fs::read_to_string(e.path().join("project.json")).ok()?))
        .collect();
    wallpapers.sort_by_key(|w| w.title.to_lowercase());
    Some(WallpaperEngine { exe, wallpapers })
}

fn parse_wallpaper(dir: &Path, project_json: &str) -> Option<Wallpaper> {
    let j: serde_json::Value = serde_json::from_str(project_json).ok()?;
    let title = j["title"].as_str()?.trim().to_string();
    let rating = j["contentrating"].as_str().unwrap_or("Everyone");
    Some(Wallpaper {
        title,
        project: dir.join("project.json"),
        preview: j["preview"].as_str().map(|p| dir.join(p)),
        adult: !rating.eq_ignore_ascii_case("Everyone"),
        video: (j["type"].as_str() == Some("video")).then(|| j["file"].as_str().map(|f| dir.join(f))).flatten(),
    })
}

/// Nom (et titre) de la fenêtre où Wallpaper Engine joue le fond du launcher, à part du bureau.
pub const WE_WINDOW: &str = "Lanceur fond";

/// Demande à Wallpaper Engine de jouer ce fond dans sa fenêtre à part, sans toucher au fond du bureau.
pub fn show_wallpaper(we: &WallpaperEngine, project: &Path) -> std::io::Result<()> {
    let args = ["-control", "openWallpaper", "-file", &project.to_string_lossy(), "-playInWindow", WE_WINDOW, "-borderless"];
    launch(&Launch::Program { exe: we.exe.clone(), args: args.map(String::from).to_vec(), dir: None })
}

/// Ferme la fenêtre de fond du launcher (le fond du bureau n'est pas touché).
pub fn close_wallpaper(we: &WallpaperEngine) -> std::io::Result<()> {
    we_control(we, &["closeWallpaper", "-location", WE_WINDOW])
}

fn we_control(we: &WallpaperEngine, args: &[&str]) -> std::io::Result<()> {
    let args = ["-control"].iter().chain(args).map(|s| s.to_string()).collect();
    launch(&Launch::Program { exe: we.exe.clone(), args, dir: None })
}

fn steam_games(root: &Path) -> Vec<Game> {
    let libs = steam_libraries(root);
    let cache = root.join("appcache").join("librarycache");
    libs.iter()
        .flat_map(|lib| fs::read_dir(lib.join("steamapps")).into_iter().flatten().flatten().map(move |e| (lib, e)))
        .filter(|(_, e)| e.file_name().to_string_lossy().starts_with("appmanifest_"))
        .filter_map(|(lib, e)| {
            let mut g = parse_acf(&fs::read_to_string(e.path()).ok()?, &cache)?;
            g.dir = g.dir.map(|d| lib.join("steamapps").join("common").join(d));
            Some(g)
        })
        .collect()
}

/// Steam range ses images soit à plat (`<appid>/header.jpg`), soit dans un sous-dossier haché
/// (`<appid>/<hash>/library_header.jpg`). Renvoie le premier nom trouvé, dans l'ordre donné.
fn find_art(dir: &Path, names: &[&str]) -> Option<PathBuf> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let p = entry.path();
        if p.is_dir() {
            files.extend(fs::read_dir(&p).into_iter().flatten().flatten().map(|e| e.path()));
        } else {
            files.push(p);
        }
    }
    names.iter().find_map(|n| files.iter().find(|p| p.file_name().is_some_and(|f| f == *n)).cloned())
}

fn parse_acf(text: &str, cache: &Path) -> Option<Game> {
    let (mut id, mut name, mut size, mut dir) = (None, None, 0, None);
    for (k, v) in text.lines().filter_map(kv) {
        match k {
            "appid" if id.is_none() => id = Some(v),
            "name" if name.is_none() => name = Some(v),
            // Relatif à `steamapps/common` de sa bibliothèque.
            "installdir" if dir.is_none() && !v.is_empty() => dir = Some(PathBuf::from(v)),
            "SizeOnDisk" => size = v.parse().unwrap_or(0),
            _ => {}
        }
    }
    let id = id?;
    if id == STEAM_REDIST_APPID || !id.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let art = cache.join(id);
    Some(Game {
        name: name?.to_string(),
        store: Store::Steam,
        // -silent : si Steam n'est pas ouvert, il démarre dans la zone de notification, sans fenêtre.
        launch: Launch::Program {
            exe: cache.parent().and_then(Path::parent).unwrap_or(Path::new(STEAM_ROOT)).join("steam.exe"),
            args: vec!["-silent".into(), "-applaunch".into(), id.to_string()],
            dir: None,
        },
        size,
        cover: find_art(&art, &["header.jpg", "library_header.jpg"]),
        hero: find_art(&art, &["library_hero.jpg"]),
        status: steam_status(text),
        dir,
    })
}

/// État d'un jeu Steam d'après les drapeaux `StateFlags` de son manifeste.
fn steam_status(text: &str) -> Status {
    let num = |key: &str| text.lines().filter_map(kv).find(|(k, _)| *k == key).and_then(|(_, v)| v.parse::<u64>().ok()).unwrap_or(0);
    let flags = num("StateFlags");
    let (done, total) = (num("BytesDownloaded"), num("BytesToDownload"));
    const UPDATE_REQUIRED: u64 = 2;
    const FILES_MISSING: u64 = 32;
    const FILES_CORRUPT: u64 = 128;
    const UPDATE_RUNNING: u64 = 256;
    const UPDATE_PAUSED: u64 = 512;
    const UPDATE_STARTED: u64 = 1024;
    const DOWNLOADING: u64 = 1 << 20;
    if flags & FILES_MISSING != 0 {
        Status::Problem("Fichiers manquants".into())
    } else if flags & FILES_CORRUPT != 0 {
        Status::Problem("Fichiers corrompus".into())
    } else if num("UpdateResult") != 0 {
        Status::Problem(format!("Échec de la mise à jour (erreur {})", num("UpdateResult")))
    } else if flags & UPDATE_PAUSED != 0 {
        Status::UpdatePaused
    } else if flags & (UPDATE_RUNNING | UPDATE_STARTED | DOWNLOADING) != 0 {
        Status::Updating((done * 100 / total.max(1)).min(100) as u8)
    } else if flags & UPDATE_REQUIRED != 0 {
        Status::UpdateNeeded(total.saturating_sub(done))
    } else {
        Status::Ready
    }
}

/// Nom → état de chaque jeu Steam, relu sans tout réanalyser (images comprises).
pub fn steam_statuses() -> Vec<(String, Status)> {
    steam_libraries(Path::new(STEAM_ROOT))
        .iter()
        .flat_map(|lib| fs::read_dir(lib.join("steamapps")).into_iter().flatten().flatten())
        .filter(|e| e.file_name().to_string_lossy().starts_with("appmanifest_"))
        .filter_map(|e| {
            let text = fs::read_to_string(e.path()).ok()?;
            let name = text.lines().filter_map(kv).find(|(k, _)| *k == "name")?.1.to_string();
            Some((name, steam_status(&text)))
        })
        .collect()
}

/// Manifeste avec le réglage Steam « Télécharger les mises à jour immédiatement » (valeur 2 de
/// `AutoUpdateBehavior`, comme dans les propriétés du jeu), ou None s'il y est déjà ou n'a pas ce réglage.
fn update_immediately(text: &str) -> Option<String> {
    let mut changed = false;
    let lines: Vec<String> = text
        .lines()
        .map(|l| match kv(l) {
            Some(("AutoUpdateBehavior", v)) if v != "2" => {
                changed = true;
                let indent = &l[..l.len() - l.trim_start().len()];
                format!("{indent}\"AutoUpdateBehavior\"\t\t\"2\"")
            }
            _ => l.to_string(),
        })
        .collect();
    changed.then(|| lines.join("\n") + if text.ends_with('\n') { "\n" } else { "" })
}

/// Lance tout de suite les mises à jour Steam en attente, sans fenêtre : Steam n'a pas de commande pour ça,
/// mais télécharge aussitôt, dès son démarrage, les jeux réglés sur « immédiatement ». On ferme donc Steam,
/// on règle ces jeux, puis on le relance en arrière-plan. Renvoie le nombre de jeux à mettre à jour.
pub fn steam_update_all() -> Result<usize, String> {
    let root = Path::new(STEAM_ROOT);
    let pending: Vec<(PathBuf, String)> = steam_libraries(root)
        .iter()
        .flat_map(|lib| fs::read_dir(lib.join("steamapps")).into_iter().flatten().flatten())
        .filter(|e| e.file_name().to_string_lossy().starts_with("appmanifest_"))
        .filter_map(|e| Some((e.path(), fs::read_to_string(e.path()).ok()?)))
        .filter(|(_, text)| matches!(steam_status(text), Status::UpdateNeeded(_) | Status::UpdatePaused))
        .collect();
    if pending.is_empty() {
        return Ok(0);
    }
    let steam = root.join("steam.exe");
    let steam_running = || processes().iter().any(|(_, exe)| exe.file_name().is_some_and(|n| n.eq_ignore_ascii_case("steam.exe")));
    if steam_running() {
        // Steam réécrit ses manifestes en se fermant : on ne les touche qu'une fois qu'il est fermé.
        Command::new(&steam).arg("-shutdown").spawn().map_err(|e| format!("Steam ne répond pas : {e}"))?;
        let t = std::time::Instant::now();
        while steam_running() {
            if t.elapsed().as_secs() > 60 {
                return Err("Steam ne s'est pas fermé, réessaie dans un instant".into());
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    }
    for (path, text) in &pending {
        if let Some(new) = update_immediately(text) {
            let tmp = path.with_extension("acf.part");
            fs::write(&tmp, new).and_then(|_| fs::rename(&tmp, path)).map_err(|e| format!("Manifeste Steam illisible : {e}"))?;
        }
    }
    launch(&Launch::Program { exe: steam, args: vec!["-silent".into()], dir: None }).map_err(|e| format!("Steam ne redémarre pas : {e}"))?;
    Ok(pending.len())
}

fn epic_games(dir: &Path) -> Vec<Game> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "item"))
        .filter_map(|e| parse_epic(&fs::read_to_string(e.path()).ok()?))
        .collect()
}

fn parse_epic(text: &str) -> Option<Game> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    if v["bIsIncompleteInstall"].as_bool() == Some(true) {
        return None;
    }
    if let Some(cats) = v["AppCategories"].as_array() {
        if !cats.iter().any(|c| c == "games") {
            return None; // plugins, DLC, moteurs…
        }
    }
    let name = v["DisplayName"].as_str()?;
    let app = v["AppName"].as_str().filter(|s| safe_id(s))?;
    let ns = v["CatalogNamespace"].as_str().filter(|s| safe_id(s));
    let item = v["CatalogItemId"].as_str().filter(|s| safe_id(s));
    let target = match (ns, item) {
        (Some(ns), Some(item)) => format!("{ns}%3A{item}%3A{app}"),
        _ => app.to_string(),
    };
    Some(Game {
        name: name.to_string(),
        store: Store::Epic,
        launch: Launch::Url(format!("com.epicgames.launcher://apps/{target}?action=launch&silent=true")),
        size: v["InstallSize"].as_u64().unwrap_or(0),
        // shortcut: pas d'images pour Epic (elles ne sont que dans le cache web du launcher) ; tuile colorée à la place.
        cover: None,
        hero: None,
        status: Status::Ready,
        dir: v["InstallLocation"].as_str().map(PathBuf::from),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steam_manifest() {
        let acf = "\"AppState\"\n{\n\t\"appid\"\t\t\"620\"\n\t\"name\"\t\t\"Portal 2\"\n\t\"SizeOnDisk\"\t\t\"12000000000\"\n\t\"UserConfig\"\n\t{\n\t\t\"name\"\t\t\"autre\"\n\t}\n}";
        let g = parse_acf(acf, Path::new("inexistant")).unwrap();
        assert_eq!((g.name.as_str(), g.size), ("Portal 2", 12_000_000_000));
        let silent = Launch::Program {
            exe: Path::new(STEAM_ROOT).join("steam.exe"),
            args: vec!["-silent".into(), "-applaunch".into(), "620".into()],
            dir: None,
        };
        assert_eq!(g.launch, silent);
        assert!(g.cover.is_none() && g.hero.is_none());
        assert_eq!(g.status, Status::Ready);
    }

    #[test]
    fn riot_and_gaijin_entries() {
        let entry = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| pairs.iter().find(|(key, _)| *key == k).map(|(_, v)| v.to_string())
        };
        let valorant = entry(&[
            ("DisplayName", "VALORANT"),
            ("UninstallString", r#""C:\Riot Games\Riot Client\RiotClientServices.exe" --uninstall-product=valorant --uninstall-patchline=live"#),
        ]);
        let g = launcher_game(&valorant).unwrap();
        assert_eq!((g.name.as_str(), g.store), ("VALORANT", Store::Riot));
        let args = vec!["--launch-product=valorant".to_string(), "--launch-patchline=live".to_string()];
        assert_eq!(g.launch, Launch::Program { exe: r"C:\Riot Games\Riot Client\RiotClientServices.exe".into(), args, dir: None });

        let client = entry(&[("DisplayName", "Riot Client"), ("UninstallString", r#""C:\Riot Games\Riot Client\RiotClientServices.exe" --uninstall-product=Riot_Client --uninstall-patchline="#)]);
        assert!(launcher_game(&client).is_none());

        let wt = entry(&[("DisplayName", "War Thunder Launcher"), ("Publisher", "Gaijin Entertainment"), ("InstallLocation", r"C:\Jeux\WarThunder\"), ("UninstallString", r#""C:\Jeux\WarThunder\unins000.exe""#)]);
        let g = launcher_game(&wt).unwrap();
        assert_eq!((g.name.as_str(), g.store), ("War Thunder", Store::Other));
        assert!(matches!(g.launch, Launch::Program { exe, .. } if exe == Path::new(r"C:\Jeux\WarThunder\launcher.exe")));
        assert_eq!(g.dir.as_deref(), Some(Path::new(r"C:\Jeux\WarThunder\")));

        assert!(launcher_game(&entry(&[("DisplayName", "Discord"), ("Publisher", "Discord Inc.")])).is_none());
    }

    #[test]
    fn manual_games() {
        let g = manual_game(Path::new(r"C:\Users\moi\Desktop\Albion Online.lnk")).unwrap();
        assert_eq!((g.name.as_str(), g.store), ("Albion Online", Store::Other));
        assert!(can_add(Path::new("Jeu.EXE")) && can_add(Path::new("a.url")) && !can_add(Path::new("notes.txt")));
    }

    #[test]
    fn steam_states() {
        let acf = |flags: u32, extra: &str| format!("\"StateFlags\"\t\t\"{flags}\"\n\"BytesDownloaded\"\t\t\"250\"\n\"BytesToDownload\"\t\t\"1000\"\n{extra}");
        assert_eq!(steam_status(&acf(4, "")), Status::Ready);
        assert_eq!(steam_status(&acf(6, "")), Status::UpdateNeeded(750));
        assert_eq!(Status::UpdateNeeded(1_967_520).label().unwrap(), "Mise à jour requise · 1 Mo");
        assert_eq!(Status::UpdateNeeded(1_461_263_344).label().unwrap(), "Mise à jour requise · 1.5 Go");
        assert_eq!(steam_status(&acf(4 | 2 | 1024 | (1 << 20), "")), Status::Updating(25));
        assert_eq!(steam_status(&acf(4 | 2 | 512, "")), Status::UpdatePaused);
        assert_eq!(steam_status(&acf(4 | 32, "")), Status::Problem("Fichiers manquants".into()));
        assert!(matches!(steam_status(&acf(6, "\"UpdateResult\"\t\t\"12\"")), Status::Problem(p) if p.contains("12")));
    }

    #[test]
    fn steam_rejects_redist_and_bad_ids() {
        let none = Path::new("inexistant");
        assert!(parse_acf("\"appid\" \"228980\"\n\"name\" \"Steamworks Common Redistributables\"", none).is_none());
        assert!(parse_acf("\"appid\" \"1&calc\"\n\"name\" \"X\"", none).is_none());
    }

    #[cfg(windows)]
    #[test]
    fn lists_running_programs() {
        let me = std::env::current_exe().unwrap();
        assert!(processes().iter().any(|(pid, exe)| *pid == std::process::id() && exe == &me));
    }

    #[test]
    fn steam_update_setting() {
        let acf = "\"AppState\"\n{\n\t\"appid\"\t\t\"730\"\n\t\"AutoUpdateBehavior\"\t\t\"0\"\n\t\"UserConfig\"\n\t{\n\t}\n}\n";
        let new = update_immediately(acf).unwrap();
        assert!(new.contains("\n\t\"AutoUpdateBehavior\"\t\t\"2\"\n") && new.ends_with("}\n"));
        assert_eq!(new.replace("\"2\"", "\"0\""), acf);
        assert!(update_immediately(&new).is_none());
        assert!(update_immediately("\"appid\" \"1\"").is_none());
    }

    #[test]
    fn running_game() {
        let p = |pid: u32, s: &str| (pid, PathBuf::from(s));
        let procs = [
            p(1, r"C:\Users\moi\AppData\Local\WarThunder\launcher.exe"),
            p(2, r"C:\Users\moi\AppData\Local\WarThunder\beac_wt_mlauncher.exe"),
            p(3, r"C:\Users\moi\AppData\Local\WarThunder\win64\aces.exe"),
            p(4, r"C:\Users\moi\AppData\Local\WarThunderBis\aces.exe"),
            p(5, r"C:\Riot Games\VALORANT\live\ShooterGame\Binaries\Win64\VALORANT-Win64-Shipping.exe"),
        ];
        assert_eq!(game_pids(Path::new(r"C:\Users\moi\AppData\Local\WarThunder\"), &procs), vec![3]);
        assert_eq!(game_pids(Path::new("C:/Riot Games/VALORANT/live"), &procs), vec![5]);
        assert!(game_pids(Path::new(r"C:\Riot Games\VALORANT\live"), &procs[..4]).is_empty());
        assert!(game_pids(Path::new(r"C:\"), &procs).is_empty());
    }

    /// Simule une clé de registre à partir de paires (nom, valeur).
    fn reg<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |k| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string())
    }

    #[test]
    fn gog_registry_entry() {
        let key = reg(&[("gameName", "The Witcher 3"), ("exe", r"C:\GOG Games\Witcher 3\bin\x64\witcher3.exe"), ("path", r"C:\GOG Games\Witcher 3")]);
        let g = gog_game(&key).unwrap();
        assert_eq!((g.name.as_str(), g.store), ("The Witcher 3", Store::Gog));
        assert_eq!(
            g.launch,
            Launch::Program {
                exe: r"C:\GOG Games\Witcher 3\bin\x64\witcher3.exe".into(),
                args: vec![],
                dir: Some(r"C:\GOG Games\Witcher 3".into())
            }
        );
        assert!(gog_game(&reg(&[("gameName", "Sans exe")])).is_none());
    }

    #[test]
    fn battlenet_uninstall_entries() {
        let bnet = Path::new(r"C:\BNet\Battle.net.exe");
        let ow = reg(&[
            ("DisplayName", "Overwatch"),
            ("UninstallString", r#""C:\ProgramData\Battle.net\Agent\Blizzard Uninstaller.exe" --lang=frFR --uid=prometheus --displayname="Overwatch""#),
        ]);
        let g = bnet_game(&ow, bnet).unwrap();
        assert_eq!(g.launch, Launch::Program { exe: bnet.into(), args: vec!["--exec=launch Pro".into()], dir: None });

        let unknown = reg(&[
            ("DisplayName", "Nouveau jeu"),
            ("UninstallString", r#""C:\ProgramData\Battle.net\Agent\Blizzard Uninstaller.exe" --uid=xyz"#),
        ]);
        assert_eq!(bnet_game(&unknown, bnet).unwrap().launch, Launch::Url("battlenet://".into()));

        let other = reg(&[("DisplayName", "7-Zip"), ("UninstallString", r"C:\Program Files\7-Zip\Uninstall.exe")]);
        assert!(bnet_game(&other, bnet).is_none());
        // Le client Battle.net lui-même n'a pas de --uid : ce n'est pas un jeu.
        let client = reg(&[("DisplayName", "Battle.net"), ("UninstallString", r#""C:\Program Files (x86)\Battle.net\Battle.net Uninstaller.exe""#)]);
        assert!(bnet_game(&client, bnet).is_none());
    }

    #[test]
    fn steam_art_flat_and_hashed() {
        let dir = std::env::temp_dir().join(format!("lanceur-art-{}", std::process::id()));
        fs::create_dir_all(dir.join("ab12")).unwrap();
        fs::write(dir.join("ab12").join("library_header.jpg"), b"").unwrap();
        fs::write(dir.join("library_hero.jpg"), b"").unwrap();
        let cover = find_art(&dir, &["header.jpg", "library_header.jpg"]);
        let hero = find_art(&dir, &["library_hero.jpg"]);
        let missing = find_art(&dir, &["header.jpg"]);
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(cover, Some(dir.join("ab12").join("library_header.jpg")));
        assert_eq!(hero, Some(dir.join("library_hero.jpg")));
        assert_eq!(missing, None);
    }

    #[test]
    fn steam_library_paths() {
        let line = "\t\t\"path\"\t\t\"D:\\\\SteamLibrary\"";
        let (k, v) = kv(line).unwrap();
        assert_eq!((k, v.replace(r"\\", r"\").as_str()), ("path", r"D:\SteamLibrary"));
    }

    #[test]
    fn epic_manifest() {
        let json = r#"{"DisplayName":"Jeu Test","AppName":"Fennec","CatalogNamespace":"ns1","CatalogItemId":"abc","InstallSize":5,"AppCategories":["public","games"]}"#;
        let g = parse_epic(json).unwrap();
        assert_eq!(g.launch, Launch::Url("com.epicgames.launcher://apps/ns1%3Aabc%3AFennec?action=launch&silent=true".into()));
        assert!(parse_epic(r#"{"DisplayName":"Plugin","AppName":"P","AppCategories":["plugins"]}"#).is_none());
        assert!(parse_epic(r#"{"DisplayName":"X","AppName":"a&b"}"#).is_none());
    }

    #[test]
    fn wallpaper_engine_project() {
        let dir = Path::new(r"C:\ws\123");
        let w = parse_wallpaper(dir, r#"{"title":" Ciel ","preview":"preview.gif","type":"scene","contentrating":"Everyone"}"#).unwrap();
        assert_eq!((w.title.as_str(), w.adult), ("Ciel", false));
        assert_eq!((w.project, w.preview, w.video), (dir.join("project.json"), Some(dir.join("preview.gif")), None));
        let v = parse_wallpaper(dir, r#"{"title":"Pluie","type":"video","file":"pluie.mp4"}"#).unwrap();
        assert_eq!(v.video, Some(dir.join("pluie.mp4")));
        assert!(parse_wallpaper(dir, r#"{"title":"X","contentrating":"Mature"}"#).unwrap().adult);
        assert!(parse_wallpaper(dir, r#"{"preview":"p.jpg"}"#).is_none()); // sans titre
    }
}
