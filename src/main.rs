#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(windows)]
mod audio;
#[cfg(windows)]
mod popout;
mod scan;
mod art;
mod update;
#[cfg(windows)]
mod video;

use eframe::egui::{
    self, ecolor::HsvaGamma, Align, Align2, Color32, ColorImage, CornerRadius, FontFamily, FontId, Layout, Rect,
    Response, RichText, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Vec2, pos2, vec2,
};
use scan::{Game, Status, Store, WallpaperEngine};
use std::f32::consts::TAU;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};

/// Une image chargée et le moment où elle est arrivée (pour son fondu d'apparition).
type Art = Option<(TextureHandle, f64)>;

/// Ce qu'une image à charger va illustrer : jaquette, bannière ou aperçu Wallpaper Engine.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Cover,
    Hero,
    WeThumb,
}

struct Job {
    idx: usize,
    kind: Kind,
    path: PathBuf,
}

struct Decoded {
    idx: usize,
    kind: Kind,
    img: ColorImage,
}

/// Décodage et réduction des images hors du thread d'affichage : aucune saccade pendant les animations.
fn spawn_loader(ctx: &egui::Context) -> (Sender<Job>, Receiver<Decoded>) {
    let (jobs_tx, jobs_rx) = mpsc::channel::<Job>();
    let (out_tx, out_rx) = mpsc::channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        for job in jobs_rx {
            let max_w = match job.kind {
                Kind::Cover => 480,
                Kind::Hero => 1600,
                Kind::WeThumb => 220,
            };
            let Some(img) = decode(&job.path, max_w) else { continue };
            if out_tx.send(Decoded { idx: job.idx, kind: job.kind, img }).is_err() {
                break; // nouvelle analyse lancée : ce chargeur est obsolète
            }
            ctx.request_repaint();
        }
    });
    (jobs_tx, out_rx)
}

/// Réduit à `max_w` de large : la carte graphique ne garde que ce qui s'affiche.
fn decode(path: &Path, max_w: u32) -> Option<ColorImage> {
    let img = image::open(path).ok()?;
    let img = if img.width() > max_w { img.thumbnail(max_w, u32::MAX) } else { img };
    Some(color_image(&img))
}

fn color_image(img: &image::DynamicImage) -> ColorImage {
    let rgba = img.to_rgba8();
    ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw())
}

/// Coordonnées de texture qui remplissent `area` sans déformer l'image (recadrage centré, comme `object-fit: cover`).
fn cover_uv(img: Vec2, area: Vec2) -> Rect {
    let (ia, aa) = (img.x / img.y, area.x / area.y);
    if ia > aa {
        let w = aa / ia;
        Rect::from_min_max(pos2((1.0 - w) / 2.0, 0.0), pos2((1.0 + w) / 2.0, 1.0))
    } else {
        let h = ia / aa;
        Rect::from_min_max(pos2(0.0, (1.0 - h) / 2.0), pos2(1.0, (1.0 + h) / 2.0))
    }
}

fn paint_art(ui: &egui::Ui, tex: &TextureHandle, rect: Rect, radius: CornerRadius, zoom: f32, tint: Color32) {
    let uv = cover_uv(tex.size_vec2(), rect.size());
    egui::Image::from_texture(egui::load::SizedTexture::from_handle(tex))
        .uv(uv.shrink2(uv.size() * zoom))
        .corner_radius(radius)
        .tint(tint)
        .paint_at(ui, rect);
}

fn art_alpha(art: &Art, now: f64, anim: bool) -> f32 {
    art.as_ref().map_or(0.0, |(_, at)| if anim { ease_out((now - at) / 0.35) } else { 1.0 })
}

/// Relief des cartes et de la bannière.
#[derive(Clone, Copy, PartialEq)]
enum Depth {
    Flat,
    Soft,
    Neon,
}

/// Tous les réglages visuels d'un thème (l'équivalent des variables CSS d'une page web).
struct Theme {
    name: &'static str,
    dark: bool,
    bg: Color32,
    /// Cartes et barre du haut ; semi-transparent = effet verre au-dessus du fond d'écran.
    panel: Color32,
    raised: Color32,
    line: Color32,
    text: Color32,
    muted: Color32,
    accent: Color32,
    /// Second accent : carte sélectionnée, thème choisi.
    accent2: Color32,
    on_accent: Color32,
    radius: u8,
    /// Contour d'1 px autour des cartes.
    border: bool,
    depth: Depth,
    /// Fichier dans C:\Windows\Fonts ; None ou absent = police par défaut d'egui (douce).
    font: Option<&'static str>,
    /// Photo Unsplash (licence Unsplash : usage libre, sans attribution obligatoire), embarquée dans l'exécutable.
    wallpaper: &'static [u8],
    /// Voile dégradé (haut, bas) posé sur le fond d'écran pour garder le texte lisible.
    veil: [Color32; 2],
    /// Fond d'écran flouté (effet « backdrop-blur »).
    blur: bool,
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// Couleur avec opacité `a` (0–255), déjà prémultipliée comme egui l'attend.
const fn rgba(hex: u32, a: u8) -> Color32 {
    let r = ((hex >> 16) & 0xFF) * a as u32 / 255;
    let g = ((hex >> 8) & 0xFF) * a as u32 / 255;
    let b = (hex & 0xFF) * a as u32 / 255;
    Color32::from_rgba_premultiplied(r as u8, g as u8, b as u8, a)
}

static THEMES: [Theme; 6] = [
    // https://unsplash.com/photos/fa647821eba0 : lac de montagne au lever du jour.
    Theme {
        name: "Nature", dark: false,
        bg: rgb(0xF4EFE6), panel: rgba(0xFFFDF8, 225), raised: rgb(0xE9E1D3), line: rgb(0xD9CEBB),
        text: rgb(0x2D4F3E), muted: rgb(0x5F7468), accent: rgb(0x2D4F3E), accent2: rgb(0xE09F3E), on_accent: rgb(0xF4EFE6),
        radius: 16, border: false, depth: Depth::Soft, font: None,
        wallpaper: include_bytes!("../assets/nature.jpg"), veil: [rgba(0xF4EFE6, 140), rgba(0xF4EFE6, 225)], blur: false,
    },
    // https://unsplash.com/photos/4b4a1ae0f04d : vagues blanches abstraites.
    Theme {
        name: "Minimalisme", dark: false,
        bg: rgb(0xF8F9FA), panel: rgb(0xFFFFFF), raised: rgb(0xF1F3F5), line: rgb(0xE5E7EB),
        text: rgb(0x111111), muted: rgb(0x6B7280), accent: rgb(0x111111), accent2: rgb(0x111111), on_accent: rgb(0xFFFFFF),
        radius: 8, border: true, depth: Depth::Flat, font: Some("segoeui.ttf"),
        wallpaper: include_bytes!("../assets/minimal.jpg"), veil: [rgba(0xF8F9FA, 190), rgba(0xF8F9FA, 235)], blur: false,
    },
    // https://unsplash.com/photos/e999c86e7455 : rue de nuit aux néons.
    Theme {
        name: "Néon", dark: true,
        bg: rgb(0x090A0F), panel: rgba(0x12141F, 150), raised: rgb(0x1A1D2B), line: rgba(0x00F0FF, 70),
        text: rgb(0xE6FBFF), muted: rgb(0x8A93B8), accent: rgb(0x00F0FF), accent2: rgb(0xFF007F), on_accent: rgb(0x090A0F),
        radius: 10, border: true, depth: Depth::Neon, font: Some("bahnschrift.ttf"),
        wallpaper: include_bytes!("../assets/neon.jpg"), veil: [rgba(0x090A0F, 110), rgba(0x090A0F, 200)], blur: false,
    },
    // https://unsplash.com/photos/58ef4a67b2a7 : marbrure rose et bleu pastel.
    Theme {
        name: "Pastel", dark: false,
        bg: rgb(0xFFF8F0), panel: rgba(0xFFFFFF, 215), raised: rgb(0xF8D5D8), line: rgb(0xF0C6CB),
        text: rgb(0x4A3B47), muted: rgb(0x8C7A88), accent: rgb(0xB8D8E8), accent2: rgb(0xE8A5AD), on_accent: rgb(0x2E3F4F),
        radius: 24, border: false, depth: Depth::Soft, font: Some("georgia.ttf"),
        wallpaper: include_bytes!("../assets/pastel.jpg"), veil: [rgba(0xFFF8F0, 130), rgba(0xFFF8F0, 215)], blur: false,
    },
    // https://unsplash.com/photos/efcbd6e3f031 : texture sombre.
    Theme {
        name: "Luxe", dark: true,
        bg: rgb(0x121212), panel: rgba(0x1E1E1E, 235), raised: rgb(0x2A2A2A), line: rgb(0x4A3F22),
        text: rgb(0xF5F5F5), muted: rgb(0xA8A29A), accent: rgb(0xD4AF37), accent2: rgb(0xD4AF37), on_accent: rgb(0x121212),
        radius: 6, border: true, depth: Depth::Soft, font: Some("pala.ttf"),
        wallpaper: include_bytes!("../assets/luxe.jpg"), veil: [rgba(0x121212, 100), rgba(0x121212, 190)], blur: false,
    },
    // https://unsplash.com/photos/a171c1080cb0 : récif sous-marin.
    Theme {
        name: "Océan", dark: true,
        bg: rgb(0x0A192F), panel: rgba(0x112240, 170), raised: rgb(0x1D3557), line: rgb(0x233554),
        text: rgb(0xCCD6F6), muted: rgb(0x8892B0), accent: rgb(0x64FFDA), accent2: rgb(0x64FFDA), on_accent: rgb(0x0A192F),
        radius: 14, border: false, depth: Depth::Soft, font: Some("segoeui.ttf"),
        wallpaper: include_bytes!("../assets/ocean.jpg"), veil: [rgba(0x0A192F, 200), rgba(0x0B4A55, 140)], blur: true,
    },
];

/// Les polices des thèmes, lues une fois dans Windows. Une police absente est ignorée (police par défaut).
fn theme_fonts() -> egui::FontDefinitions {
    let mut defs = egui::FontDefinitions::default();
    let base = defs.families[&FontFamily::Proportional].clone();
    for f in THEMES.iter().filter_map(|t| t.font) {
        if defs.font_data.contains_key(f) {
            continue;
        }
        let Ok(bytes) = std::fs::read(Path::new(r"C:\Windows\Fonts").join(f)) else { continue };
        defs.font_data.insert(f.into(), Arc::new(egui::FontData::from_owned(bytes)));
        // Les symboles absents de la police (⚙ ⟳ ▶) viennent des polices d'egui qui suivent.
        defs.families.insert(FontFamily::Name(f.into()), [vec![f.to_string()], base.clone()].concat());
    }
    defs
}

fn family(fonts: &egui::FontDefinitions, th: &Theme) -> FontFamily {
    match th.font {
        Some(f) if fonts.font_data.contains_key(f) => FontFamily::Name(f.into()),
        _ => FontFamily::Proportional,
    }
}

fn apply_theme(ctx: &egui::Context, th: &Theme, fonts: &egui::FontDefinitions) {
    let mut v = if th.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    v.panel_fill = th.bg;
    v.window_fill = th.bg;
    v.window_stroke = Stroke::new(1.0_f32, th.line);
    v.window_corner_radius = CornerRadius::same(th.radius.min(16));
    v.extreme_bg_color = th.raised;
    v.selection.bg_fill = th.accent;
    v.selection.stroke = Stroke::new(1.0_f32, th.on_accent);
    v.widgets.noninteractive.fg_stroke.color = th.text;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, th.line);
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active] {
        w.fg_stroke.color = th.text;
        w.corner_radius = CornerRadius::same(th.radius.min(10));
    }
    v.widgets.inactive.weak_bg_fill = th.raised;
    v.widgets.inactive.bg_fill = th.raised;
    v.widgets.hovered.weak_bg_fill = th.line;
    v.widgets.hovered.bg_fill = th.line;
    ctx.set_visuals(v);

    // La police du thème passe en tête : tout le texte de l'app la prend.
    let mut fonts = fonts.clone();
    if let FontFamily::Name(f) = family(&fonts, th) {
        fonts.families.entry(FontFamily::Proportional).or_default().insert(0, f.to_string());
    }
    ctx.set_fonts(fonts);
}

/// Ombre du thème, `k` de 0 à 1 (repos → survol). Aucune pour un thème plat.
fn shadow(th: &Theme, k: f32) -> Option<egui::Shadow> {
    let (offset, blur, color) = match th.depth {
        Depth::Flat => return None,
        Depth::Soft => ([0, 8], 24, Color32::from_black_alpha(if th.dark { 120 } else { 50 })),
        Depth::Neon => ([0, 0], 18, th.accent.gamma_multiply(0.5)),
    };
    Some(egui::Shadow { offset, blur, spread: 0, color: color.gamma_multiply(k) })
}

/// Rectangle en dégradé vertical.
fn gradient(p: &egui::Painter, r: Rect, [top, bottom]: [Color32; 2]) {
    let mut m = egui::Mesh::default();
    for (pos, c) in [(r.left_top(), top), (r.right_top(), top), (r.left_bottom(), bottom), (r.right_bottom(), bottom)] {
        m.colored_vertex(pos, c);
    }
    m.add_triangle(0, 1, 2);
    m.add_triangle(1, 3, 2);
    p.add(m);
}

/// Fonds d'écran décodés hors du thread d'affichage. Tâche : (thème, aperçu ?).
fn spawn_walls(ctx: &egui::Context) -> (Sender<(usize, bool)>, Receiver<(usize, bool, ColorImage)>) {
    let (tx, jobs) = mpsc::channel::<(usize, bool)>();
    let (out, rx) = mpsc::channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        for (i, preview) in jobs {
            let th = &THEMES[i];
            let Ok(img) = image::load_from_memory(th.wallpaper) else { continue };
            let img = match (preview, th.blur) {
                (true, _) => img.thumbnail(320, u32::MAX),
                // Flouter une image réduite coûte peu ; la carte graphique la ré-agrandit en douceur.
                (false, true) => img.thumbnail(640, u32::MAX).blur(6.0),
                (false, false) => img.thumbnail(1920, u32::MAX),
            };
            if out.send((i, preview, color_image(&img))).is_err() {
                break;
            }
            ctx.request_repaint();
        }
    });
    (tx, rx)
}

/// Couleurs de jaquette dérivées du nom : (fond, halo, position horizontale du motif).
fn palette(g: &Game) -> (Color32, Color32, f32) {
    let seed = g.seed();
    let hue = (seed % 360) as f32 / 360.0;
    let cx = 0.25 + ((seed >> 16) % 55) as f32 / 100.0;
    // HsvaGamma (et non Hsva, linéaire) : sinon les fonds sortent pastel et le texte blanc devient illisible.
    (HsvaGamma { h: hue, s: 0.6, v: 0.36, a: 1.0 }.into(), HsvaGamma { h: hue, s: 0.45, v: 0.98, a: 1.0 }.into(), cx)
}

/// Relit l'état des jeux Steam toutes les 3 s ; n'envoie (et ne redessine) que s'il a changé.
fn spawn_statuses(ctx: &egui::Context) -> Receiver<Vec<(String, Status)>> {
    let (tx, rx) = mpsc::channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let mut last = Vec::new();
        loop {
            let now = scan::steam_statuses();
            if now != last {
                if tx.send(now.clone()).is_err() {
                    return;
                }
                ctx.request_repaint();
                last = now;
            }
            std::thread::sleep(std::time::Duration::from_secs(3));
        }
    });
    rx
}

/// Relit les programmes en cours toutes les 2 s (pour savoir quel jeu tourne) ; n'envoie que s'ils ont changé.
fn spawn_processes(ctx: &egui::Context) -> Receiver<Vec<(u32, PathBuf)>> {
    let (tx, rx) = mpsc::channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let mut last = Vec::new();
        loop {
            let now = scan::processes();
            if now != last {
                if tx.send(now.clone()).is_err() {
                    return;
                }
                ctx.request_repaint();
                last = now;
            }
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
    });
    rx
}

/// Où en est le jeu sélectionné, pour son bouton.
#[derive(Clone, Copy, PartialEq)]
enum Run {
    Idle,
    /// Jouer vient d'être cliqué, le jeu n'est pas encore là.
    Starting,
    Playing,
}

/// Le temps qu'on attend un jeu après Jouer (une mise à jour Steam peut passer avant).
const START_WAIT: f64 = 90.0;

/// Pastille d'état d'un jeu (mise à jour, erreur…) ; rien s'il est prêt.
fn status_pill(p: &egui::Painter, at: egui::Pos2, s: &Status, alpha: f32) {
    let Some(text) = s.label() else { return };
    let (fill, ink) = match s {
        Status::Problem(_) => (Color32::from_rgb(0xE5, 0x48, 0x4D), Color32::WHITE),
        Status::UpdateNeeded(_) | Status::UpdatePaused => (Color32::from_rgb(0xF5, 0xA5, 0x24), Color32::from_rgb(0x1A, 0x14, 0x08)),
        _ => (Color32::from_rgb(0x3B, 0x82, 0xF6), Color32::WHITE),
    };
    let label = p.layout_no_wrap(text, FontId::proportional(12.0), ink.gamma_multiply(alpha));
    let r = Rect::from_min_size(at, label.size() + vec2(16.0, 6.0));
    p.rect_filled(r, CornerRadius::same((r.height() / 2.0) as u8), fill.gamma_multiply(alpha));
    p.galley(r.min + vec2(8.0, 3.0), label, ink);
}

fn size_label(bytes: u64) -> String {
    if bytes == 0 { String::new() } else { format!("{:.1} Go", bytes as f64 / 1e9) }
}

/// 0 → 1 avec ralentissement en fin de course.
fn ease_out(t: f64) -> f32 {
    let t = t.clamp(0.0, 1.0) as f32;
    1.0 - (1.0 - t).powi(3)
}

/// Écran de démarrage, façon Discord : petite fenêtre animée pendant l'analyse et la recherche de mise à jour.
struct Boot {
    started: f64,
    updates: Receiver<update::Msg>,
    /// Étape de la mise à jour en cours (téléchargement, installation), sinon None.
    status: Option<String>,
    /// Recherche de mise à jour terminée (rien à installer).
    checked: bool,
}

struct App {
    boot: Option<Boot>,
    /// Position et taille de la fenêtre (hors plein écran), et si elle était agrandie : rétablies après l'écran de démarrage.
    window: Option<(Rect, bool)>,
    games: Vec<Game>,
    /// Raccourcis et programmes ajoutés à la main, en les glissant sur le launcher.
    manual: Vec<PathBuf>,
    /// Noms des jeux dont la bannière vient d'être trouvée en ligne.
    art_found: Option<Receiver<String>>,
    /// État des jeux Steam (mise à jour, erreur), relu toutes les quelques secondes.
    statuses: Receiver<Vec<(String, Status)>>,
    /// Programmes en cours, relus toutes les 2 s.
    procs: Receiver<Vec<(u32, PathBuf)>>,
    running: Vec<(u32, PathBuf)>,
    /// Jeu lancé depuis le launcher et l'heure du clic, tant qu'il n'est pas encore apparu.
    starting: Option<(String, f64)>,
    /// « Tout mettre à jour » en cours (Steam redémarre en arrière-plan).
    updating_all: Option<Receiver<Result<usize, String>>>,
    scanning: Option<Receiver<(Vec<Game>, Option<WallpaperEngine>)>>,
    /// Wallpaper Engine, s'il est installé, et l'aperçu de chacun de ses fonds.
    we: Option<WallpaperEngine>,
    we_thumbs: Vec<Art>,
    we_asked: Vec<bool>,
    /// Mode « Wallpaper Engine » : le fond choisi est joué par Wallpaper Engine dans une fenêtre
    /// gardée sous le launcher, visible à travers sa fenêtre transparente. Le bureau n'est pas touché.
    we_bg: bool,
    /// `project.json` du fond choisi.
    we_current: String,
    /// Fond actuellement ouvert dans la fenêtre de Wallpaper Engine (None : fermée).
    we_open: Option<String>,
    /// Dernière image du fond Wallpaper Engine, affichée figée quand Wallpaper Engine est fermé.
    we_still: Option<TextureHandle>,
    /// Fond (`project.json`) que montre `we_still`.
    we_still_for: String,
    /// Moment où photographier le fond qui vient de s'afficher.
    we_capture_at: Option<f64>,
    /// Avant ce moment, on laisse à Wallpaper Engine le temps d'ouvrir le fond demandé.
    we_retry_at: f64,
    /// Fond choisi joué par le launcher depuis sa copie téléchargée (plus besoin de Wallpaper Engine), et son image courante.
    #[cfg(windows)]
    we_player: Option<(String, video::Player)>,
    we_frame: Option<TextureHandle>,
    we_saving: Option<Saving>,
    /// Fond dont le téléchargement a échoué : pas de nouvel essai automatique.
    we_failed: String,
    we_mute: bool,
    /// Son actuellement coupé par le launcher. Part de « non » : au lancement on ne remet jamais
    /// le son, pour ne pas défaire un réglage fait à la main dans le mélangeur de Windows.
    we_mute_sent: bool,
    muter: Option<Sender<bool>>,
    show_adult: bool,
    selected: usize,
    selected_at: f64,
    filter: Option<Store>,
    query: String,
    theme: usize,
    applied_theme: Option<usize>,
    animations: bool,
    shown_at: f64,
    error: Option<String>,
    loader: Option<(Sender<Job>, Receiver<Decoded>)>,
    covers: Vec<Art>,
    heroes: Vec<Art>,
    hero_asked: Vec<bool>,
    settings: bool,
    fonts: egui::FontDefinitions,
    /// Par thème : fond d'écran plein format (chargé à la première utilisation) et aperçu du sélecteur.
    walls: Vec<Art>,
    previews: Vec<Art>,
    wall_asked: Vec<bool>,
    wall_jobs: (Sender<(usize, bool)>, Receiver<(usize, bool, ColorImage)>),
}

impl App {
    fn new(cc: &eframe::CreationContext) -> Self {
        let saved = |key: &str| cc.storage.and_then(|s| s.get_string(key));
        let (tx, updates) = mpsc::channel();
        let ctx = cc.egui_ctx.clone();
        std::thread::spawn(move || {
            update::run(tx);
            ctx.request_repaint();
        });
        let mut app = App {
            boot: Some(Boot { started: 0.0, updates, status: None, checked: false }),
            window: saved(KEY_WINDOW).and_then(|s| parse_window(&s)),
            games: Vec::new(),
            art_found: None,
            manual: saved(KEY_MANUAL).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default(),
            statuses: spawn_statuses(&cc.egui_ctx),
            procs: spawn_processes(&cc.egui_ctx),
            running: Vec::new(),
            starting: None,
            updating_all: None,
            scanning: None,
            we: None,
            we_thumbs: Vec::new(),
            we_asked: Vec::new(),
            we_bg: saved(KEY_DESKTOP).as_deref() == Some("true"),
            we_current: saved(KEY_WE_CURRENT).unwrap_or_default(),
            we_open: None,
            we_still: still_path()
                .and_then(|p| decode(&p, 4096))
                .map(|img| cc.egui_ctx.load_texture("fond-we-fige", img, TextureOptions::LINEAR)),
            we_still_for: saved(KEY_WE_STILL).unwrap_or_default(),
            we_capture_at: None,
            we_retry_at: 0.0,
            #[cfg(windows)]
            we_player: None,
            we_frame: None,
            we_saving: None,
            we_failed: String::new(),
            we_mute: saved(KEY_WE_MUTE).as_deref() == Some("true"),
            we_mute_sent: false,
            #[cfg(windows)]
            muter: Some(audio::spawn_muter()),
            #[cfg(not(windows))]
            muter: None,
            show_adult: false,
            selected: 0,
            selected_at: 0.0,
            filter: None,
            query: String::new(),
            theme: saved_theme(saved(KEY_THEME)),
            applied_theme: None,
            animations: saved(KEY_ANIMATIONS).as_deref() != Some("false"),
            shown_at: 0.0,
            error: None,
            loader: None,
            covers: Vec::new(),
            heroes: Vec::new(),
            hero_asked: Vec::new(),
            settings: false,
            fonts: theme_fonts(),
            walls: vec![None; THEMES.len()],
            previews: vec![None; THEMES.len()],
            wall_asked: vec![false; THEMES.len()],
            wall_jobs: spawn_walls(&cc.egui_ctx),
        };
        app.request_wall(app.theme); // le fond du thème actif d'abord, puis les aperçus
        for i in 0..THEMES.len() {
            let _ = app.wall_jobs.0.send((i, true));
        }
        app.start_scan(&cc.egui_ctx);
        app
    }

    /// Met la fenêtre de Wallpaper Engine en accord avec les réglages : ouverte sur le fond choisi, ou fermée.
    fn sync_we(&mut self, now: f64) {
        // Son coupé seulement tant que le fond Wallpaper Engine est affiché dans le launcher.
        let mute = self.we_bg && self.we_mute;
        if mute != self.we_mute_sent {
            if let Some(tx) = &self.muter {
                let _ = tx.send(mute);
            }
            self.we_mute_sent = mute;
        }
        let Some(we) = &self.we else { return };
        // Rien n'est envoyé tant que Wallpaper Engine est fermé : nos commandes le relanceraient.
        // Le fond s'ouvrira dès son retour.
        if !we_running() {
            return;
        }
        // La fenêtre de Wallpaper Engine ne sert plus une fois le fond téléchargé.
        let want = (self.we_bg && !self.we_current.is_empty() && self.we_local().is_none()).then(|| self.we_current.clone());
        if want == self.we_open {
            return;
        }
        let sent = match &want {
            Some(project) => scan::show_wallpaper(we, Path::new(project)),
            None => scan::close_wallpaper(we),
        };
        self.error = sent.err().map(|e| format!("Wallpaper Engine ne répond pas : {e}"));
        self.we_open = want;
        self.we_capture_at = None;
        self.we_retry_at = now + 5.0;
    }

    /// Photographie le fond affiché (une fois par fond) : c'est l'image figée montrée si Wallpaper Engine se ferme.
    fn capture_we(&mut self, ctx: &egui::Context, now: f64) {
        let Some(open) = self.we_open.clone() else { return };
        if self.we_still_for == open {
            return;
        }
        // Quelques secondes après l'ouverture, le temps que le fond soit dessiné.
        let at = *self.we_capture_at.get_or_insert(now + 3.0);
        if now < at {
            return;
        }
        let Some((w, h, px)) = capture_we_window() else {
            self.we_capture_at = Some(now + 10.0); // pas encore dessiné : on réessaie plus tard
            return;
        };
        self.we_capture_at = None;
        let img = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &px);
        self.we_still = Some(ctx.load_texture("fond-we-fige", img, TextureOptions::LINEAR));
        self.we_still_for = open;
        if let Some(path) = still_path() {
            // Gardée sur disque pour le prochain lancement ; l'encodage se fait hors du thread d'affichage.
            std::thread::spawn(move || {
                if let Some(img) = image::RgbaImage::from_raw(w, h, px) {
                    let _ = image::DynamicImage::ImageRgba8(img).to_rgb8().save(path);
                }
            });
        }
    }

    /// Copie téléchargée du fond choisi, si elle est complète.
    fn we_local(&self) -> Option<PathBuf> {
        (self.we_bg && !self.we_current.is_empty()).then(|| saved_wallpaper(&self.we_current)).flatten().filter(|p| p.exists())
    }

    /// Télécharge le fond choisi pour qu'il marche sans Wallpaper Engine : un fond vidéo est copié,
    /// une scène est filmée pendant que Wallpaper Engine l'affiche. Un seul à la fois.
    fn save_we(&mut self, we_shown: bool, now: f64) {
        if let Some(s) = &self.we_saving {
            if s.recording && s.project != self.we_current {
                s.stop.store(true, Relaxed); // la fenêtre de Wallpaper Engine montre déjà un autre fond
            }
            match s.done.try_recv() {
                Err(TryRecvError::Empty) => return,
                Ok(Err(e)) if s.project == self.we_current => {
                    self.error = Some(format!("Fond non téléchargé : {e}"));
                    self.we_failed = s.project.clone();
                }
                _ => {}
            }
            self.we_saving = None;
            return;
        }
        if self.we_current == self.we_failed || self.we_local().is_some() || !self.we_bg {
            return;
        }
        let Some(out) = saved_wallpaper(&self.we_current) else { return };
        let all = self.we.as_ref().map_or(&[][..], |we| &we.wallpapers[..]);
        let Some(w) = all.iter().find(|w| w.project.to_string_lossy() == self.we_current) else { return };
        let video = w.video.clone();
        // Une scène se filme une fois affichée, le temps qu'elle soit dessinée.
        if video.is_none() && !(we_shown && now > self.we_retry_at) {
            return;
        }
        let (pct, stop) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicBool::new(false)));
        let (tx, rx) = mpsc::channel();
        let (p, st, recording) = (pct.clone(), stop.clone(), video.is_none());
        std::thread::spawn(move || {
            let _ = std::fs::create_dir_all(out.parent().unwrap_or(&out));
            let r = match video {
                Some(src) => {
                    let part = out.with_extension("part");
                    copy_with_progress(&src, &part, &p).and_then(|_| std::fs::rename(&part, &out)).map_err(|e| e.to_string())
                }
                #[cfg(windows)]
                None => video::record(&out, RECORD_SECS, &p, &st, capture_we_window).map_err(|e| e.to_string()),
                #[cfg(not(windows))]
                None => Err(format!("scènes non prises en charge ici {st:?}")),
            };
            let _ = tx.send(r);
        });
        self.we_saving = Some(Saving { project: self.we_current.clone(), pct, stop, done: rx, recording });
    }

    /// Lance ou arrête la lecture du fond téléchargé, et prend sa dernière image.
    #[cfg(windows)]
    fn play_we(&mut self, ctx: &egui::Context) {
        match self.we_local() {
            Some(p) if self.we_player.as_ref().is_none_or(|(k, _)| *k != self.we_current) => {
                self.we_player = Some((self.we_current.clone(), video::play(p, 1920, ctx.clone())));
                self.we_frame = None;
            }
            None if self.we_player.is_some() => {
                self.we_player = None;
                self.we_frame = None;
            }
            _ => {}
        }
        let Some(img) = self.we_player.as_ref().and_then(|(_, pl)| pl.frame.lock().unwrap().take()) else { return };
        match &mut self.we_frame {
            Some(tex) => tex.set(img, TextureOptions::LINEAR),
            None => self.we_frame = Some(ctx.load_texture("fond-we-video", img, TextureOptions::LINEAR)),
        }
    }

    fn request_wall(&mut self, i: usize) {
        if !std::mem::replace(&mut self.wall_asked[i], true) {
            let _ = self.wall_jobs.0.send((i, false));
        }
    }

    /// L'analyse tourne dans un thread : l'interface reste fluide pendant la lecture disque.
    fn start_scan(&mut self, ctx: &egui::Context) {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let manual = self.manual.clone();
        std::thread::spawn(move || {
            let mut games = scan::scan_all(&manual);
            // Images gardées (trouvées en ligne ou choisies à la main) : elles priment sur celles de la boutique.
            for g in &mut games {
                let (cover, hero) = art::cached(&g.name);
                g.cover = cover.or(g.cover.take());
                g.hero = hero.or(g.hero.take());
            }
            let _ = tx.send((games, scan::wallpaper_engine()));
            ctx.request_repaint();
        });
        self.scanning = Some(rx);
    }

    /// Nouvelle liste de jeux : un chargeur neuf (l'ancien s'arrête seul), la grande image
    /// du jeu sélectionné d'abord, puis toutes les jaquettes. Les grandes images des autres
    /// jeux ne sont chargées qu'à leur sélection, pour ne pas remplir la mémoire vidéo.
    fn load_art(&mut self, ctx: &egui::Context) {
        let n = self.games.len();
        self.covers = vec![None; n];
        self.heroes = vec![None; n];
        self.hero_asked = vec![false; n];
        // Les aperçus Wallpaper Engine passent par le même chargeur, à la demande (quand ils s'affichent).
        let we_n = self.we.as_ref().map_or(0, |we| we.wallpapers.len());
        self.we_thumbs = vec![None; we_n];
        self.we_asked = vec![false; we_n];
        self.loader = Some(spawn_loader(ctx));
        self.request_hero(self.selected);
        if let Some((tx, _)) = &self.loader {
            for (idx, g) in self.games.iter().enumerate() {
                if let Some(path) = g.cover.clone() {
                    let _ = tx.send(Job { idx, kind: Kind::Cover, path });
                }
            }
        }
        // Jeux sans image : on les cherche sur le Steam Store, un par un, sans bloquer l'affichage.
        let missing: Vec<String> = self.games.iter().filter(|g| g.cover.is_none() && !art::known_missing(&g.name)).map(|g| g.name.clone()).collect();
        if !missing.is_empty() {
            let (tx, rx) = mpsc::channel();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                for name in missing {
                    if art::fetch(&name) == Ok(true) && tx.send(name).is_ok() {
                        ctx.request_repaint();
                    }
                }
            });
            self.art_found = Some(rx);
        }
    }

    /// Le jeu `name` a de nouvelles images sur disque : on les recharge.
    fn reload_art(&mut self, name: &str) {
        let Some(idx) = self.games.iter().position(|g| g.name == name) else { return };
        let (cover, hero) = art::cached(name);
        let g = &mut self.games[idx];
        (g.cover, g.hero) = (cover.or(g.cover.take()), hero.or(g.hero.take()));
        if let (Some((tx, _)), Some(path)) = (&self.loader, g.cover.clone()) {
            let _ = tx.send(Job { idx, kind: Kind::Cover, path });
        }
        if let Some(asked) = self.hero_asked.get_mut(idx) {
            *asked = false;
        }
        if idx == self.selected {
            self.request_hero(idx);
        }
    }

    fn request_hero(&mut self, idx: usize) {
        if self.hero_asked.get(idx) != Some(&false) {
            return;
        }
        self.hero_asked[idx] = true;
        if let (Some((tx, _)), Some(path)) = (&self.loader, self.games[idx].hero.clone()) {
            let _ = tx.send(Job { idx, kind: Kind::Hero, path });
        }
    }

    /// Écran de démarrage. Quand l'analyse et la recherche de mise à jour sont finies, la fenêtre
    /// reprend sa taille et sa place habituelles ; si une mise à jour est prête, on l'installe et on ferme.
    fn splash(&mut self, ctx: &egui::Context, now: f64) {
        let th = &THEMES[self.theme];
        let Some(boot) = &mut self.boot else { return };
        if boot.started == 0.0 {
            boot.started = now;
        }
        for msg in boot.updates.try_iter() {
            match msg {
                update::Msg::Downloading(pct) => boot.status = Some(format!("Téléchargement de la mise à jour… {pct} %")),
                update::Msg::Ready(path) => {
                    boot.status = Some("Installation de la mise à jour…".into());
                    if update::install(&path).is_ok() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    } else {
                        boot.checked = true;
                    }
                }
                update::Msg::Done => boot.checked = true,
            }
        }
        let status = boot.status.clone().unwrap_or_else(|| {
            if !boot.checked { "Recherche de mises à jour…" } else if self.scanning.is_some() { "Recherche de tes jeux…" } else { "Démarrage…" }.into()
        });
        // La carte : un anneau qui tourne autour du triangle « jouer », et l'étape en cours.
        let screen = ctx.screen_rect();
        let p = ctx.layer_painter(egui::LayerId::background());
        let card = screen.shrink(8.0);
        p.rect_filled(card, CornerRadius::same(18), th.panel.to_opaque());
        p.rect_stroke(card, CornerRadius::same(18), Stroke::new(1.0_f32, th.line), StrokeKind::Inside);
        let c = card.center() - vec2(0.0, 30.0);
        let t = (now - boot.started) as f32;
        let pulse = 1.0 + 0.06 * (t * 3.0).sin();
        dashed_ring(&p, c, 54.0, 10, 0.35, t * 1.6, Stroke::new(3.0_f32, th.accent));
        dashed_ring(&p, c, 42.0, 6, 0.5, -t * 2.3, Stroke::new(2.0_f32, th.accent2.gamma_multiply(0.8)));
        let h = 16.0 * pulse;
        p.add(egui::Shape::convex_polygon(
            vec![pos2(c.x - h * 0.6, c.y - h), pos2(c.x + h, c.y), pos2(c.x - h * 0.6, c.y + h)],
            th.accent,
            Stroke::NONE,
        ));
        p.text(card.center() + vec2(0.0, 70.0), Align2::CENTER_CENTER, status, FontId::proportional(15.0), th.text);
        p.text(card.center_bottom() - vec2(0.0, 22.0), Align2::CENTER_CENTER, concat!("v", env!("CARGO_PKG_VERSION")), FontId::proportional(11.0), th.muted);
        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
            if ui.interact(screen, ui.id().with("glisser"), Sense::drag()).drag_started() {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
        });
        ctx.request_repaint();

        // Au moins 1,2 s à l'écran, pour que l'animation se voie.
        if !(boot.checked && self.scanning.is_none() && now - boot.started > 1.2) {
            return;
        }
        self.boot = None;
        let size = vec2(1280.0, 800.0);
        let (rect, max) = self.window.unwrap_or_else(|| {
            let monitor = ctx.input(|i| i.viewport().monitor_size).unwrap_or(size + vec2(200.0, 200.0));
            (Rect::from_min_size(((monitor - size) / 2.0).max(Vec2::ZERO).to_pos2(), size), false)
        });
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(vec2(900.0, 600.0)));
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(rect.size()));
        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(rect.min));
        if max {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
        }
        self.shown_at = now; // les cartes apparaissent avec la fenêtre
        self.selected_at = now;
    }

    /// Glisser un raccourci ou un .exe sur le launcher l'ajoute à la bibliothèque.
    /// Une image glissée devient la bannière du jeu sélectionné.
    fn drop_games(&mut self, ctx: &egui::Context, th: &Theme) {
        let ok = |p: &Path| scan::can_add(p) || art::is_image(p);
        let (hovered, dropped) = ctx.input(|i| {
            let hovered = i.raw.hovered_files.iter().filter_map(|f| f.path.clone()).find(|p| ok(p));
            (hovered, i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).filter(|p| ok(p)).collect::<Vec<_>>())
        });
        let selected = self.games.get(self.selected).map(|g| g.name.clone());
        if let Some(h) = &hovered {
            let text = match (&selected, art::is_image(h)) {
                (Some(name), true) => format!("Dépose pour la bannière de {name}"),
                (None, true) => "Sélectionne d'abord un jeu".to_string(),
                _ => "Dépose pour ajouter à la bibliothèque".to_string(),
            };
            let screen = ctx.screen_rect();
            let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("depot")));
            p.rect_filled(screen, CornerRadius::ZERO, Color32::BLACK.gamma_multiply(0.55));
            let zone = screen.shrink(24.0);
            p.rect_stroke(zone, CornerRadius::same(th.radius), Stroke::new(2.0_f32, th.accent), StrokeKind::Inside);
            p.text(zone.center(), Align2::CENTER_CENTER, text, FontId::proportional(22.0), Color32::WHITE);
        }
        let (images, programs): (Vec<_>, Vec<_>) = dropped.into_iter().partition(|p| art::is_image(p));
        if let (Some(img), Some(name)) = (images.first(), &selected) {
            match art::set_custom(name, img) {
                Ok(()) => self.reload_art(name),
                Err(e) => self.error = Some(format!("Image non enregistrée : {e}")),
            }
        }
        let new: Vec<_> = programs.into_iter().filter(|p| !self.manual.contains(p)).collect();
        if !new.is_empty() {
            self.manual.extend(new);
            self.start_scan(ctx);
        }
    }

    fn play(&mut self, i: usize, now: f64) {
        if let Some(g) = self.games.get(i) {
            match self.run_state(g, now) {
                Run::Starting => {}
                Run::Playing => {
                    for pid in g.dir.as_deref().map(|d| scan::game_pids(d, &self.running)).unwrap_or_default() {
                        scan::kill(pid);
                    }
                }
                Run::Idle => {
                    self.error = scan::launch(&g.launch).err().map(|e| format!("Impossible de lancer {} : {e}", g.name));
                    if self.error.is_none() {
                        self.starting = Some((g.name.clone(), now));
                    }
                }
            }
        }
    }

    fn run_state(&self, g: &Game, now: f64) -> Run {
        if g.dir.as_deref().is_some_and(|d| !scan::game_pids(d, &self.running).is_empty()) {
            Run::Playing
        } else if self.starting.as_ref().is_some_and(|(n, t)| *n == g.name && now - t < START_WAIT) {
            Run::Starting
        } else {
            Run::Idle
        }
    }

    fn visible(&self) -> Vec<usize> {
        let q = self.query.to_lowercase();
        (0..self.games.len())
            .filter(|&i| {
                let g = &self.games[i];
                self.filter.is_none_or(|s| s == g.store) && g.name.to_lowercase().contains(&q)
            })
            .collect()
    }
}

const KEY_THEME: &str = "theme";
const KEY_ANIMATIONS: &str = "animations";
const KEY_DESKTOP: &str = "fond_wallpaper_engine";
const KEY_WE_CURRENT: &str = "fond_wallpaper_engine_choisi";
const KEY_WE_MUTE: &str = "fond_wallpaper_engine_muet";
const KEY_WE_STILL: &str = "fond_wallpaper_engine_fige";
const KEY_MANUAL: &str = "jeux_ajoutes";
const KEY_WINDOW: &str = "fenetre";
const SPLASH: Vec2 = vec2(300.0, 340.0);

/// "x,y,largeur,hauteur,agrandie" → (rectangle, agrandie).
fn parse_window(s: &str) -> Option<(Rect, bool)> {
    let p: Vec<&str> = s.split(',').collect();
    let n = |i: usize| p.get(i)?.parse::<f32>().ok();
    let rect = Rect::from_min_size(pos2(n(0)?, n(1)?), vec2(n(2)?, n(3)?));
    (rect.width() >= 900.0 && rect.height() >= 600.0).then_some((rect, p.get(4) == Some(&"true")))
}

/// Durée filmée d'une scène Wallpaper Engine, rejouée ensuite en boucle.
const RECORD_SECS: f32 = 20.0;

/// Un fond en cours de téléchargement.
struct Saving {
    project: String,
    /// Avancement, en %.
    pct: Arc<AtomicU32>,
    stop: Arc<AtomicBool>,
    done: Receiver<Result<(), String>>,
    /// Scène filmée (et non vidéo copiée).
    recording: bool,
}

/// Copie téléchargée d'un fond : `fonds/<numéro du fond>.mp4` dans le dossier du launcher.
fn saved_wallpaper(project: &str) -> Option<PathBuf> {
    let id = Path::new(project).parent()?.file_name()?;
    eframe::storage_dir("Lanceur").map(|d| d.join("fonds").join(id).with_extension("mp4"))
}

fn copy_with_progress(from: &Path, to: &Path, pct: &AtomicU32) -> std::io::Result<()> {
    use std::io::{Read, Write};
    let total = std::fs::metadata(from)?.len().max(1);
    let (mut src, mut dst) = (std::fs::File::open(from)?, std::fs::File::create(to)?);
    let (mut buf, mut done) = (vec![0u8; 1 << 20], 0u64);
    loop {
        let n = src.read(&mut buf)?;
        if n == 0 {
            return dst.flush();
        }
        dst.write_all(&buf[..n])?;
        done += n as u64;
        pct.store((done * 100 / total) as u32, Relaxed);
    }
}

fn still_path() -> Option<PathBuf> {
    eframe::storage_dir("Lanceur").map(|d| d.join("fond_wallpaper_engine.jpg"))
}

/// Thème mémorisé, par son nom (stable si l'ordre des thèmes change) ; Nuit si absent ou inconnu.
fn saved_theme(name: Option<String>) -> usize {
    name.and_then(|n| THEMES.iter().position(|t| t.name == n)).unwrap_or(0)
}

impl eframe::App for App {
    /// Appelé par eframe à la fermeture et toutes les 30 s. eframe garde aussi la taille et la position de la fenêtre.
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        // eframe relit sa propre clé « window » au démarrage même sans `persist_window` : on la vide,
        // sinon l'écran de démarrage s'ouvrirait à la taille de l'ancienne fenêtre.
        storage.set_string("window", String::new());
        if let Some((r, max)) = self.window {
            storage.set_string(KEY_WINDOW, format!("{},{},{},{},{max}", r.min.x, r.min.y, r.width(), r.height()));
        }
        storage.set_string(KEY_THEME, THEMES[self.theme].name.to_string());
        storage.set_string(KEY_ANIMATIONS, self.animations.to_string());
        storage.set_string(KEY_DESKTOP, self.we_bg.to_string());
        storage.set_string(KEY_WE_CURRENT, self.we_current.clone());
        storage.set_string(KEY_WE_MUTE, self.we_mute.to_string());
        storage.set_string(KEY_WE_STILL, self.we_still_for.clone());
        storage.set_string(KEY_MANUAL, serde_json::to_string(&self.manual).unwrap_or_default());
    }

    /// Fenêtre transparente : là où l'app ne peint rien, on voit la fenêtre de fond de Wallpaper Engine.
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.we_bg = false;
        self.sync_we(0.0); // le fond s'en va avec le launcher
        #[cfg(windows)]
        if self.we_mute_sent {
            let _ = audio::set_mute(false); // ici directement : le fil du son s'arrête avec l'app
        }
    }

    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        let now = ctx.input(|i| i.time);
        if let Some((games, we)) = self.scanning.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.games = games;
            self.we = we;
            self.scanning = None;
            self.selected = 0;
            self.selected_at = now;
            self.shown_at = now;
            self.load_art(ctx);
        }
        let found: Vec<String> = self.art_found.as_ref().map(|rx| rx.try_iter().collect()).unwrap_or_default();
        for name in found {
            self.reload_art(&name);
        }
        if let Some(done) = self.updating_all.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.updating_all = None;
            self.error = done.err();
        }
        if let Some(procs) = self.procs.try_iter().last() {
            self.running = procs;
        }
        // Le jeu lancé est apparu : il n'est plus « en lancement ».
        if let Some(g) = self.starting.as_ref().and_then(|(n, _)| self.games.iter().find(|g| g.name == *n)) {
            if self.run_state(g, now) != Run::Starting {
                self.starting = None;
            }
        }
        if let Some(fresh) = self.statuses.try_iter().last() {
            for g in self.games.iter_mut().filter(|g| g.store == Store::Steam) {
                if let Some((_, s)) = fresh.iter().find(|(n, _)| *n == g.name) {
                    g.status = s.clone();
                }
            }
        }
        if let Some((_, rx)) = &self.loader {
            for d in rx.try_iter() {
                let tex = ctx.load_texture(format!("art-{}-{:?}", d.idx, d.kind), d.img, TextureOptions::LINEAR);
                let slots = match d.kind {
                    Kind::Cover => &mut self.covers,
                    Kind::Hero => &mut self.heroes,
                    Kind::WeThumb => &mut self.we_thumbs,
                };
                if let Some(slot) = slots.get_mut(d.idx) {
                    *slot = Some((tex, now));
                }
            }
        }
        for (i, preview, img) in self.wall_jobs.1.try_iter() {
            let tex = ctx.load_texture(format!("fond-{i}-{preview}"), img, TextureOptions::LINEAR);
            let slots = if preview { &mut self.previews } else { &mut self.walls };
            slots[i] = Some((tex, now));
        }
        if self.applied_theme != Some(self.theme) {
            apply_theme(ctx, &THEMES[self.theme], &self.fonts);
            self.applied_theme = Some(self.theme);
            self.request_wall(self.theme);
        }
        let th = &THEMES[self.theme];
        let anim = self.animations;
        if self.boot.is_some() {
            self.splash(ctx, now);
            return;
        }
        // Retenue pour le prochain démarrage (pas pendant qu'elle est réduite).
        let vp = ctx.input(|i| (i.viewport().outer_rect, i.viewport().inner_rect, i.viewport().maximized, i.viewport().minimized));
        if let (Some(outer), Some(inner), max, Some(false) | None) = vp {
            let max = max == Some(true);
            let rect = if max { self.window.map_or(Rect::from_min_size(outer.min, inner.size()), |w| w.0) } else { Rect::from_min_size(outer.min, inner.size()) };
            self.window = Some((rect, max));
        }

        // Derrière tout : couleur du thème, fond d'écran en fondu, puis le voile qui garde le texte lisible.
        // En mode Wallpaper Engine, seul un voile plus léger est peint : le fond animé reste visible à travers.
        // Tant que sa fenêtre n'est pas prête, le fond du thème la remplace.
        let screen = ctx.screen_rect();
        let back = ctx.layer_painter(egui::LayerId::background());
        let we_shown = self.we_open.is_some() && follow_we_window(frame);
        if self.we_bg {
            ctx.request_repaint_after(std::time::Duration::from_millis(100)); // suivre le launcher même sans animations
        }
        #[cfg(windows)]
        self.play_we(ctx);
        self.save_we(we_shown, now);
        if we_shown {
            self.capture_we(ctx, now);
        } else if self.we_open.is_some() && now > self.we_retry_at {
            self.we_open = None; // fenêtre de fond disparue (Wallpaper Engine fermé) : à rouvrir dès son retour
        }
        let still = self.we_still.as_ref().filter(|_| self.we_bg && self.we_still_for == self.we_current);
        let light_veil = th.veil.map(|c| c.gamma_multiply(0.75));
        if let Some(tex) = self.we_frame.as_ref().filter(|_| self.we_bg) {
            // Fond téléchargé, joué par le launcher lui-même.
            back.image(tex.id(), screen, cover_uv(tex.size_vec2(), screen.size()), Color32::WHITE);
            gradient(&back, screen, light_veil);
        } else if we_shown {
            gradient(&back, screen, light_veil);
        } else if let Some(tex) = still {
            // Wallpaper Engine fermé : le même fond, figé.
            back.image(tex.id(), screen, cover_uv(tex.size_vec2(), screen.size()), Color32::WHITE);
            gradient(&back, screen, light_veil);
        } else {
            back.rect_filled(screen, CornerRadius::ZERO, th.bg);
            let wall = &self.walls[self.theme];
            if let Some((tex, _)) = wall {
                let tint = Color32::WHITE.gamma_multiply(art_alpha(wall, now, anim));
                back.image(tex.id(), screen, cover_uv(tex.size_vec2(), screen.size()), tint);
            }
            gradient(&back, screen, th.veil);
        }

        egui::TopBottomPanel::top("barre")
            .frame(egui::Frame::new().fill(th.panel).inner_margin(egui::Margin { left: 20, right: 4, top: 4, bottom: 12 }))
            .show(ctx, |ui| {
                // La barre remplace celle de Windows : glisser déplace la fenêtre, double-clic l'agrandit.
                // Enregistrée avant les boutons, qui passent donc devant elle pour les clics.
                let bar = ui.interact(ui.max_rect(), ui.id().with("barre_fenetre"), Sense::click_and_drag());
                let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                if bar.drag_started() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                if bar.double_clicked() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                }
                // À gauche la recherche, à droite les boutons de fenêtre, tout en haut.
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.add_space(4.0);
                        ui.add(
                            egui::TextEdit::singleline(&mut self.query)
                                .hint_text("Rechercher dans la bibliothèque…")
                                .desired_width(360.0)
                                .margin(vec2(10.0, 8.0)),
                        );
                    });
                    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        if window_button(ui, WinButton::Close, "Fermer").clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        let (kind, name) = if maximized { (WinButton::Restore, "Restaurer") } else { (WinButton::Maximize, "Agrandir") };
                        if window_button(ui, kind, name).clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                        }
                        if window_button(ui, WinButton::Minimize, "Réduire").clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                        }
                    });
                });
            });

        // Paramètres et Actualiser flottent en bas à gauche, par-dessus la liste.
        let tools = egui::Area::new(egui::Id::new("outils")).anchor(Align2::LEFT_BOTTOM, vec2(16.0, -16.0)).show(ctx, |ui| {
            ui.horizontal(|ui| {
                if icon_button(ui, "⚙", "Paramètres", true, anim).clicked() {
                    self.settings = !self.settings;
                }
                if icon_button(ui, "⟳", "Actualiser", self.scanning.is_none(), anim).clicked() {
                    self.start_scan(ctx);
                }
            });
        });

        let settings_was_open = self.settings;
        let we_ready = self.we_local().is_some();
        let settings = egui::Window::new("Paramètres")
            .open(&mut self.settings)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::LEFT_BOTTOM, vec2(16.0, -66.0))
            // Tient dans la fenêtre même petite : au-delà, le contenu défile (la liste Wallpaper Engine est longue).
            .max_height(screen.height() - 160.0)
            .vscroll(true)
            .show(ctx, |ui| {
                ui.label(RichText::new("Thème").strong());
                egui::Grid::new("themes").spacing(vec2(10.0, 10.0)).show(ui, |ui| {
                    for (i, t) in THEMES.iter().enumerate() {
                        let tile = theme_tile(ui, t, &self.previews[i], family(&self.fonts, t), i == self.theme, th, now, anim);
                        if tile.clicked() {
                            self.theme = i;
                        }
                        if i % 3 == 2 {
                            ui.end_row();
                        }
                    }
                });
                ui.separator();
                ui.label(RichText::new("Fond d'écran").strong());
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.we_bg, false, "Celui du thème");
                    ui.add_enabled_ui(self.we.is_some(), |ui| {
                        ui.selectable_value(&mut self.we_bg, true, "Wallpaper Engine")
                            .on_disabled_hover_text("Wallpaper Engine introuvable dans tes bibliothèques Steam");
                    });
                });
                if let (true, Some(we)) = (self.we_bg, &self.we) {
                    let status = match &self.we_saving {
                        Some(s) if s.recording => Some(format!("Enregistrement du fond… {} %", s.pct.load(Relaxed))),
                        Some(s) => Some(format!("Téléchargement du fond… {} %", s.pct.load(Relaxed))),
                        None if we_ready => Some("Fond téléchargé : il s'anime même sans Wallpaper Engine.".to_string()),
                        None if !we_running() => Some("Wallpaper Engine est fermé : ce fond reste figé tant qu'il n'est pas téléchargé.".to_string()),
                        None => None,
                    };
                    if let Some(status) = status {
                        ui.label(RichText::new(status).small().color(th.muted));
                    }

                    ui.checkbox(&mut self.we_mute, "Couper le son des fonds")
                        .on_hover_text("Coupe Wallpaper Engine dans le mélangeur de volume de Windows, donc aussi le fond du bureau, tant que le launcher est ouvert");
                    ui.checkbox(&mut self.show_adult, "Afficher les fonds pour adultes");
                    let mut chosen = None;
                    egui::Grid::new("fonds_we").spacing(vec2(10.0, 10.0)).show(ui, |ui| {
                        let shown = we.wallpapers.iter().enumerate().filter(|(_, w)| self.show_adult || !w.adult);
                        for (k, (i, w)) in shown.enumerate() {
                            let thumb = self.we_thumbs.get(i).unwrap_or(&None);
                            let tile = we_tile(ui, w, thumb, w.project.to_string_lossy() == self.we_current, th, now, anim);
                            // Aperçu chargé seulement quand la vignette apparaît à l'écran.
                            if ui.is_rect_visible(tile.rect) && self.we_asked.get(i) == Some(&false) {
                                self.we_asked[i] = true;
                                if let (Some((tx, _)), Some(path)) = (&self.loader, w.preview.clone()) {
                                    let _ = tx.send(Job { idx: i, kind: Kind::WeThumb, path });
                                }
                            }
                            if tile.clicked() {
                                chosen = Some(w);
                            }
                            if k % 4 == 3 {
                                ui.end_row();
                            }
                        }
                    });
                    if let Some(w) = chosen {
                        self.we_current = w.project.to_string_lossy().into_owned();
                    }
                }
                ui.separator();
                ui.checkbox(&mut self.animations, "Animations");
                ui.add_space(6.0);
                ui.label(
                    RichText::new("Un jeu manque ? Glisse son raccourci ou son .exe sur le launcher (clic droit sur sa carte pour le retirer). Pas d'image ? Sélectionne le jeu et glisse une image .jpg ou .png dessus.")
                        .small()
                        .color(th.muted),
                );
            });
        // Un clic en dehors ferme Paramètres (sauf sur ⚙ et ⟳, qui ont leur propre rôle).
        if let Some(win) = settings.filter(|_| settings_was_open) {
            let outside = ctx.input(|i| {
                i.pointer.any_pressed()
                    && i.pointer.interact_pos().is_some_and(|p| !win.response.rect.contains(p) && !tools.response.rect.contains(p))
            });
            if outside {
                self.settings = false;
            }
        }
        self.sync_we(now);

        egui::CentralPanel::default()
            .frame(egui::Frame::new().inner_margin(28))
            .show(ctx, |ui| {
                let top = ui.max_rect();
                let mut select = None;
                let mut play = None;
                let mut remove = None;
                let has_hero = self.selected < self.games.len();
                // Rien de la liste ne s'affiche au-dessus du haut de la bannière ni dans ses coins du haut :
                // le fond d'écran y reste visible. Les coins du bas laissent voir les jaquettes passer dessous.
                let clip = ui.clip_rect();
                if has_hero {
                    ui.set_clip_rect(Rect::from_min_max(pos2(clip.left(), top.top() + th.radius as f32 + 4.0), clip.max));
                }
                // La bannière est dessinée PAR-DESSUS la zone qui défile, après elle : la liste garde
                // une hauteur fixe (pas d'à-coups) et un espace vide en tête tient la place de la bannière dépliée.
                let scroll = egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 20.0;
                    let visible = self.visible();
                    if has_hero {
                        ui.add_space(HERO_MAX + 20.0);
                    }

                    if self.scanning.is_some() || self.error.is_some() {
                        status_strip(ui, self, th, now);
                    }

                    let total = self.games.len();
                    let counts: Vec<(Store, usize)> =
                        Store::ALL.iter().map(|&s| (s, self.games.iter().filter(|g| g.store == s).count())).collect();
                    ui.horizontal_wrapped(|ui| {
                        let mut tab = |ui: &mut egui::Ui, f: Option<Store>, label: String| {
                            let on = self.filter == f;
                            let (bg, fg, border) = if on { (th.accent, th.on_accent, th.accent) } else { (Color32::TRANSPARENT, th.muted, th.line) };
                            let b = egui::Button::new(RichText::new(label).color(fg))
                                .fill(bg)
                                .stroke(Stroke::new(1.0_f32, border))
                                .corner_radius(CornerRadius::same((th.radius + 6).min(18)))
                                .min_size(vec2(0.0, 34.0));
                            if ui.add(b).clicked() && !on {
                                self.filter = f;
                                self.shown_at = now;
                            }
                        };
                        tab(ui, None, format!("Tous ({total})"));
                        for &(s, n) in &counts {
                            tab(ui, Some(s), format!("{} ({n})", s.name()));
                        }
                        let pending = self.games.iter().filter(|g| matches!(g.status, Status::UpdateNeeded(_) | Status::UpdatePaused)).count();
                        if pending > 0 {
                            let busy = self.updating_all.is_some();
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let text = if busy { "Steam redémarre…".to_string() } else { format!("⬇  Tout mettre à jour ({pending})") };
                                let b = egui::Button::new(RichText::new(text).color(th.on_accent))
                                    .fill(th.accent)
                                    .corner_radius(CornerRadius::same((th.radius + 6).min(18)))
                                    .min_size(vec2(0.0, 34.0));
                                let tip = "Redémarre Steam en arrière-plan (sans fenêtre) et règle ces jeux sur « Télécharger les mises à jour immédiatement »";
                                if ui.add_enabled(!busy, b).on_hover_text(tip).clicked() {
                                    // Fermer Steam fermerait le jeu Steam en cours.
                                    let playing = self.games.iter().find(|g| {
                                        g.store == Store::Steam && g.dir.as_deref().is_some_and(|d| !scan::game_pids(d, &self.running).is_empty())
                                    });
                                    if let Some(g) = playing {
                                        self.error = Some(format!("Ferme d'abord {} : Steam doit redémarrer pour lancer les mises à jour.", g.name));
                                    } else {
                                        let (tx, rx) = mpsc::channel();
                                        let ctx = ui.ctx().clone();
                                        std::thread::spawn(move || {
                                            let _ = tx.send(scan::steam_update_all());
                                            ctx.request_repaint();
                                        });
                                        self.updating_all = Some(rx);
                                        self.error = None;
                                    }
                                }
                            });
                        }
                    });

                    if visible.is_empty() && self.scanning.is_none() {
                        ui.add_space(30.0);
                        ui.vertical_centered(|ui| {
                            ui.label(RichText::new("Aucun jeu ne correspond.").color(th.muted));
                        });
                    }

                    let gap = 16.0;
                    let w = ui.available_width();
                    let cols = ((w + gap) / (190.0 + gap)).floor().max(1.0) as usize;
                    let cw = (w - gap * (cols - 1) as f32) / cols as f32;
                    let size = vec2(cw, cw * COVER_RATIO + 36.0);
                    let mut animating = false;
                    for (row_i, row) in visible.chunks(cols).enumerate() {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = gap;
                            for (j, &gi) in row.iter().enumerate() {
                                let delay = (row_i * cols + j) as f64 * 0.05;
                                let appear = if anim { ease_out((now - self.shown_at - delay) / 0.35) } else { 1.0 };
                                animating |= appear < 1.0;
                                let art = self.covers.get(gi).unwrap_or(&None);
                                let resp = card(ui, &self.games[gi], art, gi == self.selected, size, th, appear, anim, now);
                                if resp.double_clicked() {
                                    play = Some(gi);
                                } else if resp.clicked() {
                                    select = Some(gi);
                                }
                                // Un jeu ajouté à la main se retire d'un clic droit.
                                if let scan::Launch::Open(path) = &self.games[gi].launch {
                                    resp.context_menu(|ui| {
                                        if ui.button("Retirer de la bibliothèque").clicked() {
                                            remove = Some(path.clone());
                                            ui.close_menu();
                                        }
                                    });
                                }
                            }
                        });
                    }
                    if animating {
                        ui.ctx().request_repaint();
                    }
                    ui.add_space(40.0); // la dernière rangée peut remonter au-dessus de ⚙ et ⟳
                });

                ui.set_clip_rect(clip);

                if let Some(g) = self.games.get(self.selected) {
                    // 0 = dépliée, 1 = repliée : suit exactement le défilement.
                    let t = (scroll.state.offset.y / (HERO_MAX - HERO_MIN)).clamp(0.0, 1.0);
                    let rect = Rect::from_min_size(top.min, vec2(top.width(), HERO_MAX + (HERO_MIN - HERO_MAX) * t));
                    let appear = if anim { ease_out((now - self.selected_at) / 0.4) } else { 1.0 };
                    let art = self.heroes.get(self.selected).unwrap_or(&None);
                    let run = self.run_state(g, now);
                    if run == Run::Starting {
                        ui.ctx().request_repaint_after(std::time::Duration::from_millis(500)); // fin de l'attente
                    }
                    if hero(ui, rect, t, g, art, th, anim, now, appear, run) {
                        play = Some(self.selected);
                    }
                }

                if let Some(i) = select.filter(|&i| i != self.selected) {
                    self.selected = i;
                    self.selected_at = now;
                    self.request_hero(i);
                }
                if let Some(i) = play {
                    self.play(i, now);
                }
                if let Some(path) = remove {
                    self.manual.retain(|p| *p != path);
                    self.start_scan(ui.ctx());
                }
            });

        resize_edges(ctx); // en dernier : son curseur passe devant celui des widgets
        self.drop_games(ctx, th);

        // Le bouton qui pulse est lent : 30 images/s lui suffisent. Redessiner à chaque rafraîchissement
        // de l'écran (144 Hz) occupait un cœur entier. Souris, défilement et vidéo redessinent à leur rythme.
        // Sans animations, egui ne redessine que sur événement (0 % CPU au repos).
        // Un fond vidéo redessine déjà à ~30 images/s : inutile d'ajouter un second rythme décalé.
        if anim && !self.games.is_empty() && self.we_frame.is_none() {
            ctx.request_repaint_after(std::time::Duration::from_millis(33));
        }
    }
}

/// Bouton icône seule : le nom s'affiche au survol et reste lu par les lecteurs d'écran.
/// Avec `spin`, l'icône fait un tour complet à chaque clic.
fn icon_button(ui: &mut egui::Ui, icon: &str, name: &str, enabled: bool, spin: bool) -> Response {
    let btn = egui::Button::new("").min_size(vec2(36.0, 36.0));
    let resp = ui.add_enabled(enabled, btn).on_hover_text(name).on_disabled_hover_text(name);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, name));

    let now = ui.input(|i| i.time);
    let key = resp.id.with("tour");
    if spin && resp.clicked() {
        ui.ctx().data_mut(|d| d.insert_temp(key, now));
    }
    let started = ui.ctx().data(|d| d.get_temp::<f64>(key));
    let turn = started.map_or(1.0, |at| ease_out((now - at) / 0.6));
    if turn < 1.0 {
        ui.ctx().request_repaint();
    }
    // L'icône est dessinée à part pour pouvoir la faire tourner autour du centre du bouton.
    let angle = turn * TAU;
    let color = ui.visuals().text_color().gamma_multiply(if enabled { 1.0 } else { 0.4 });
    let galley = ui.painter().layout_no_wrap(icon.to_string(), FontId::proportional(18.0), color);
    let pos = resp.rect.center() - egui::emath::Rot2::from_angle(angle) * (galley.size() / 2.0);
    ui.painter().add(egui::epaint::TextShape::new(pos, galley, color).with_angle(angle));
    resp
}

#[derive(PartialEq)]
enum WinButton {
    Minimize,
    Maximize,
    Restore,
    Close,
}

/// Bouton de fenêtre discret, façon Windows : pas de fond (sauf au survol), symbole fin d'1 px.
fn window_button(ui: &mut egui::Ui, kind: WinButton, name: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(40.0, 28.0), Sense::click());
    let resp = resp.on_hover_text(name);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
    let close = kind == WinButton::Close;
    let hover_fill = if close { rgb(0xE81123) } else { ui.visuals().widgets.hovered.weak_bg_fill };
    let color = if close && resp.hovered() { Color32::WHITE } else { ui.visuals().text_color() };
    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(rect, CornerRadius::same(4), hover_fill);
    }
    let (c, r, s) = (rect.center(), 5.0, Stroke::new(1.0_f32, color));
    match kind {
        WinButton::Minimize => {
            p.line_segment([c + vec2(-r, 0.0), c + vec2(r, 0.0)], s);
        }
        WinButton::Maximize => {
            p.rect_stroke(Rect::from_center_size(c, vec2(2.0 * r, 2.0 * r)), CornerRadius::ZERO, s, StrokeKind::Inside);
        }
        WinButton::Restore => {
            let front = Rect::from_center_size(c + vec2(-1.5, 1.5), vec2(7.0, 7.0));
            p.rect_stroke(front, CornerRadius::ZERO, s, StrokeKind::Inside);
            p.line(vec![front.left_top() + vec2(3.0, -3.0), front.right_top() + vec2(3.0, -3.0), front.right_bottom() + vec2(3.0, -3.0)], s);
        }
        WinButton::Close => {
            p.line_segment([c + vec2(-r, -r), c + vec2(r, r)], s);
            p.line_segment([c + vec2(-r, r), c + vec2(r, -r)], s);
        }
    }
    resp
}

/// Sans barre de titre Windows, les bords de la fenêtre servent à la redimensionner.
fn resize_edges(ctx: &egui::Context) {
    use egui::{CursorIcon as C, ResizeDirection as D};
    if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
        return;
    }
    let Some(p) = ctx.input(|i| i.pointer.hover_pos()) else { return };
    let r = ctx.screen_rect();
    let m = 6.0;
    let (l, rt, t, b) = (p.x < r.left() + m, p.x > r.right() - m, p.y < r.top() + m, p.y > r.bottom() - m);
    let (dir, cursor) = match (l, rt, t, b) {
        (true, _, true, _) => (D::NorthWest, C::ResizeNwSe),
        (_, true, true, _) => (D::NorthEast, C::ResizeNeSw),
        (true, _, _, true) => (D::SouthWest, C::ResizeNeSw),
        (_, true, _, true) => (D::SouthEast, C::ResizeNwSe),
        (true, ..) => (D::West, C::ResizeHorizontal),
        (_, true, ..) => (D::East, C::ResizeHorizontal),
        (_, _, true, _) => (D::North, C::ResizeVertical),
        (.., true) => (D::South, C::ResizeVertical),
        _ => return,
    };
    ctx.set_cursor_icon(cursor);
    if ctx.input(|i| i.pointer.primary_pressed()) {
        ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(dir));
    }
}

const HERO_MAX: f32 = 280.0;
const HERO_MIN: f32 = 96.0;

/// Bannière du jeu sélectionné, dans `rect`. `t` va de 0 (dépliée) à 1 (bande compacte collée en haut).
/// Renvoie `true` si « Jouer » a été cliqué.
#[allow(clippy::too_many_arguments)]
fn hero(ui: &mut egui::Ui, rect: Rect, t: f32, g: &Game, art: &Art, th: &Theme, anim: bool, time: f64, appear: f32, run: Run) -> bool {
    // Prend les clics de toute la bannière : les cartes qui défilent dessous ne les reçoivent pas.
    ui.interact(rect, ui.id().with("banniere"), Sense::click());
    let lerp = |a: f32, b: f32| a + (b - a) * t;
    let radius = CornerRadius::same(lerp(th.radius as f32 + 4.0, th.radius as f32) as u8);
    if let Some(s) = shadow(th, 1.0) {
        ui.painter().add(s.as_shape(rect, radius));
    }
    let ctx = ui.ctx().clone();
    let (bg, glow, _) = palette(g);
    // Fondu de couleur quand on change de jeu : chaque canal glisse vers sa cible.
    let fade = |id: &str, v: u8| ctx.animate_value_with_time(egui::Id::new(id), v as f32, if anim { 0.45 } else { 0.0 }) as u8;
    let bg = Color32::from_rgb(fade("hero_r", bg.r()), fade("hero_g", bg.g()), fade("hero_b", bg.b()));

    let p = ui.painter_at(rect);
    p.rect_filled(rect, radius, bg);

    // L'image entre en fondu par-dessus la couleur ; assombrie pour que le titre reste lisible.
    let shown = art_alpha(art, time, anim).min(appear);
    if let Some((tex, _)) = art {
        let zoom = 0.03 * (1.0 - appear); // léger dézoom à l'arrivée
        paint_art(ui, tex, rect, radius, zoom, Color32::from_gray(140).gamma_multiply(shown));
    }

    let deco = (1.0 - shown) * (1.0 - t);
    if deco > 0.0 {
        let center = rect.right_center() + vec2(-190.0, 0.0);
        let spin = if anim { time as f32 * 0.25 } else { 0.0 };
        dashed_ring(&p, center, 120.0, 24, 0.12, spin, Stroke::new(2.0_f32, glow.gamma_multiply(deco)));
        dashed_ring(&p, center, 88.0, 8, 0.45, -spin * 1.6, Stroke::new(1.5_f32, glow.gamma_multiply(0.8 * deco)));
        p.circle_filled(center, 48.0, glow.gamma_multiply(0.85 * deco));
    }

    // Fin contour blanc : délimite nettement la bannière des jaquettes qui défilent dessous.
    p.rect_stroke(rect, radius, Stroke::new(1.0_f32, Color32::WHITE.gamma_multiply(0.55)), StrokeKind::Inside);

    // Dépliée : titre en haut, bouton en bas à gauche. Repliée : bouton à gauche, titre à sa droite, centrés.
    let white = Color32::WHITE.gamma_multiply(appear);
    let pad = lerp(36.0, 20.0);
    let slide = 10.0 * (1.0 - appear);
    // Une mise à jour à faire change le bouton : Steam la télécharge avant de lancer le jeu.
    let update = run == Run::Idle && matches!(g.status, Status::UpdateNeeded(_) | Status::UpdatePaused);
    let (text, base, fg) = match run {
        Run::Playing => ("Arrêter", Color32::from_rgb(0xE5, 0x48, 0x4D), Color32::WHITE),
        Run::Starting => ("Lancement…", Color32::from_gray(96), Color32::from_gray(215)),
        Run::Idle => (if update { "Mettre à jour" } else { "Jouer" }, th.accent, th.on_accent),
    };
    let label = p.layout_no_wrap(text.into(), FontId::proportional(16.0), fg);
    let (icon, gap) = (11.0, 10.0);
    let content = icon + gap + label.size().x;
    let btn_size = vec2(lerp(150.0, 130.0).max(content + 44.0), lerp(48.0, 44.0));
    let btn_y = lerp(rect.bottom() - 36.0 - 48.0, rect.center().y - btn_size.y / 2.0);
    let btn = Rect::from_min_size(pos2(rect.left() + pad, btn_y), btn_size);

    if t < 1.0 {
        let meta = [g.store.name().to_string(), size_label(g.size)].join("  ·  ");
        let meta_color = white.gamma_multiply(0.85 * (1.0 - t));
        let meta = p.text(rect.left_top() + vec2(pad, 36.0 + slide), Align2::LEFT_TOP, meta.trim_end_matches("  ·  "), FontId::proportional(13.0), meta_color);
        status_pill(&p, meta.right_top() + vec2(12.0, -3.0), &g.status, 1.0 - t);
    }
    // Le titre glisse à droite deux fois plus vite qu'il ne descend : il ne croise jamais le bouton.
    let tx = (t * 2.0).min(1.0);
    let title_x = rect.left() + pad + (btn.right() + 20.0 - rect.left() - pad) * tx;
    let wrap = (rect.width() * 0.55 + (rect.right() - pad - title_x - rect.width() * 0.55) * tx).max(80.0);
    let title = p.layout(g.name.clone(), FontId::proportional(lerp(42.0, 22.0)), white, wrap);
    let title_y = lerp(rect.top() + 62.0, rect.center().y - title.size().y / 2.0) + slide;
    p.galley(pos2(title_x, title_y), title, white);
    let btn_r = th.radius * 3 / 4;
    if anim && run == Run::Idle {
        let s = ((time * 2.4).sin() * 0.5 + 0.5) as f32;
        p.rect_filled(btn.expand(2.0 + 4.0 * s), CornerRadius::same(btn_r + 2), th.accent.gamma_multiply(0.30 * s));
    }
    // Dessiné à la main : le glyphe ▶ vient d'une autre police que le texte et se décalait en hauteur.
    // Grisé pendant le lancement : un second clic lancerait le jeu deux fois.
    let sense = if run == Run::Starting { Sense::hover() } else { Sense::click() };
    let mut resp = ui.interact(btn, ui.id().with("jouer"), sense);
    if run != Run::Starting {
        resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    if run == Run::Playing {
        resp = resp.on_hover_text("Ferme le jeu");
    }
    let fill = match (resp.is_pointer_button_down_on(), resp.hovered() && run != Run::Starting) {
        (true, _) => base.gamma_multiply(0.85),
        (false, true) => base.lerp_to_gamma(Color32::WHITE, 0.12),
        _ => base,
    };
    p.rect_filled(btn, CornerRadius::same(btn_r), fill);
    // Icône + écart + texte, centrés ensemble. Le texte est centré sur l'encre de ses lettres, pas sur
    // sa boîte : selon la police, la boîte a beaucoup de vide au-dessus.
    let left = btn.center().x - content / 2.0;
    let cy = btn.center().y;
    let ink = label.rows[0].glyphs.iter().filter(|g| !g.uv_rect.is_nothing());
    let (top, bottom) = ink.fold((f32::MAX, f32::MIN), |(t, b), g| {
        let y = g.pos.y + g.uv_rect.offset.y;
        (t.min(y), b.max(y + g.uv_rect.size.y))
    });
    let h = icon / 2.0;
    match run {
        // Carré « stop ».
        Run::Playing => {
            p.rect_filled(Rect::from_center_size(pos2(left + h, cy), Vec2::splat(icon * 0.85)), CornerRadius::same(2), fg);
        }
        // Petit anneau qui tourne : ça charge.
        Run::Starting => {
            let a = time as f32 * 5.0;
            let arc: Vec<_> = (0..=12).map(|k| pos2(left + h, cy) + h * Vec2::angled(a + k as f32 * 0.38)).collect();
            p.line(arc, Stroke::new(1.8_f32, fg));
        }
        Run::Idle => {
            let shape = if update {
                // Flèche vers le bas posée sur un trait : « télécharger ».
                p.line_segment([pos2(left, cy + h), pos2(left + icon, cy + h)], Stroke::new(1.6_f32, fg));
                vec![pos2(left, cy - h * 0.6), pos2(left + icon, cy - h * 0.6), pos2(left + h, cy + h * 0.55)]
            } else {
                vec![pos2(left, cy - h), pos2(left + icon * 0.9, cy), pos2(left, cy + h)]
            };
            p.add(egui::Shape::convex_polygon(shape, fg, Stroke::NONE));
        }
    }
    p.galley(pos2(left + icon + gap, cy - (top + bottom) / 2.0), label, fg);
    resp.clicked()
}

fn dashed_ring(p: &egui::Painter, c: egui::Pos2, r: f32, dashes: usize, len: f32, phase: f32, stroke: Stroke) {
    for k in 0..dashes {
        let a0 = phase + k as f32 * TAU / dashes as f32;
        let pts: Vec<_> = (0..=6).map(|s| a0 + len * s as f32 / 6.0).map(|a| c + r * Vec2::angled(a)).collect();
        p.line(pts, stroke);
    }
}

fn status_strip(ui: &mut egui::Ui, app: &App, th: &Theme, time: f64) {
    egui::Frame::new()
        .fill(th.panel)
        .stroke(Stroke::new(1.0_f32, th.line))
        .corner_radius(th.radius)
        .inner_margin(egui::Margin::symmetric(18, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if app.scanning.is_some() {
                ui.label(RichText::new("Analyse automatique en cours… Steam · Epic · GOG · Battle.net").strong());
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
                let p = ui.painter();
                p.rect_filled(r, CornerRadius::same(3), th.raised);
                let x = (time * 0.9).rem_euclid(1.4) as f32 - 0.4;
                let bar = Rect::from_min_size(r.min + vec2(x * r.width(), 0.0), vec2(0.4 * r.width(), 6.0)).intersect(r);
                p.rect_filled(bar, CornerRadius::same(3), th.accent);
                ui.ctx().request_repaint();
            } else if let Some(e) = &app.error {
                ui.label(RichText::new(e).color(Color32::from_rgb(0xFF, 0x8A, 0x65)));
            }
        });
}

/// Hauteur / largeur des bannières Steam (460×215) : la jaquette s'affiche sans recadrage.
const COVER_RATIO: f32 = 215.0 / 460.0;

#[allow(clippy::too_many_arguments)]
fn card(ui: &mut egui::Ui, g: &Game, art: &Art, selected: bool, size: Vec2, th: &Theme, appear: f32, anim: bool, now: f64) -> Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let h = ui.ctx().animate_bool_with_time(resp.id.with("survol"), resp.hovered(), if anim { 0.15 } else { 0.0 });
    let r = rect.translate(vec2(0.0, -4.0 * h + 12.0 * (1.0 - appear)));
    let p = ui.painter();
    let (bg, glow, cx) = palette(g);
    let rr = CornerRadius::same(th.radius);

    // Ombre (ou halo néon) discrète au repos, plus marquée au survol.
    if let Some(s) = shadow(th, (0.35 + 0.65 * h) * appear) {
        p.add(s.as_shape(r, rr));
    }
    p.rect_filled(r, rr, th.panel.gamma_multiply(appear));

    let cover = Rect::from_min_size(r.min, vec2(r.width(), r.width() * COVER_RATIO));
    let top = CornerRadius { nw: th.radius, ne: th.radius, sw: 0, se: 0 };
    let shown = art_alpha(art, now, anim);
    // Tuile colorée tant que l'image n'est pas là (ou pour Epic), puis fondu enchaîné vers la vraie jaquette.
    if shown < 1.0 {
        let deco = appear * (1.0 - shown);
        p.rect_filled(cover, top, bg.gamma_multiply(appear));
        let shapes = p.with_clip_rect(cover);
        let c = cover.min + vec2(cover.width() * cx, cover.height() * 0.4);
        let rad = cover.height() * 0.26 * (1.0 + 0.1 * h);
        shapes.circle_filled(c, rad, glow.gamma_multiply(0.9 * deco));
        shapes.circle_stroke(c, rad * 1.5, Stroke::new(1.0_f32, glow.gamma_multiply(0.6 * deco)));
        // La bannière Steam contient déjà le titre : le nom écrit ne sert qu'en attendant.
        let white = Color32::WHITE.gamma_multiply(deco);
        let title = p.layout(g.name.clone(), FontId::proportional(16.0), white, cover.width() - 24.0);
        p.galley(cover.left_bottom() + vec2(12.0, -8.0 - title.size().y), title, white);
    }
    if let Some((tex, _)) = art {
        paint_art(ui, tex, cover, top, 0.04 * h, Color32::WHITE.gamma_multiply(shown * appear));
    }
    status_pill(p, cover.min + vec2(10.0, 10.0), &g.status, appear);

    let muted = th.muted.gamma_multiply(appear);
    p.text(r.left_bottom() + vec2(12.0, -10.0), Align2::LEFT_BOTTOM, g.store.name(), FontId::proportional(12.5), muted);
    p.text(r.right_bottom() + vec2(-12.0, -10.0), Align2::RIGHT_BOTTOM, size_label(g.size), FontId::proportional(12.5), muted);

    // À l'intérieur : la carte garde exactement la largeur de la bannière, sans dépasser à gauche.
    if selected {
        p.rect_stroke(r, rr, Stroke::new(2.0_f32, th.accent2), StrokeKind::Inside);
    } else if th.border {
        p.rect_stroke(r, rr, Stroke::new(1.0_f32, th.line.gamma_multiply(appear)), StrokeKind::Inside);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Aperçu d'un thème dans le sélecteur : son fond d'écran, sa palette, son nom dans sa police.
/// `cur` est le thème actif, qui colore le contour.
#[allow(clippy::too_many_arguments)]
fn theme_tile(ui: &mut egui::Ui, t: &Theme, preview: &Art, font: FontFamily, selected: bool, cur: &Theme, now: f64, anim: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(150.0, 104.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, selected, t.name));
    let h = ui.ctx().animate_bool_with_time(resp.id.with("survol"), resp.hovered(), if anim { 0.15 } else { 0.0 });
    let rect = rect.translate(vec2(0.0, -2.0 * h));
    let p = ui.painter();
    let r = CornerRadius::same(10);
    p.rect_filled(rect, r, t.bg);
    let img = Rect::from_min_size(rect.min, vec2(rect.width(), 70.0));
    if let Some((tex, _)) = preview {
        paint_art(ui, tex, img, CornerRadius { nw: 10, ne: 10, sw: 0, se: 0 }, 0.0, Color32::WHITE.gamma_multiply(art_alpha(preview, now, anim)));
    }
    for (k, c) in [t.bg, t.raised, t.accent, t.accent2, t.text].into_iter().enumerate() {
        let at = img.left_bottom() + vec2(14.0 + k as f32 * 16.0, -12.0);
        p.circle_filled(at, 6.0, c);
        p.circle_stroke(at, 6.0, Stroke::new(1.0_f32, Color32::from_white_alpha(170)));
    }
    p.text(pos2(rect.left() + 10.0, img.bottom() + 17.0), Align2::LEFT_CENTER, t.name, FontId::new(14.0, font), t.text);
    let stroke = if selected { Stroke::new(2.0_f32, cur.accent2) } else { Stroke::new(1.0_f32, cur.line.gamma_multiply(0.6 + 0.4 * h)) };
    p.rect_stroke(rect, r, stroke, StrokeKind::Inside);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Garde la fenêtre de fond de Wallpaper Engine sous le launcher ; `false` si elle n'est pas (encore) ouverte.
#[cfg(windows)]
fn follow_we_window(frame: &eframe::Frame) -> bool {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match frame.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(w)) => popout::follow(w.hwnd.get()),
        _ => false,
    }
}

#[cfg(not(windows))]
fn follow_we_window(_: &eframe::Frame) -> bool {
    false
}

#[cfg(windows)]
use popout::{capture as capture_we_window, we_running};

#[cfg(not(windows))]
fn we_running() -> bool {
    false
}

#[cfg(not(windows))]
fn capture_we_window() -> Option<(u32, u32, Vec<u8>)> {
    None
}

/// Vignette d'un fond Wallpaper Engine : son aperçu carré et son titre.
fn we_tile(ui: &mut egui::Ui, w: &scan::Wallpaper, thumb: &Art, selected: bool, th: &Theme, now: f64, anim: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(110.0, 132.0), Sense::click());
    let resp = resp.on_hover_text(&w.title);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, selected, &w.title));
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let h = ui.ctx().animate_bool_with_time(resp.id.with("survol"), resp.hovered(), if anim { 0.15 } else { 0.0 });
    let p = ui.painter();
    let r = CornerRadius::same(8);
    let img = Rect::from_min_size(rect.min, vec2(110.0, 110.0));
    p.rect_filled(img, r, th.raised);
    if let Some((tex, _)) = thumb {
        paint_art(ui, tex, img, r, 0.03 * h, Color32::WHITE.gamma_multiply(art_alpha(thumb, now, anim)));
    }
    let title = p.layout(w.title.clone(), FontId::proportional(11.5), th.text, 110.0);
    let title = if title.rows.len() > 1 {
        // Une seule ligne : le titre complet s'affiche au survol.
        let mut job = egui::text::LayoutJob::simple_singleline(w.title.clone(), FontId::proportional(11.5), th.text);
        job.wrap = egui::text::TextWrapping::truncate_at_width(110.0);
        ui.fonts(|f| f.layout_job(job))
    } else {
        title
    };
    p.galley(pos2(rect.left(), img.bottom() + 5.0), title, th.text);
    let stroke = if selected { Stroke::new(2.0_f32, th.accent2) } else { Stroke::new(1.0_f32, th.line.gamma_multiply(h)) };
    p.rect_stroke(img, r, stroke, StrokeKind::Inside);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Le logo, pour la fenêtre et la barre des tâches (l'exe a le sien, mis par build.rs).
fn logo() -> egui::IconData {
    let img = image::load_from_memory(include_bytes!("../assets/logo.png")).expect("logo.png").into_rgba8();
    egui::IconData { width: img.width(), height: img.height(), rgba: img.into_raw() }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("")
            .with_decorations(false) // pas de barre Windows : l'app dessine la sienne
            .with_transparent(true) // pour le mode Wallpaper Engine ; sinon l'app peint un fond opaque
            .with_icon(logo())
            // Démarre à la taille de l'écran de démarrage ; le launcher reprend ensuite sa taille habituelle,
            // qu'il retient lui-même (d'où `persist_window: false`).
            .with_inner_size(SPLASH)
            .with_resizable(true),
        centered: true,
        persist_window: false,
        ..Default::default()
    };
    eframe::run_native("Lanceur", options, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_theme_by_name() {
        assert_eq!(THEMES[saved_theme(Some("Océan".into()))].name, "Océan");
        assert_eq!(saved_theme(Some("Nuit".into())), 0); // ancien thème retiré
        assert_eq!(saved_theme(None), 0);
    }

    #[test]
    fn every_wallpaper_decodes() {
        for t in &THEMES {
            assert!(image::load_from_memory(t.wallpaper).is_ok(), "{}", t.name);
        }
    }

    #[test]
    fn rgba_premultiplies() {
        assert_eq!(rgba(0xFF8000, 128), Color32::from_rgba_premultiplied(128, 64, 0, 128));
    }

    #[test]
    fn cover_uv_crops_centered() {
        // Image 2× plus large que la zone : on garde la moitié centrale en largeur.
        let uv = cover_uv(vec2(400.0, 100.0), vec2(200.0, 100.0));
        assert_eq!((uv.min, uv.max), (pos2(0.25, 0.0), pos2(0.75, 1.0)));
        // Image plus haute : recadrage vertical.
        let uv = cover_uv(vec2(100.0, 200.0), vec2(100.0, 100.0));
        assert_eq!((uv.min, uv.max), (pos2(0.0, 0.25), pos2(1.0, 0.75)));
    }
}
