//! Vidéos des fonds téléchargés : lecture en boucle et enregistrement, avec Media Foundation
//! (intégré à Windows, décodage et encodage par la carte graphique quand elle sait le faire).

use eframe::egui::{self, Color32, ColorImage};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::core::{GUID, HSTRING, PROPVARIANT, Result};

fn startup() {
    // SAFETY : initialisations idempotentes, propres au fil appelant.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = MFStartup(MF_VERSION, MFSTARTUP_FULL);
    }
}

fn split(v: u64) -> (u32, u32) {
    ((v >> 32) as u32, v as u32)
}

fn pack(a: u32, b: u32) -> u64 {
    (a as u64) << 32 | b as u64
}

/// Une vidéo jouée en boucle sur son propre fil ; `frame` reçoit chaque nouvelle image. S'arrête quand on la lâche.
pub struct Player {
    pub frame: Arc<Mutex<Option<ColorImage>>>,
    stop: Arc<AtomicBool>,
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

/// Joue `path` en boucle, réduite à `max_w` pixels de large au plus.
pub fn play(path: PathBuf, max_w: u32, ctx: egui::Context) -> Player {
    let frame = Arc::new(Mutex::new(None));
    let stop = Arc::new(AtomicBool::new(false));
    let (f, s) = (frame.clone(), stop.clone());
    std::thread::spawn(move || {
        startup();
        let _ = run(&path, max_w, &f, &s, &ctx);
    });
    Player { frame, stop }
}

fn run(path: &Path, max_w: u32, frame: &Mutex<Option<ColorImage>>, stop: &AtomicBool, ctx: &egui::Context) -> Result<()> {
    let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
    // SAFETY : objets COM utilisés sur ce seul fil ; le tampon verrouillé n'est lu que dans sa longueur.
    unsafe {
        let mut attrs = None;
        MFCreateAttributes(&mut attrs, 1)?;
        let attrs = attrs.ok_or_else(windows::core::Error::empty)?;
        // Conversion en RGB et mise à l'échelle par Media Foundation.
        attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), &attrs)?;
        let (w0, h0) = split(reader.GetNativeMediaType(stream, 0)?.GetUINT64(&MF_MT_FRAME_SIZE)?);
        let out = MFCreateMediaType()?;
        out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        out.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
        if w0 > max_w {
            let h = (h0 as u64 * max_w as u64 / w0 as u64) as u32;
            out.SetUINT64(&MF_MT_FRAME_SIZE, pack(max_w & !1, h & !1))?;
        }
        if reader.SetCurrentMediaType(stream, None, &out).is_err() {
            out.DeleteItem(&MF_MT_FRAME_SIZE)?; // réduction refusée : taille d'origine
            reader.SetCurrentMediaType(stream, None, &out)?;
        }
        let cur = reader.GetCurrentMediaType(stream)?;
        let (w, h) = split(cur.GetUINT64(&MF_MT_FRAME_SIZE)?);
        let stride = cur.GetUINT32(&MF_MT_DEFAULT_STRIDE).map(|s| s as i32).unwrap_or(w as i32 * 4);

        let mut start = Instant::now();
        while !stop.load(Relaxed) {
            let (mut flags, mut ts, mut sample) = (0u32, 0i64, None);
            reader.ReadSample(stream, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut sample))?;
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(0i64))?;
                start = Instant::now();
                continue;
            }
            let Some(sample) = sample else { continue };
            let img = to_image(&sample, w, h, stride)?;
            // Chaque image attend son heure : la vidéo garde sa vitesse.
            let due = start + Duration::from_nanos(ts.max(0) as u64 * 100);
            if let Some(wait) = due.checked_duration_since(Instant::now()) {
                std::thread::sleep(wait);
            }
            *frame.lock().unwrap() = Some(img);
            ctx.request_repaint();
        }
    }
    Ok(())
}

/// Image BGRA de Media Foundation → image egui. Un pas négatif = lignes rangées de bas en haut.
unsafe fn to_image(sample: &IMFSample, w: u32, h: u32, stride: i32) -> Result<ColorImage> {
    // SAFETY : on ne lit que dans les `len` octets verrouillés.
    unsafe {
        let buf = sample.ConvertToContiguousBuffer()?;
        let (mut ptr, mut len) = (std::ptr::null_mut(), 0u32);
        buf.Lock(&mut ptr, None, Some(&mut len))?;
        let (w, h, step) = (w as usize, h as usize, stride.unsigned_abs() as usize);
        let mut pixels = vec![Color32::BLACK; w * h];
        for y in 0..h {
            let src_y = if stride < 0 { h - 1 - y } else { y };
            let off = src_y * step;
            if off + w * 4 > len as usize {
                break;
            }
            let src = std::slice::from_raw_parts(ptr.add(off), w * 4);
            for (d, s) in pixels[y * w..(y + 1) * w].iter_mut().zip(src.chunks_exact(4)) {
                *d = Color32::from_rgb(s[2], s[1], s[0]);
            }
        }
        buf.Unlock()?;
        Ok(ColorImage { size: [w, h], pixels })
    }
}

/// Enregistre `secs` secondes de ce que renvoie `grab` (images RGBA) dans `out`, en vidéo H.264.
/// `progress` : avancement en %. `stop` abandonne. Le fichier n'apparaît qu'une fois complet.
pub fn record(out: &Path, secs: f32, progress: &AtomicU32, stop: &AtomicBool, grab: impl Fn() -> Option<(u32, u32, Vec<u8>)>) -> Result<()> {
    startup();
    let Some((w0, h0, _)) = grab() else { return Err(windows::core::Error::empty()) };
    let (w, h) = (w0 & !1, h0 & !1); // H.264 veut des dimensions paires
    let part = out.with_extension("part.mp4");
    const FPS: u32 = 30;
    const FRAME: i64 = 10_000_000 / FPS as i64; // en centaines de nanosecondes
    // SAFETY : objets COM utilisés sur ce seul fil ; on n'écrit que dans les `w*h*4` octets du tampon créé pour ça.
    unsafe {
        let writer = MFCreateSinkWriterFromURL(&HSTRING::from(part.as_os_str()), None, None)?;
        let kind = |sub: &GUID| -> Result<IMFMediaType> {
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, sub)?;
            t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            t.SetUINT64(&MF_MT_FRAME_SIZE, pack(w, h))?;
            t.SetUINT64(&MF_MT_FRAME_RATE, pack(FPS, 1))?;
            t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
            Ok(t)
        };
        let encoded = kind(&MFVideoFormat_H264)?;
        // ~0,12 bit par pixel et par image : net pour un fond, quelques Mo pour 15 s.
        encoded.SetUINT32(&MF_MT_AVG_BITRATE, ((w * h * FPS) as f32 * 0.12) as u32)?;
        let stream = writer.AddStream(&encoded)?;
        let raw = kind(&MFVideoFormat_RGB32)?;
        raw.SetUINT32(&MF_MT_DEFAULT_STRIDE, w * 4)?; // lignes de haut en bas
        writer.SetInputMediaType(stream, &raw, None)?;
        writer.BeginWriting()?;

        let start = Instant::now();
        let mut n = 0u32;
        while start.elapsed().as_secs_f32() < secs {
            if stop.load(Relaxed) {
                drop(writer);
                let _ = std::fs::remove_file(&part);
                return Err(windows::core::Error::new(windows::core::HRESULT(-1), "annulé"));
            }
            let due = start + Duration::from_secs_f64(n as f64 / FPS as f64);
            if let Some(wait) = due.checked_duration_since(Instant::now()) {
                std::thread::sleep(wait);
            }
            let t = start.elapsed().as_nanos() as i64 / 100;
            n += 1;
            let Some((cw, ch, px)) = grab() else { continue };
            if cw < w || ch < h {
                continue; // fenêtre réduite entre-temps : image ignorée
            }
            let buf = MFCreateMemoryBuffer(w * h * 4)?;
            let mut ptr = std::ptr::null_mut();
            buf.Lock(&mut ptr, None, None)?;
            let dst = std::slice::from_raw_parts_mut(ptr, (w * h * 4) as usize);
            for y in 0..h as usize {
                let src = &px[y * cw as usize * 4..][..w as usize * 4];
                for (d, s) in dst[y * w as usize * 4..][..w as usize * 4].chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                    d.copy_from_slice(&[s[2], s[1], s[0], 255]); // RGBA → BGRA
                }
            }
            buf.Unlock()?;
            buf.SetCurrentLength(w * h * 4)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buf)?;
            sample.SetSampleTime(t)?;
            sample.SetSampleDuration(FRAME)?;
            writer.WriteSample(stream, &sample)?;
            progress.store((start.elapsed().as_secs_f32() / secs * 100.0) as u32, Relaxed);
        }
        writer.Finalize()?;
    }
    std::fs::rename(&part, out).map_err(|e| windows::core::Error::new(windows::core::HRESULT(-1), e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Filme 1 s d'images unies (rouges), puis la relit : la boucle complète, sans Wallpaper Engine.
    #[test]
    fn record_then_play() {
        let out = std::env::temp_dir().join(format!("lanceur-test-{}.mp4", std::process::id()));
        let (pct, stop) = (AtomicU32::new(0), AtomicBool::new(false));
        record(&out, 1.0, &pct, &stop, || Some((320, 180, [220u8, 30, 30, 255].repeat(320 * 180)))).unwrap();
        assert!(std::fs::metadata(&out).unwrap().len() > 0);
        let player = play(out.clone(), 1920, egui::Context::default());
        let start = Instant::now();
        let img = loop {
            if let Some(img) = player.frame.lock().unwrap().take() {
                break img;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "aucune image relue");
            std::thread::sleep(Duration::from_millis(20));
        };
        drop(player);
        let _ = std::fs::remove_file(&out);
        assert_eq!(img.size, [320, 180]);
        let c = img.pixels[180 / 2 * 320 + 160];
        assert!(c.r() > 180 && c.g() < 80 && c.b() < 80, "couleur relue : {c:?}");
    }

    /// Lit la vidéo `LANCEUR_VIDEO` pendant 3 s et compte les images (lancer avec --ignored).
    #[test]
    #[ignore]
    fn plays_real_video() {
        let path = PathBuf::from(std::env::var("LANCEUR_VIDEO").unwrap());
        let player = play(path, 1920, egui::Context::default());
        let (start, mut n, mut size) = (Instant::now(), 0, [0, 0]);
        while start.elapsed() < Duration::from_secs(3) {
            if let Some(img) = player.frame.lock().unwrap().take() {
                (n, size) = (n + 1, img.size);
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        println!("{n} images en 3 s, taille {size:?}");
        assert!(n > 30);
    }
}