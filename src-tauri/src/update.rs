//! In-app updates (DECISIONS D40).
//!
//! * The manifest (`latest.json`, attached to the latest GitHub release) is fetched once after
//!   unlocking and then once a day, unless "Check for updates" is switched off in Settings ›
//!   General. The request carries nothing about the user: the URL and a fixed User-Agent
//!   (`tauri-plugin-updater/<version>`).
//! * Every package is checked against the minisign public key in tauri.conf.json while it is
//!   downloaded; nothing unsigned is installed. Only the release workflow's publish job holds the
//!   private key.
//! * Installing is always the user's choice ("Update and restart"). Windows: the installer Cernux
//!   was installed with (NSIS or MSI) runs and starts the new version; SSH sessions are closed and
//!   Cernux locks first. macOS (.app) and Linux AppImage: the app is replaced in place, then
//!   Cernux closes its sessions, locks and restarts. Linux .deb/.rpm: `pkexec dpkg -i` or
//!   `pkexec rpm -U` (the system's own administrator prompt), nothing else.
//! * A copy that was not installed from a Cernux package (built from source) is only told that a
//!   new version exists.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::utils::config::BundleType;
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};
use tauri_plugin_updater::UpdaterExt;

use crate::error::{AppError, AppResult};
use crate::state::AppState;

const MAIN: &str = "main";
/// Time between two automatic checks.
const DAY: Duration = Duration::from_secs(24 * 3600);
/// After a failed automatic check (offline, GitHub unreachable): try again after this time.
const RETRY: Duration = Duration::from_secs(3600);
/// The first automatic check waits a little after unlocking (the app is busy starting up).
const FIRST_DELAY: Duration = Duration::from_secs(20);
/// Where a copy that cannot update itself finds the new version.
pub const RELEASES_URL: &str = "https://github.com/cernux/cernux/releases/latest";
/// Testing and private mirrors only: another HTTPS manifest URL. The packages it announces are
/// still checked against the built-in public key.
const URL_OVERRIDE_ENV: &str = "CERNUX_UPDATE_URL";

#[derive(Default)]
pub struct Updates {
    found: Mutex<Option<tauri_plugin_updater::Update>>,
    last_check: Mutex<Option<Instant>>,
    /// One check or installation at a time.
    busy: tokio::sync::Mutex<()>,
}

/// What the interface shows about an available update.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct UpdateInfo {
    pub version: String,
    pub current: String,
    /// Release notes (plain text, shown as such).
    pub notes: String,
    /// Publication day, "YYYY-MM-DD".
    pub date: Option<String>,
    /// How it is installed here ("nsis", "msi", "app", "appimage", "deb", "rpm"); None: only
    /// download it from `url`.
    pub install: Option<&'static str>,
    pub url: &'static str,
}

#[derive(Serialize, Clone)]
struct Progress {
    done: u64,
    total: Option<u64>,
}

/// The package this copy was installed from (patched into the binary by the bundler).
fn install_kind() -> Option<&'static str> {
    kind_of(tauri::utils::platform::bundle_type()?)
}

fn kind_of(b: BundleType) -> Option<&'static str> {
    match b {
        BundleType::Nsis => Some("nsis"),
        BundleType::Msi => Some("msi"),
        BundleType::App | BundleType::Dmg => Some("app"),
        BundleType::AppImage => Some("appimage"),
        BundleType::Deb => Some("deb"),
        BundleType::Rpm => Some("rpm"),
        #[allow(unreachable_patterns)]
        _ => None,
    }
}

fn info_of(u: &tauri_plugin_updater::Update, install: Option<&'static str>) -> UpdateInfo {
    UpdateInfo {
        version: u.version.clone(),
        current: u.current_version.clone(),
        notes: clean_notes(u.body.as_deref().unwrap_or("")),
        date: u.date.map(|d| format!("{:04}-{:02}-{:02}", d.year(), u8::from(d.month()), d.day())),
        install,
        url: RELEASES_URL,
    }
}

/// Release notes as plain text: no control characters except line breaks and tabs, at most
/// 20 000 characters.
fn clean_notes(s: &str) -> String {
    let mut out: String = s.chars().filter(|c| !c.is_control() || *c == '\n' || *c == '\t').take(20_000).collect();
    let trimmed = out.trim_end().len();
    out.truncate(trimmed);
    out
}

/// The manifest URL from the environment, if any: HTTPS only.
fn override_url(value: Option<&str>) -> Result<Option<tauri::Url>, String> {
    let Some(v) = value.map(str::trim).filter(|v| !v.is_empty()) else { return Ok(None) };
    let url = tauri::Url::parse(v).map_err(|_| format!("{URL_OVERRIDE_ENV} is not a valid URL."))?;
    if url.scheme() != "https" {
        return Err(format!("{URL_OVERRIDE_ENV} must be an https:// URL."));
    }
    Ok(Some(url))
}

fn updater(app: &AppHandle) -> Result<tauri_plugin_updater::Updater, String> {
    let mut b = app.updater_builder().timeout(Duration::from_secs(30));
    if let Some(url) = override_url(std::env::var(URL_OVERRIDE_ENV).ok().as_deref())? {
        b = b.endpoints(vec![url]).map_err(|e| e.to_string())?;
    }
    b.build().map_err(|e| e.to_string())
}

/// Ask GitHub whether a newer version exists (remembered for `update_install`).
async fn check(app: &AppHandle) -> Result<Option<UpdateInfo>, String> {
    let ups = app.state::<Updates>();
    let _one = ups.busy.lock().await;
    let found = updater(app)?.check().await.map_err(|e| format!("Could not check for updates: {e}"))?;
    *ups.last_check.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
    let info = found.as_ref().map(|u| info_of(u, install_kind()));
    *ups.found.lock().unwrap_or_else(|e| e.into_inner()) = found;
    Ok(info)
}

/// Automatic checks: some seconds after unlocking, then once a day (an hour after a failure),
/// only while unlocked and while "Check for updates" is on.
pub fn spawn_scheduler(app: AppHandle, st: Arc<AppState>) {
    tauri::async_runtime::spawn(async move {
        let mut unlocked_since: Option<Instant> = None;
        loop {
            tokio::time::sleep(Duration::from_secs(10)).await;
            if !st.is_unlocked() {
                unlocked_since = None;
                continue;
            }
            if unlocked_since.get_or_insert_with(Instant::now).elapsed() < FIRST_DELAY {
                continue;
            }
            if !st.read(|s| s.settings.check_updates).await.unwrap_or(false) {
                continue;
            }
            let ups = app.state::<Updates>();
            let due = ups.last_check.lock().unwrap_or_else(|e| e.into_inner()).is_none_or(|t| t.elapsed() >= DAY);
            if !due {
                continue;
            }
            match check(&app).await {
                Ok(Some(info)) => {
                    let _ = app.emit_to(MAIN, "update-available", info);
                }
                Ok(None) => {}
                Err(_) => {
                    // Offline or GitHub unreachable: quietly try again later.
                    *ups.last_check.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now().checked_sub(DAY - RETRY);
                }
            }
        }
    });
}

fn main_only(w: &WebviewWindow) -> AppResult<()> {
    if w.label() == MAIN {
        Ok(())
    } else {
        Err(AppError::Forbidden)
    }
}

/// The update found by the last check, if any (the main window asks when it opens).
#[tauri::command]
pub async fn update_status(w: WebviewWindow, st: State<'_, Arc<AppState>>, ups: State<'_, Updates>) -> AppResult<Option<UpdateInfo>> {
    main_only(&w)?;
    st.require_unlocked()?;
    let found = ups.found.lock().unwrap_or_else(|e| e.into_inner()).clone();
    Ok(found.as_ref().map(|u| info_of(u, install_kind())))
}

/// "Check now" (Settings › General): also tells the main window when there is an update.
#[tauri::command]
pub async fn update_check(app: AppHandle, w: WebviewWindow, st: State<'_, Arc<AppState>>) -> AppResult<Option<UpdateInfo>> {
    if w.label() != MAIN && !w.label().starts_with(crate::commands::DLG) {
        return Err(AppError::Forbidden);
    }
    st.require_unlocked()?;
    let info = check(&app).await.map_err(AppError::Other)?;
    if let Some(i) = &info {
        let _ = app.emit_to(MAIN, "update-available", i.clone());
    }
    Ok(info)
}

/// "Update and restart": download and verify, install, then close the sessions, lock and start
/// the new version. Returns only on failure.
#[tauri::command]
pub async fn update_install(app: AppHandle, w: WebviewWindow, st: State<'_, Arc<AppState>>) -> AppResult<()> {
    main_only(&w)?;
    st.require_unlocked()?;
    let st = st.inner().clone();
    let ups = app.state::<Updates>();
    let Ok(_one) = ups.busy.try_lock() else {
        return Err(AppError::invalid("An update check or installation is already running."));
    };
    let Some(kind) = install_kind() else {
        return Err(AppError::invalid(
            "This copy of Cernux was not installed from a Cernux package: download the new version from the Releases page.",
        ));
    };
    let Some(mut update) = ups.found.lock().unwrap_or_else(|e| e.into_inner()).clone() else {
        return Err(AppError::invalid("No update is available."));
    };
    update.timeout = Some(Duration::from_secs(15 * 60));
    // Download; the plugin checks the signature before returning the bytes.
    let (mut done, mut last) = (0u64, Instant::now());
    let progress = app.clone();
    let bytes = update
        .download(
            move |n, total| {
                done += n as u64;
                if last.elapsed() >= Duration::from_millis(200) || total == Some(done) {
                    last = Instant::now();
                    let _ = progress.emit_to(MAIN, "update-progress", Progress { done, total });
                }
            },
            || {},
        )
        .await
        .map_err(|e| AppError::Other(format!("The update could not be downloaded or verified: {e}")))?;
    if cfg!(target_os = "windows") {
        // The installer replaces the running program: everything is closed first (the plugin
        // exits right after starting the installer).
        shutdown(&st).await;
        update.install(&bytes).map_err(|e| AppError::Other(format!("The installer could not be started: {e}")))?;
        return Err(AppError::Other("The installer could not be started.".into()));
    }
    match kind {
        "deb" | "rpm" => install_package(&st.runtime_dir().join("update"), kind, &bytes).await?,
        _ => update.install(&bytes).map_err(|e| AppError::Other(format!("The update could not be installed: {e}")))?,
    }
    shutdown(&st).await;
    app.restart();
}

/// What quitting does: window positions written, sessions closed, locked (bounded in time).
async fn shutdown(st: &AppState) {
    st.winstate.flush();
    let _ = tokio::time::timeout(Duration::from_secs(20), async {
        st.lock("update").await;
        st.sessions.close_all().await;
    })
    .await;
}

fn first_existing(paths: &[&'static str]) -> Option<&'static Path> {
    paths.iter().map(|p: &&'static str| Path::new(*p)).find(|p| p.is_file())
}

/// The command that installs a verified .deb/.rpm: `pkexec` (absolute path, so PATH cannot
/// substitute it) running the system's package tool on the file.
fn package_command(kind: &str, file: &Path) -> AppResult<(PathBuf, Vec<std::ffi::OsString>)> {
    let pkexec = first_existing(&["/usr/bin/pkexec", "/bin/pkexec"]).ok_or_else(|| {
        AppError::invalid("pkexec is not installed: install the new version with your package manager (Releases page).")
    })?;
    let (tool, arg) = match kind {
        "deb" => (first_existing(&["/usr/bin/dpkg", "/bin/dpkg"]), "-i"),
        "rpm" => (first_existing(&["/usr/bin/rpm", "/bin/rpm"]), "-U"),
        _ => return Err(AppError::invalid("Unknown package type.")),
    };
    let tool = tool.ok_or_else(|| AppError::invalid("The system's package tool was not found."))?;
    Ok((pkexec.to_path_buf(), vec![tool.as_os_str().to_owned(), arg.into(), file.as_os_str().to_owned()]))
}

/// Write the package into Cernux's private runtime folder and install it with pkexec.
async fn install_package(dir: &Path, kind: &str, bytes: &[u8]) -> AppResult<()> {
    crate::vault::ensure_private_dir(dir)?;
    let file = dir.join(format!("cernux-update.{kind}"));
    let _ = std::fs::remove_file(&file);
    {
        use std::io::Write;
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        let mut f = o.open(&file)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    let (program, args) = package_command(kind, &file)?;
    let status = tokio::process::Command::new(program).args(args).status().await;
    let _ = std::fs::remove_file(&file);
    match status {
        Ok(s) if s.success() => Ok(()),
        // pkexec: 126 = the administrator password was not given, 127 = not authorised.
        Ok(s) if matches!(s.code(), Some(126) | Some(127)) => Err(AppError::Cancelled),
        Ok(s) => Err(AppError::Other(format!("The package could not be installed (exit status {}).", s.code().unwrap_or(-1)))),
        Err(e) => Err(AppError::Other(format!("The package could not be installed: {e}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_bundle_type_maps_to_its_installer() {
        assert_eq!(kind_of(BundleType::Nsis), Some("nsis"));
        assert_eq!(kind_of(BundleType::Msi), Some("msi"));
        assert_eq!(kind_of(BundleType::App), Some("app"));
        assert_eq!(kind_of(BundleType::Dmg), Some("app"));
        assert_eq!(kind_of(BundleType::AppImage), Some("appimage"));
        assert_eq!(kind_of(BundleType::Deb), Some("deb"));
        assert_eq!(kind_of(BundleType::Rpm), Some("rpm"));
    }

    #[test]
    fn the_manifest_url_can_only_be_replaced_by_https() {
        assert_eq!(override_url(None), Ok(None));
        assert_eq!(override_url(Some("  ")), Ok(None));
        assert_eq!(
            override_url(Some("https://mirror.example.com/cernux/latest.json")).unwrap().unwrap().as_str(),
            "https://mirror.example.com/cernux/latest.json"
        );
        assert!(override_url(Some("http://mirror.example.com/latest.json")).is_err());
        assert!(override_url(Some("file:///tmp/latest.json")).is_err());
        assert!(override_url(Some("not a url")).is_err());
    }

    #[test]
    fn release_notes_are_plain_bounded_text() {
        assert_eq!(clean_notes("New:\n* one\t(two)\u{1b}[31m red\r\n\n"), "New:\n* one\t(two)[31m red");
        assert_eq!(clean_notes(&"x".repeat(30_000)).len(), 20_000);
    }

    #[cfg(unix)]
    #[test]
    fn packages_are_installed_with_pkexec_and_absolute_paths_only() {
        let f = Path::new("/tmp/cernux-update.deb");
        match package_command("deb", f) {
            Ok((program, args)) => {
                assert!(program.is_absolute() && program.ends_with("pkexec"));
                assert!(Path::new(&args[0]).is_absolute() && Path::new(&args[0]).ends_with("dpkg"));
                assert_eq!(args[1], "-i");
                assert_eq!(Path::new(&args[2]), f);
            }
            // Without pkexec or dpkg (minimal CI images): a clear message, never another tool.
            Err(e) => assert!(e.to_string().contains("pkexec") || e.to_string().contains("package tool")),
        }
        assert!(package_command("tar", f).is_err());
    }
}
