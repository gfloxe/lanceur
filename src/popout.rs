//! La fenêtre où Wallpaper Engine joue le fond du launcher, gardée exactement sous lui :
//! à travers la fenêtre transparente du launcher, on ne voit qu'elle, jamais le bureau ni d'autres fenêtres.

use std::ffi::c_void;

type Hwnd = *mut c_void;

#[repr(C)]
#[derive(Default, PartialEq)]
struct Rect {
    l: i32,
    t: i32,
    r: i32,
    b: i32,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn FindWindowW(class: *const u16, title: *const u16) -> Hwnd;
    fn IsIconic(h: Hwnd) -> i32;
    fn IsWindowVisible(h: Hwnd) -> i32;
    fn GetWindowRect(h: Hwnd, r: *mut Rect) -> i32;
    fn GetWindow(h: Hwnd, cmd: u32) -> Hwnd;
    fn SetWindowPos(h: Hwnd, after: Hwnd, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
    fn ShowWindow(h: Hwnd, cmd: i32) -> i32;
    fn GetWindowLongPtrW(h: Hwnd, index: i32) -> isize;
    fn SetWindowLongPtrW(h: Hwnd, index: i32, value: isize) -> isize;
    fn GetDC(h: Hwnd) -> Hwnd;
    fn ReleaseDC(h: Hwnd, dc: Hwnd) -> i32;
    fn PrintWindow(h: Hwnd, dc: Hwnd, flags: u32) -> i32;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateCompatibleDC(dc: Hwnd) -> Hwnd;
    fn CreateCompatibleBitmap(dc: Hwnd, w: i32, h: i32) -> Hwnd;
    fn SelectObject(dc: Hwnd, obj: Hwnd) -> Hwnd;
    fn DeleteObject(obj: Hwnd) -> i32;
    fn DeleteDC(dc: Hwnd) -> i32;
    fn GetDIBits(dc: Hwnd, bmp: Hwnd, start: u32, lines: u32, bits: *mut c_void, info: *mut BitmapInfo, usage: u32) -> i32;
}

#[repr(C)]
#[derive(Default)]
struct BitmapInfo {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bit_count: u16,
    compression: u32,
    size_image: u32,
    x_ppm: i32,
    y_ppm: i32,
    clr_used: u32,
    clr_important: u32,
    colors: [u32; 1],
}

const PW_RENDERFULLCONTENT: u32 = 2;

const GWL_EXSTYLE: i32 = -20;
const WS_EX_TOOLWINDOW: isize = 0x80;
const WS_EX_NOACTIVATE: isize = 0x0800_0000;
const GW_HWNDNEXT: u32 = 2;
const SW_HIDE: i32 = 0;
const SWP_NOACTIVATE: u32 = 0x10;
const SWP_SHOWWINDOW: u32 = 0x40;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn find_popout() -> Hwnd {
    let (class, title) = (wide("WPEOverlappedWallpaper"), wide(crate::scan::WE_WINDOW));
    // SAFETY : chaînes UTF-16 terminées par zéro, vivantes pendant l'appel.
    unsafe { FindWindowW(class.as_ptr(), title.as_ptr()) }
}

/// Wallpaper Engine tourne-t-il ? (sa fenêtre d'icône de notification existe tant qu'il est lancé)
pub fn we_running() -> bool {
    let class = wide("WPETrayWindow");
    // SAFETY : idem.
    unsafe { !FindWindowW(class.as_ptr(), std::ptr::null()).is_null() }
}

/// Photo de la fenêtre de fond telle qu'elle s'affiche : (largeur, hauteur, pixels RGBA).
/// `None` si elle est fermée, cachée, ou si l'image est noire (pas encore dessinée).
pub fn capture() -> Option<(u32, u32, Vec<u8>)> {
    let pop = find_popout();
    // SAFETY : chaque objet GDI créé ici est libéré avant de sortir ; la fenêtre peut disparaître, PrintWindow échoue alors.
    unsafe {
        if pop.is_null() || IsWindowVisible(pop) == 0 {
            return None;
        }
        let mut r = Rect::default();
        GetWindowRect(pop, &mut r);
        let (w, h) = (r.r - r.l, r.b - r.t);
        if w <= 0 || h <= 0 {
            return None;
        }
        let screen = GetDC(std::ptr::null_mut());
        let mem = CreateCompatibleDC(screen);
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(mem, bmp);
        let printed = PrintWindow(pop, mem, PW_RENDERFULLCONTENT) != 0;
        SelectObject(mem, old);
        let mut px = vec![0u8; (w * h * 4) as usize];
        // Hauteur négative : lignes de haut en bas, comme l'attend egui.
        let mut info = BitmapInfo { size: 40, width: w, height: -h, planes: 1, bit_count: 32, ..Default::default() };
        let read = GetDIBits(mem, bmp, 0, h as u32, px.as_mut_ptr().cast(), &mut info, 0) == h;
        DeleteObject(bmp);
        DeleteDC(mem);
        ReleaseDC(std::ptr::null_mut(), screen);
        if !(printed && read) {
            return None;
        }
        for p in px.chunks_exact_mut(4) {
            p.swap(0, 2); // BGRA → RGBA
            p[3] = 255;
        }
        let lit = px.chunks_exact(4).step_by(97).any(|p| p[0] as u32 + p[1] as u32 + p[2] as u32 > 60);
        lit.then_some((w as u32, h as u32, px))
    }
}

/// Garde la fenêtre de fond juste sous `ours`, à sa position et à sa taille ; la cache si le launcher est réduit.
/// Renvoie `false` si Wallpaper Engine ne l'a pas (encore) ouverte.
pub fn follow(ours: isize) -> bool {
    let ours = ours as Hwnd;
    let pop = find_popout();
    // SAFETY : appels Win32 sur des fenêtres qui peuvent disparaître à tout moment ; ils échouent alors sans effet.
    unsafe {
        if pop.is_null() {
            return false;
        }
        if IsIconic(ours) != 0 {
            ShowWindow(pop, SW_HIDE);
            return true;
        }
        // Ni bouton dans la barre des tâches, ni premier plan : ce n'est qu'un décor.
        let ex = GetWindowLongPtrW(pop, GWL_EXSTYLE);
        let want = ex | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        if ex != want {
            ShowWindow(pop, SW_HIDE); // la barre des tâches ne relit le style qu'au réaffichage
            SetWindowLongPtrW(pop, GWL_EXSTYLE, want);
        }
        let (mut r, mut p) = (Rect::default(), Rect::default());
        GetWindowRect(ours, &mut r);
        GetWindowRect(pop, &mut p);
        // Première fenêtre visible sous le launcher (les fenêtres cachées entre les deux ne comptent pas).
        let mut next = GetWindow(ours, GW_HWNDNEXT);
        while !next.is_null() && next != pop && IsWindowVisible(next) == 0 {
            next = GetWindow(next, GW_HWNDNEXT);
        }
        if r != p || next != pop || IsWindowVisible(pop) == 0 {
            SetWindowPos(pop, ours, r.l, r.t, r.r - r.l, r.b - r.t, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
    }
    true
}
