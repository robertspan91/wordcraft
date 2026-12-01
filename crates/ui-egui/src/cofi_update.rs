//! COFI's own updates. The releases of this fork are published on GitHub; a newer one is offered
//! when the app starts and from Help ▸ Check for Updates. Its installer (MSI) is downloaded, checked
//! against the checksum GitHub publishes for it, and run once this app has closed.
//!
//! Upstream's updater is not used: it offers the original project's releases and only installs
//! into signed copies. The words here are Spanish, the language of the office this build is for.

use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use craft::update as upd;

/// The repository whose releases are this program's updates.
const REPO: &str = "robertspan91/wordcraft";
const NAME: &str = "COFI Textos";
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// A newer release and its installer.
#[derive(Clone)]
struct Offer {
    version: String,
    url: String,
    size: u64,
    sha256: String,
}

#[derive(Clone, Default)]
enum Step {
    /// Nothing to show.
    #[default]
    Quiet,
    /// Asking GitHub; `true` when the user asked, so the answer is shown even when there is no update.
    Checking(bool),
    Current,
    Found(Offer),
    Downloading(Offer, u64),
    /// The installer waits for this app to close.
    Ready,
    Failed(String),
}

fn state() -> MutexGuard<'static, Step> {
    static STATE: OnceLock<Mutex<Step>> = OnceLock::new();
    STATE.get_or_init(Mutex::default).lock().unwrap_or_else(PoisonError::into_inner)
}

/// Looks for a newer release in the background. `manual` is Help ▸ Check for Updates: the answer is
/// shown whatever it is. The check at start says nothing unless there is an update.
pub fn start(manual: bool) {
    if cfg!(test) {
        return;
    }
    {
        let mut step = state();
        if matches!(*step, Step::Checking(_) | Step::Downloading(..) | Step::Ready) {
            return;
        }
        *step = Step::Checking(manual);
    }
    std::thread::spawn(move || {
        let found = look();
        *state() = match found {
            Ok(Some(offer)) => Step::Found(offer),
            Ok(None) if manual => Step::Current,
            Err(why) if manual => Step::Failed(why),
            _ => Step::Quiet,
        };
    });
}

fn http() -> Result<upd::Http, String> {
    upd::Http::new(&format!("{}/{VERSION}", NAME.replace(' ', "")))
}

/// The latest release when it is newer than this copy and carries a checked Windows installer.
fn look() -> Result<Option<Offer>, String> {
    let Some(text) = http()?.get_text(&format!("https://api.github.com/repos/{REPO}/releases/latest"))? else {
        return Ok(None);
    };
    let release = upd::parse_github_release(&text, REPO)?;
    let (Some(latest), Some(mine)) = (release.version.as_ref(), upd::parse_version(VERSION)) else {
        return Ok(None);
    };
    if !upd::is_newer(latest, &mine) {
        return Ok(None);
    }
    let prefix = format!("https://github.com/{REPO}/releases/download/");
    let installer = release.assets.iter().find(|a| a.name.ends_with("-windows-x64.msi") && a.url.starts_with(&prefix));
    Ok(installer.and_then(|a| {
        let version: String = release.tag.trim_start_matches(['v', 'V']).chars().filter(|c| c.is_ascii_digit() || *c == '.').collect();
        Some(Offer { version, url: a.url.clone(), size: a.size, sha256: a.sha256.clone()? })
    }))
}

/// Downloads the installer and leaves it to run when this app has closed.
fn fetch(offer: &Offer) -> Result<(), String> {
    let dest = std::env::temp_dir().join("cofi-actualizacion").join(format!("{}-{}.msi", NAME.replace(' ', "-").to_lowercase(), offer.version));
    let mut progress = |transfer: upd::http::Transfer| {
        let (upd::http::Transfer::Bytes { done, .. } | upd::http::Transfer::Reconnecting { done, .. }) = transfer;
        if let Step::Downloading(_, so_far) = &mut *state() {
            *so_far = done;
        }
    };
    http()?.download(&offer.url, &dest, offer.size, &offer.sha256, &upd::Stop::default(), &mut progress)?;
    install_after_exit(&dest)
}

/// Starts a hidden helper that waits for this process to end, runs the installer and opens the app again.
#[cfg(windows)]
fn install_after_exit(msi: &std::path::Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt as _;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    // Inside single quotes PowerShell takes everything literally but the quote itself, which is doubled.
    let quoted = |path: &std::path::Path| path.to_string_lossy().replace('\'', "''");
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let script = format!(
        "Wait-Process -Id {pid} -ErrorAction SilentlyContinue; Start-Process -FilePath msiexec.exe -ArgumentList '/i \"{msi}\" /passive /norestart' -Wait; Start-Process -FilePath '{exe}'",
        pid = std::process::id(),
        msi = quoted(msi),
        exe = quoted(&exe),
    );
    std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("no se pudo iniciar el instalador ({e})"))
}

#[cfg(not(windows))]
fn install_after_exit(_msi: &std::path::Path) -> Result<(), String> {
    Err("la actualización automática solo existe en Windows".into())
}

/// Draws the update window, when there is something to say. Call once per frame.
pub fn show(ctx: &egui::Context) {
    let step = state().clone();
    if matches!(step, Step::Quiet) {
        return;
    }
    if matches!(step, Step::Checking(_) | Step::Downloading(..)) {
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
    if matches!(step, Step::Checking(false)) {
        return;
    }
    let megabytes = |bytes: u64| format!("{:.1} MB", bytes as f64 / 1_048_576.0);
    let mut next: Option<Step> = None;
    let mut download: Option<Offer> = None;
    let mut close_app = false;
    egui::Window::new(format!("Actualización de {NAME}")).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
        ui.set_min_width(340.0);
        match &step {
            Step::Quiet => {}
            Step::Checking(_) => {
                ui.label("Buscando actualizaciones…");
            }
            Step::Current => {
                ui.label(format!("{NAME} está al día (versión {VERSION})."));
                if ui.button("Aceptar").clicked() {
                    next = Some(Step::Quiet);
                }
            }
            Step::Found(offer) => {
                ui.label(format!("Hay una versión nueva de {NAME}: {}.", offer.version));
                ui.label(format!("Tienes la {VERSION}."));
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button("Actualizar ahora").clicked() {
                        download = Some(offer.clone());
                    }
                    if ui.button("Más tarde").clicked() {
                        next = Some(Step::Quiet);
                    }
                });
            }
            Step::Downloading(offer, done) => {
                ui.label(format!("Descargando la versión {}…", offer.version));
                let fraction = if offer.size == 0 { 0.0 } else { *done as f32 / offer.size as f32 };
                ui.add(egui::ProgressBar::new(fraction.clamp(0.0, 1.0)).text(format!("{} de {}", megabytes(*done), megabytes(offer.size))));
            }
            Step::Ready => {
                ui.label(format!("La actualización se instalará al cerrar {NAME}."));
                ui.label("Guarda tu trabajo; el programa se abrirá de nuevo al terminar.");
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button("Cerrar ahora").clicked() {
                        close_app = true;
                    }
                    if ui.button("Seguir trabajando").clicked() {
                        next = Some(Step::Quiet);
                    }
                });
            }
            Step::Failed(why) => {
                ui.label("No se pudo actualizar:");
                ui.label(why);
                if ui.button("Aceptar").clicked() {
                    next = Some(Step::Quiet);
                }
            }
        }
    });
    if let Some(offer) = download {
        *state() = Step::Downloading(offer.clone(), 0);
        std::thread::spawn(move || {
            let done = fetch(&offer);
            *state() = match done {
                Ok(()) => Step::Ready,
                Err(why) => Step::Failed(why),
            };
        });
    } else if let Some(step) = next {
        *state() = step;
    }
    if close_app {
        // The usual close, so unsaved documents are asked about first.
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}
