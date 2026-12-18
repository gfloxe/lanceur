//! Coupe le son de Wallpaper Engine dans le mélangeur de volume de Windows.
//! Sa propre commande `-control mute` n'a aucun effet sur le son de ses fonds (vérifié au niveau des sessions audio).

use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::Duration;
use windows::Win32::Foundation::{BOOL, CloseHandle};
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, ISimpleAudioVolume,
    MMDeviceEnumerator, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows::core::{Interface, PWSTR};

/// Le processus `pid` fait-il partie de Wallpaper Engine (wallpaper64/32, et ses hôtes de fonds web) ?
fn is_wallpaper_engine(pid: u32) -> bool {
    let mut buf = [0u16; 512];
    let mut len = buf.len() as u32;
    // SAFETY : tampon et longueur valides ; le handle est refermé.
    let path = unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(h);
        if !ok {
            return false;
        }
        String::from_utf16_lossy(&buf[..len as usize])
    };
    let exe = path.rsplit('\\').next().unwrap_or_default().to_lowercase();
    exe.starts_with("wallpaper") || exe.starts_with("webwallpaper")
}

/// Coupe (ou remet) le son de toutes les sessions audio de Wallpaper Engine, sur toutes les sorties.
pub fn set_mute(on: bool) -> windows::core::Result<()> {
    // SAFETY : appels COM standard ; chaque interface est libérée à la fin de sa portée.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED); // déjà fait sur ce fil : sans conséquence
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let outputs = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for d in 0..outputs.GetCount()? {
            let manager: IAudioSessionManager2 = outputs.Item(d)?.Activate(CLSCTX_ALL, None)?;
            let sessions = manager.GetSessionEnumerator()?;
            for i in 0..sessions.GetCount()? {
                let session: IAudioSessionControl2 = sessions.GetSession(i)?.cast()?;
                if is_wallpaper_engine(session.GetProcessId().unwrap_or(0)) {
                    session.cast::<ISimpleAudioVolume>()?.SetMute(BOOL::from(on), std::ptr::null())?;
                }
            }
        }
    }
    Ok(())
}

/// Fil qui applique l'état voulu. Tant que le son doit être coupé, il le recoupe toutes les 3 s :
/// Wallpaper Engine ouvre une nouvelle session audio s'il redémarre.
pub fn spawn_muter() -> Sender<bool> {
    let (tx, rx) = mpsc::channel::<bool>();
    std::thread::spawn(move || {
        let mut muted = false;
        loop {
            match rx.recv_timeout(Duration::from_secs(3)) {
                Ok(on) => {
                    muted = on;
                    let _ = set_mute(on);
                }
                Err(RecvTimeoutError::Timeout) if muted => {
                    let _ = set_mute(true);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    });
    tx
}
