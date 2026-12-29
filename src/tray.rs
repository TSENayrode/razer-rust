//! Icône près de l'horloge (zone de notification Windows) et instance unique.
//!
//! - [`claim_or_wake`] : au démarrage, prend le « jeton » d'instance unique (événement Windows
//!   nommé). Si Razer-Rust tourne déjà (fenêtre ouverte ou repliée près de l'horloge), l'autre
//!   instance est réveillée pour réafficher sa fenêtre, et l'appelant s'arrête sans rien ouvrir.
//! - [`install`] : ajoute l'icône et démarre un petit thread qui gère ses clics (clic gauche =
//!   rouvrir, clic droit = menu « Ouvrir » / « Quitter ») et la recrée si l'explorateur redémarre.
//! - Le fil principal (voir `main.rs`) détruit toute l'interface quand la fenêtre est fermée :
//!   l'icône et le worker de fond continuent seuls. [`wait_signal`] / [`signal_value`] le
//!   réveillent sans consommer de processeur quand l'utilisateur veut rouvrir ou quitter.
//! - Pendant que la fenêtre existe, [`set_ctx`] lui donne le contexte graphique à réveiller ;
//!   [`take_show`] / [`take_quit`] transmettent les demandes de l'utilisateur, [`notify_background`]
//!   affiche une bulle d'explication et [`shutdown`] retire l'icône.
//!
//! Tout passe par `windows-sys`, sans dépendance supplémentaire.

use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Condvar, Mutex, mpsc};
use std::time::Duration;

use eframe::egui;

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WAIT_OBJECT_0,
    WAIT_TIMEOUT, WPARAM,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{CreateEventW, EVENT_MODIFY_STATE, OpenEventW, SetEvent};
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIIF_NOSOUND, NIIF_RESPECT_QUIET_TIME, NIIF_WARNING,
    NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetSystemMetrics, HICON, IDI_APPLICATION, IMAGE_ICON, LoadIconW, LoadImageW,
    MF_SEPARATOR, MF_STRING, MSG, MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, PostMessageW, PostQuitMessage,
    QS_ALLINPUT, RegisterClassExW, RegisterWindowMessageW, SM_CXSMICON, SM_CYSMICON, SM_SHUTTINGDOWN,
    SetForegroundWindow, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WNDCLASSEXW, WM_APP,
    WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NULL, WM_QUIT, WM_RBUTTONUP,
};

/// Événement nommé qui réveille l'instance déjà lancée quand on relance l'exécutable.
const SHOW_EVENT: &str = "Local\\RazerRust.Show";
/// Classe de la fenêtre (jamais affichée) qui reçoit les messages de l'icône.
const WINDOW_CLASS: &str = "RazerRustTray";
/// Identifiant de l'icône dans la zone de notification.
const TRAY_UID: u32 = 1;
/// Message envoyé par l'icône à la fenêtre cachée (lParam = événement souris).
const WM_TRAY: u32 = WM_APP + 1;
/// Commande du menu de l'icône (wParam = [`CMD_OPEN`] ou [`CMD_QUIT`]).
const WM_TRAY_CMD: u32 = WM_APP + 2;
const CMD_OPEN: usize = 1;
const CMD_QUIT: usize = 2;
/// Clic sur une bulle de notification (NIN_BALLOONUSERCLICK = WM_USER + 5).
const WM_USER_NOTIFY_CLICK: u32 = 0x0400 + 5;
/// Info-bulle de l'icône.
const TIP: &str = "Razer-Rust · cliquez pour rouvrir";
/// Nombre d'essais (× 120 ms) quand une autre instance semble en train de se fermer.
const CLAIM_ATTEMPTS: u32 = 6;

/// Contexte graphique de la fenêtre ouverte (None quand l'application n'est que dans la zone de
/// notification : l'interface n'existe plus, il n'y a plus rien à réveiller).
static CTX: Mutex<Option<egui::Context>> = Mutex::new(None);
/// Signal vers la boucle principale : compteur incrémenté à chaque demande d'afficher ou de
/// quitter, avec son verrou conditionnel pour réveiller l'attente sans la moindre boucle active.
static SIGNAL: (Mutex<u64>, Condvar) = (Mutex::new(0), Condvar::new());
/// Vrai une fois le thread de l'icône lancé (il vit ensuite jusqu'à la fermeture définitive).
static STARTED: AtomicBool = AtomicBool::new(false);
/// « Montre la fenêtre » demandé par l'icône ou par une relance de l'exécutable.
static SHOW: AtomicBool = AtomicBool::new(false);
/// « Quitte vraiment » demandé par le menu de l'icône.
static QUIT: AtomicBool = AtomicBool::new(false);
/// Fenêtre de l'icône tant que l'icône est réellement dans la zone de notification (0 sinon).
static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);
/// Icône chargée (ressource de l'exécutable, ou icône par défaut de secours).
static TRAY_ICON: AtomicIsize = AtomicIsize::new(0);
/// Vrai si l'icône nous appartient (chargée par `LoadImageW`) et doit être détruite à la fin.
static ICON_OWNED: AtomicBool = AtomicBool::new(false);
/// Message « TaskbarCreated » (redémarrage de l'explorateur Windows), 0 si indisponible.
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
/// Événement nommé de l'instance unique (réveillé quand on relance l'exécutable).
static WAKE_EVENT: AtomicIsize = AtomicIsize::new(0);

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Copie `s` dans un tableau de `NOTIFYICONDATAW` (tronquée si trop longue, toujours terminée par 0).
fn fill(buf: &mut [u16], s: &str) {
    buf.fill(0);
    let cap = buf.len().saturating_sub(1);
    for (slot, u) in buf.iter_mut().zip(s.encode_utf16().take(cap)) {
        *slot = u;
    }
}

/// Réveille la fenêtre si elle existe (appelé par le worker quand un événement arrive, et par
/// l'icône quand on veut rouvrir la fenêtre). Sans fenêtre ouverte, ne fait rien.
pub fn wake() {
    let ctx = CTX.lock().ok().and_then(|g| g.clone());
    if let Some(ctx) = ctx {
        ctx.request_repaint();
    }
}

/// Donne (ou retire, avec None) le contexte graphique de la fenêtre courante.
pub fn set_ctx(ctx: Option<egui::Context>) {
    if let Ok(mut g) = CTX.lock() {
        *g = ctx;
    }
}

/// Valeur actuelle du signal : à passer à `wait_signal` pour attendre le changement suivant.
pub fn signal_value() -> u64 {
    SIGNAL.0.lock().map(|g| *g).unwrap_or(0)
}

/// Attend (sans consommer de processeur) que le signal change ou que le délai expire ; renvoie
/// la nouvelle valeur du signal.
pub fn wait_signal(since: u64, timeout: Duration) -> u64 {
    let Ok(g) = SIGNAL.0.lock() else {
        std::thread::sleep(timeout);
        return since;
    };
    if *g != since {
        return *g;
    }
    match SIGNAL.1.wait_timeout(g, timeout) {
        Ok((g, _)) => *g,
        Err(p) => *p.into_inner().0,
    }
}

/// Préviens la boucle principale (et la fenêtre si elle existe) qu'une demande est en attente.
fn notify_main() {
    if let Ok(mut n) = SIGNAL.0.lock() {
        *n = n.wrapping_add(1);
    }
    SIGNAL.1.notify_all();
    wake();
}

fn request_show() {
    SHOW.store(true, Ordering::Release);
    notify_main();
}

fn handle_command(cmd: usize) {
    match cmd {
        CMD_OPEN => request_show(),
        CMD_QUIT => {
            QUIT.store(true, Ordering::Release);
            notify_main();
        }
        _ => {}
    }
}

fn tray_hwnd() -> HWND {
    TRAY_HWND.load(Ordering::Acquire) as HWND
}

// ---- API utilisée par le reste de l'application ----

/// Au démarrage de l'interface : prend le jeton d'instance unique.
///
/// - `true` : on est la seule instance, l'interface peut s'ouvrir (voir ensuite `install`).
/// - `false` : une autre instance tournait déjà et vient d'être réveillée pour montrer sa
///   fenêtre ; l'appelant doit s'arrêter sans rien ouvrir.
pub fn claim_or_wake() -> bool {
    let name = wide(SHOW_EVENT);
    for attempt in 0..CLAIM_ATTEMPTS {
        unsafe {
            let ev = CreateEventW(ptr::null(), 0, 0, name.as_ptr());
            if ev.is_null() {
                // Création impossible (très rare) : on continue sans instance unique.
                return true;
            }
            if GetLastError() != ERROR_ALREADY_EXISTS {
                WAKE_EVENT.store(ev as isize, Ordering::Release);
                return true;
            }
            // Une autre instance tourne : on la réveille pour qu'elle montre sa fenêtre.
            if attempt == 0 {
                let other = OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr());
                if !other.is_null() {
                    SetEvent(other);
                    CloseHandle(other);
                }
            }
            CloseHandle(ev);
        }
        // Si l'autre instance était justement en train de se fermer (icône « Quitter »), son
        // événement disparaît : on retente pour ne pas laisser l'utilisateur sans application.
        std::thread::sleep(Duration::from_millis(120));
    }
    false
}

/// Vrai si l'icône est réellement dans la zone de notification : la croix de la fenêtre peut
/// alors masquer l'application au lieu de la fermer.
pub fn available() -> bool {
    TRAY_HWND.load(Ordering::Acquire) != 0
}

/// Vrai pendant l'arrêt de Windows : on laisse alors l'application se fermer normalement.
pub fn system_shutting_down() -> bool {
    unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) != 0 }
}

/// Demande « rouvrir la fenêtre » (clic sur l'icône, ou relance de l'exécutable) ; consommée par l'interface.
pub fn take_show() -> bool {
    SHOW.swap(false, Ordering::AcqRel)
}

/// Demande « quitter pour de bon » (menu de l'icône) ; consommée par l'interface.
pub fn take_quit() -> bool {
    QUIT.swap(false, Ordering::AcqRel)
}

/// Installe l'icône près de l'horloge et démarre le thread qui gère ses clics et son menu.
/// À appeler après `claim_or_wake` (c'est lui qui fournit l'événement de réveil), une seule
/// fois : les appels suivants ne font rien. Le thread vit jusqu'à la fermeture définitive, même
/// quand la fenêtre est détruite. Attend (au plus 1,5 s) que l'icône soit en place pour que
/// `available` soit fiable dès la première image.
pub fn install() {
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    let event = WAKE_EVENT.load(Ordering::Acquire);
    let (ready_tx, ready_rx) = mpsc::channel::<()>();
    let spawned = std::thread::Builder::new()
        .name("razer-rust-tray".into())
        .spawn(move || tray_thread(event, ready_tx));
    match spawned {
        Ok(_) => {
            let _ = ready_rx.recv_timeout(Duration::from_millis(1500));
        }
        Err(_) => {
            STARTED.store(false, Ordering::Release);
        }
    }
}

/// Affiche une bulle d'information au-dessus de l'icône (sans son) : l'application continue en
/// arrière-plan, l'utilisateur sait comment la rouvrir ou la quitter.
pub fn notify_background() {
    let hwnd = tray_hwnd();
    if hwnd.is_null() {
        return;
    }
    unsafe {
        let mut nid = base_nid(hwnd);
        nid.uFlags = NIF_INFO;
        fill(&mut nid.szInfoTitle, "Razer-Rust continue en arrière-plan");
        fill(
            &mut nid.szInfo,
            "Réactif, Snap Tap et macros restent actifs. Cliquez sur l'icône près de l'horloge pour rouvrir, clic droit pour quitter.",
        );
        nid.dwInfoFlags = NIIF_INFO | NIIF_NOSOUND;
        Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

/// Affiche une notification Windows (bulle au-dessus de l'icône, avec le son discret du système)
/// pour prévenir de quelque chose d'important, par exemple une batterie faible, même quand la
/// fenêtre est repliée près de l'horloge. Un clic sur la bulle rouvre la fenêtre.
pub fn notify(title: &str, body: &str) {
    let hwnd = tray_hwnd();
    if hwnd.is_null() {
        return;
    }
    unsafe {
        let mut nid = base_nid(hwnd);
        nid.uFlags = NIF_INFO;
        fill(&mut nid.szInfoTitle, title);
        fill(&mut nid.szInfo, body);
        // NIIF_WARNING : icône d'avertissement ; NIIF_RESPECT_QUIET_TIME : pas de son en mode « Ne pas déranger ».
        nid.dwInfoFlags = NIIF_WARNING | NIIF_RESPECT_QUIET_TIME;
        Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

/// Retire l'icône et arrête le thread de la zone de notification (avant une fermeture réelle).
pub fn shutdown() {
    let hwnd = tray_hwnd();
    if hwnd.is_null() {
        return;
    }
    unsafe {
        PostMessageW(hwnd, WM_CLOSE, 0, 0);
    }
}

// ---- Thread de l'icône ----

fn base_nid(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_UID,
        ..Default::default()
    }
}

/// Icône de l'application (ressource n° 1 de l'exécutable, voir `build.rs`), à la taille de la
/// zone de notification ; à défaut, l'icône générique de Windows. Renvoie (icône, nous appartient).
unsafe fn load_icon(hinst: HINSTANCE) -> (HICON, bool) {
    unsafe {
        let cx = GetSystemMetrics(SM_CXSMICON);
        let cy = GetSystemMetrics(SM_CYSMICON);
        let icon = LoadImageW(hinst, 1 as _, IMAGE_ICON, cx, cy, 0);
        if !icon.is_null() {
            return (icon, true);
        }
        (LoadIconW(ptr::null_mut(), IDI_APPLICATION), false)
    }
}

/// Ajoute l'icône à la zone de notification ; en cas de succès, mémorise la fenêtre de l'icône.
unsafe fn add_icon(hwnd: HWND, icon: HICON) -> bool {
    unsafe {
        let mut nid = base_nid(hwnd);
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY;
        nid.hIcon = icon;
        fill(&mut nid.szTip, TIP);
        let ok = Shell_NotifyIconW(NIM_ADD, &nid) != 0;
        TRAY_HWND.store(if ok { hwnd as isize } else { 0 }, Ordering::Release);
        ok
    }
}

unsafe fn remove_icon(hwnd: HWND) {
    unsafe {
        let nid = base_nid(hwnd);
        Shell_NotifyIconW(NIM_DELETE, &nid);
        TRAY_HWND.store(0, Ordering::Release);
    }
}

/// Menu du clic droit : « Ouvrir Razer-Rust » / « Quitter Razer-Rust ».
unsafe fn open_menu(hwnd: HWND) {
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        let open = wide("Ouvrir Razer-Rust");
        let quit = wide("Quitter Razer-Rust");
        AppendMenuW(menu, MF_STRING, CMD_OPEN, open.as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
        AppendMenuW(menu, MF_STRING, CMD_QUIT, quit.as_ptr());
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        // Nécessaire pour que le menu se referme proprement quand on clique à côté.
        SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(menu, TPM_RIGHTBUTTON | TPM_RETURNCMD, pt.x, pt.y, 0, hwnd, ptr::null());
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
        if cmd != 0 {
            // TPM_RETURNCMD : la valeur de retour est l'identifiant de l'entrée choisie.
            handle_command(cmd as usize);
        }
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if msg != 0 && msg == TASKBAR_CREATED.load(Ordering::Acquire) {
            // L'explorateur Windows a redémarré : l'icône a disparu avec lui, on la remet.
            let icon = TRAY_ICON.load(Ordering::Acquire) as HICON;
            if !icon.is_null() {
                add_icon(hwnd, icon);
            }
            return 0;
        }
        match msg {
            WM_TRAY => {
                // Événements souris transmis par l'icône (lParam).
                let ev = lparam as u32;
                // NIN_BALLOONUSERCLICK (WM_USER + 5) : clic sur une notification (batterie faible…).
                if ev == WM_LBUTTONUP || ev == WM_LBUTTONDBLCLK || ev == WM_USER_NOTIFY_CLICK {
                    request_show();
                } else if ev == WM_RBUTTONUP || ev == WM_CONTEXTMENU {
                    open_menu(hwnd);
                }
                0
            }
            WM_TRAY_CMD => {
                handle_command(wparam);
                0
            }
            WM_CLOSE => {
                remove_icon(hwnd);
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

fn tray_thread(event_raw: isize, ready: mpsc::Sender<()>) {
    let event = event_raw as HANDLE;
    unsafe {
        let hinst = GetModuleHandleW(ptr::null());
        let class = wide(WINDOW_CLASS);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst,
            lpszClassName: class.as_ptr(),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        // Fenêtre de haut niveau jamais affichée : elle reçoit les messages de l'icône et le
        // signal « TaskbarCreated » (redémarrage de l'explorateur), contrairement à une
        // fenêtre de message (HWND_MESSAGE) qui ne reçoit pas les diffusions.
        // Titre distinct de la fenêtre principale (jamais affichée) : sert uniquement à
        // identifier la fenêtre de l'icône (outils de diagnostic, scripts de test).
        let title = wide("Razer-Rust Tray");
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            hinst,
            ptr::null(),
        );
        if hwnd.is_null() {
            let _ = ready.send(());
            return;
        }
        TASKBAR_CREATED.store(RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()), Ordering::Release);
        let (icon, owned) = load_icon(hinst);
        TRAY_ICON.store(icon as isize, Ordering::Release);
        ICON_OWNED.store(owned, Ordering::Release);
        // L'icône peut être refusée au tout début (explorateur en cours de démarrage) : on
        // réessaie toutes les 3 s tant qu'elle n'est pas en place.
        let mut registered = add_icon(hwnd, icon);
        let _ = ready.send(());

        let mut msg = MSG::default();
        loop {
            let timeout = if registered { u32::MAX } else { 3000 };
            let n = if event.is_null() {
                MsgWaitForMultipleObjects(0, ptr::null(), 0, timeout, QS_ALLINPUT)
            } else {
                MsgWaitForMultipleObjects(1, &event, 0, timeout, QS_ALLINPUT)
            };
            if !event.is_null() && n == WAIT_OBJECT_0 {
                // Une autre instance de Razer-Rust vient d'être lancée : on montre la fenêtre.
                request_show();
            } else if !registered && n == WAIT_TIMEOUT {
                registered = add_icon(hwnd, icon);
            }
            while PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                if msg.message == WM_QUIT {
                    // Fenêtre déjà détruite (WM_CLOSE) : on libère l'icône et on termine.
                    remove_icon(hwnd);
                    let icon = TRAY_ICON.swap(0, Ordering::AcqRel) as HICON;
                    if ICON_OWNED.swap(false, Ordering::AcqRel) && !icon.is_null() {
                        DestroyIcon(icon);
                    }
                    return;
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_tronque_et_termine_par_zero() {
        let mut buf = [1u16; 8];
        fill(&mut buf, "Razer-Rust");
        // 7 caractères gardés (8 - le terminateur), le reste à zéro.
        assert_eq!(String::from_utf16(&buf[..7]).unwrap(), "Razer-R");
        assert_eq!(buf[7], 0);
        // Une chaîne plus courte est copiée en entier et complétée par des zéros.
        fill(&mut buf, "ok");
        assert_eq!(String::from_utf16(&buf[..2]).unwrap(), "ok");
        assert_eq!(&buf[2..], &[0; 6]);
    }

    #[test]
    fn instance_unique() {
        assert!(claim_or_wake(), "première instance");
        // Une deuxième instance réveille la première puis abandonne.
        assert!(!claim_or_wake());
        // Libère l'événement (comme à la fermeture de l'application).
        let handle = WAKE_EVENT.swap(0, Ordering::AcqRel) as HANDLE;
        unsafe {
            CloseHandle(handle);
        }
    }
}