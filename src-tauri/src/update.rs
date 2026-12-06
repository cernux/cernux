//! In-app updates (DECISIONS D40).
//!
//! * The manifest (`latest.json`, attached to the latest GitHub release) is fetched once after
//!   unlocking and then once a day, unless "Check for updates" is switched off in Settings ›
//!   General; an hour after a failure (offline, GitHub unreachable). "A day" is counted on the
//!   wall clock, so time spent suspended counts, and at the same time on the monotonic clock, so a
//!   clock set backwards cannot postpone the check by more than a day of running time. The request
//!   carries nothing about the user: the URL and a fixed User-Agent (`tauri-plugin-updater/<version>`).
//! * Every package is checked against the minisign public key in tauri.conf.json while it is
//!   downloaded; nothing unsigned is installed. Only the release workflow's sign job uses the
//!   private key.
//! * Installing is always the user's choice ("Update and restart"). Windows: the installer Cernux
//!   was installed with (NSIS or MSI) runs and starts the new version; SSH sessions are closed and
//!   Cernux locks first. If the installer cannot be started, the current version starts again and
//!   says why. macOS (.app) and Linux AppImage: the app is replaced in place, then Cernux closes
//!   its sessions, locks and restarts. Linux .deb/.rpm: `pkexec dpkg -i` or `pkexec rpm -U` (the
//!   system's own administrator prompt), nothing else.
//! * A copy that was not installed from a Cernux package (built from source; on macOS, a program
//!   that does not run from an application bundle) is only told that a new version exists.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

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
/// "Update and restart" waits at most this long for a running check (its request times out
/// after 30 s).
const CHECK_WAIT: Duration = Duration::from_secs(45);
/// Where a copy that cannot update itself finds the new version.
pub const RELEASES_URL: &str = "https://github.com/cernux/cernux/releases/latest";
/// Testing and private mirrors only: another HTTPS manifest URL. The packages it announces are
/// still checked against the built-in public key.
const URL_OVERRIDE_ENV: &str = "CERNUX_UPDATE_URL";
/// Left in the private runtime folder when the Windows installer could not be started, for the
/// main window to show after the restart.
const FAILURE_NOTE: &str = "last-failure.txt";

#[derive(Default)]
pub struct Updates {
    found: Mutex<Option<tauri_plugin_updater::Update>>,
    /// When the next automatic check is due (None: not checked yet).
    next_check: Mutex<Option<Due>>,
    /// One check or installation at a time.
    busy: tokio::sync::Mutex<()>,
    /// An installation is running: a second "Update and restart" is refused at once.
    installing: AtomicBool,
}

/// A due time on both clocks. The wall clock counts time spent suspended (a laptop that sleeps
/// most of the day still checks once a day); the monotonic clock cannot be set backwards (a clock
/// moved back by a week does not postpone the check by a week). Whichever is reached first wins.
/// Only additions: subtracting from an `Instant` fails on Windows during the first hours after
/// boot.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Due {
    wall: SystemTime,
    mono: Instant,
}

impl Due {
    fn after(wait: Duration, wall: SystemTime, mono: Instant) -> Due {
        Due { wall: wall.checked_add(wait).unwrap_or(wall), mono: mono.checked_add(wait).unwrap_or(mono) }
    }

    fn reached(&self, wall: SystemTime, mono: Instant) -> bool {
        wall >= self.wall || mono >= self.mono
    }
}

impl Updates {
    /// The next automatic check: `wait` from now.
    fn schedule(&self, wait: Duration) {
        *self.next_check.lock().unwrap_or_else(|e| e.into_inner()) = Some(Due::after(wait, SystemTime::now(), Instant::now()));
    }

    fn due(&self) -> bool {
        let next = *self.next_check.lock().unwrap_or_else(|e| e.into_inner());
        next.is_none_or(|d| d.reached(SystemTime::now(), Instant::now()))
    }
}

/// Clears the "installing" flag when the installation returns (it only returns on failure).
struct Installing<'a>(&'a AtomicBool);

impl Drop for Installing<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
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

/// What "Update and restart" closes (for its confirmation).
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct OpenWork {
    pub sessions: usize,
    pub transfers: usize,
    /// Detached terminal and SFTP windows.
    pub windows: usize,
    /// Dialog windows (Settings, Import, editors): unsaved changes there are lost.
    pub dialogs: usize,
}

#[derive(Serialize, Clone)]
struct Progress {
    done: u64,
    total: Option<u64>,
}

/// The package this copy was installed from (patched into the binary by the bundler).
fn install_kind() -> Option<&'static str> {
    let kind = kind_of(tauri::utils::platform::bundle_type()?)?;
    // macOS reports `App` for every program, also one that does not run from an application
    // bundle (built from source, `tauri dev`). The updater would then replace, and delete, the
    // folder that holds it: only a real bundle is updated in place.
    if kind == "app" && !tauri::utils::platform::current_exe().is_ok_and(|exe| in_app_bundle(&exe)) {
        return None;
    }
    Some(kind)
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

/// True for a program at `<name>.app/Contents/MacOS/<program>`.
fn in_app_bundle(exe: &Path) -> bool {
    let macos = exe.parent();
    let contents = macos.and_then(Path::parent);
    let bundle = contents.and_then(Path::parent);
    macos.and_then(Path::file_name) == Some(OsStr::new("MacOS"))
        && contents.and_then(Path::file_name) == Some(OsStr::new("Contents"))
        && bundle.and_then(Path::extension) == Some(OsStr::new("app"))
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
    ups.schedule(DAY);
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
            if !ups.due() {
                continue;
            }
            match check(&app).await {
                Ok(Some(info)) => {
                    let _ = app.emit_to(MAIN, "update-available", info);
                }
                Ok(None) => {}
                // Offline or GitHub unreachable: quietly try again later.
                Err(_) => ups.schedule(RETRY),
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

/// Terminal/SFTP windows and dialog windows among these window labels (the main window aside).
fn other_windows<'a>(labels: impl IntoIterator<Item = &'a str>) -> (usize, usize) {
    labels.into_iter().filter(|l| *l != MAIN).fold((0, 0), |(windows, dialogs), l| {
        if l.starts_with(crate::commands::DLG) {
            (windows, dialogs + 1)
        } else {
            (windows + 1, dialogs)
        }
    })
}

/// What "Update and restart" would close: sessions, running SFTP transfers, other windows.
#[tauri::command]
pub async fn update_open_work(app: AppHandle, w: WebviewWindow, st: State<'_, Arc<AppState>>) -> AppResult<OpenWork> {
    main_only(&w)?;
    st.require_unlocked()?;
    let labels = app.webview_windows();
    let (windows, dialogs) = other_windows(labels.keys().map(String::as_str));
    Ok(OpenWork { sessions: st.sessions.list().len(), transfers: st.sftp.transfer_count(), windows, dialogs })
}

/// The note left by an installation that could not start (shown once after the restart).
#[tauri::command]
pub async fn update_take_failure(w: WebviewWindow, st: State<'_, Arc<AppState>>) -> AppResult<Option<String>> {
    main_only(&w)?;
    st.require_unlocked()?;
    let path = st.runtime_dir().join("update").join(FAILURE_NOTE);
    let text = std::fs::read_to_string(&path).ok();
    let _ = std::fs::remove_file(&path);
    Ok(text.map(|t| clean_notes(&t)).filter(|t| !t.is_empty()))
}

fn leave_failure_note(st: &AppState, text: &str) {
    let dir = st.runtime_dir().join("update");
    if crate::vault::ensure_private_dir(&dir).is_ok() {
        let _ = crate::vault::atomic_write(&dir.join(FAILURE_NOTE), text.as_bytes());
    }
}

/// "Update and restart": download and verify, install, then close the sessions, lock and start
/// the new version. Returns only on failure.
#[tauri::command]
pub async fn update_install(app: AppHandle, w: WebviewWindow, st: State<'_, Arc<AppState>>) -> AppResult<()> {
    main_only(&w)?;
    st.require_unlocked()?;
    let st = st.inner().clone();
    let ups = app.state::<Updates>();
    let Some(kind) = install_kind() else {
        return Err(AppError::invalid(
            "This copy of Cernux was not installed from a Cernux package: download the new version from the Releases page.",
        ));
    };
    if ups.installing.swap(true, Ordering::SeqCst) {
        return Err(AppError::invalid("The update is already being installed."));
    }
    let _installing = Installing(&ups.installing);
    // A running check (automatic or "Check now") finishes first; it may replace the update found.
    let Ok(_one) = tokio::time::timeout(CHECK_WAIT, ups.busy.lock()).await else {
        return Err(AppError::invalid("An update check is still running: try again in a moment."));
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
        // The installer replaces the running program: everything is closed first.
        shutdown(&st).await;
        // `install` exits the process once the installer has started, so it returns only when
        // the installer could not be started (for example blocked by a policy or an antivirus).
        // By then the plugin has already run Tauri's exit cleanup (windows hidden, tray icon
        // removed, single-instance lock released): staying alive would leave an invisible
        // Cernux. The current version starts again instead, and tells why after unlocking.
        let why = match update.install(&bytes) {
            Err(e) => e.to_string(),
            Ok(()) => "no error reported".into(),
        };
        leave_failure_note(
            &st,
            &format!(
                "The installer of Cernux {} could not be started ({why}), so Cernux {} started again. You can download the new version from the Releases page.",
                update.version, update.current_version
            ),
        );
        app.restart();
    }
    match kind {
        "deb" | "rpm" => install_package(&st.runtime_dir().join("update"), kind, &bytes, &file_name_of(&update.download_url)).await?,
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

/// The package's file name on the Releases page (from its download URL), for the manual
/// installation command.
fn file_name_of(url: &tauri::Url) -> String {
    url.path_segments()
        .and_then(|s| s.last())
        .filter(|n| !n.is_empty() && n.len() <= 128 && n.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)))
        .map(str::to_string)
        .unwrap_or_else(|| "the package".into())
}

/// How to install the package by hand.
fn manual_install(kind: &str, file: &str) -> String {
    if kind == "deb" {
        format!("To install it yourself, download {file} from the Releases page and run: sudo apt install ./{file}")
    } else {
        format!("To install it yourself, download {file} from the Releases page and run: sudo dnf install ./{file} (openSUSE: sudo zypper install ./{file})")
    }
}

/// The error for an installation through pkexec that did not succeed. `code`: pkexec's exit
/// status, which is the package tool's own once it has run.
fn package_failure(kind: &str, code: Option<i32>, file: &str) -> AppError {
    let manual = manual_install(kind, file);
    match code {
        // pkexec: the authentication dialog was dismissed.
        Some(126) => AppError::Cancelled,
        // pkexec: not authorised, or no authentication agent was there to ask for the password.
        Some(127) => AppError::Other(format!(
            "The system did not authorise the installation: no administrator password could be asked for (no authentication agent is running) or this user may not install software. {manual}"
        )),
        _ => {
            let (tool, hint) = if kind == "deb" {
                ("dpkg", " If it reported missing dependencies, sudo apt-get install -f completes the installation.")
            } else {
                ("rpm", "")
            };
            let status = code.map_or_else(|| "it was stopped".to_string(), |c| format!("exit status {c}"));
            AppError::Other(format!("{tool} could not install the package ({status}).{hint} {manual}"))
        }
    }
}

/// Write the package into Cernux's private runtime folder (a local user cannot swap it between
/// the signature check and pkexec) and install it with pkexec.
async fn install_package(dir: &Path, kind: &str, bytes: &[u8], file_name: &str) -> AppResult<()> {
    crate::vault::ensure_private_dir(dir)?;
    let file = dir.join(format!("cernux-update.{kind}"));
    let (program, args) = package_command(kind, &file)?;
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
    let status = tokio::process::Command::new(program).args(args).status().await;
    let _ = std::fs::remove_file(&file);
    match status {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(package_failure(kind, s.code(), file_name)),
        Err(e) => Err(AppError::Other(format!("pkexec could not be started: {e}. {}", manual_install(kind, file_name)))),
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
    fn only_a_program_inside_an_application_bundle_is_updated_in_place_on_macos() {
        assert!(in_app_bundle(Path::new("/Applications/Cernux.app/Contents/MacOS/cernux")));
        assert!(in_app_bundle(Path::new("/Users/me/Applications/Cernux.app/Contents/MacOS/cernux")));
        // Built from source / `tauri dev`, or a binary copied elsewhere: the updater would replace
        // the folder holding it.
        assert!(!in_app_bundle(Path::new("/Users/me/src/cernux/src-tauri/target/debug/cernux")));
        assert!(!in_app_bundle(Path::new("/Users/me/bin/cernux")));
        assert!(!in_app_bundle(Path::new("/opt/Contents/MacOS/cernux")));
        assert!(!in_app_bundle(Path::new("/Applications/Cernux.app/Contents/Resources/cernux")));
        assert!(!in_app_bundle(Path::new("cernux")));
    }

    #[test]
    fn checks_are_due_a_day_later_on_the_wall_clock_or_the_monotonic_clock() {
        let (wall, mono) = (SystemTime::now(), Instant::now());
        let next = Due::after(DAY, wall, mono);
        let hour = Duration::from_secs(3600);
        assert!(!next.reached(wall + 23 * hour, mono + 23 * hour));
        assert!(next.reached(wall + DAY, mono + DAY));
        // Suspended for most of the day: the monotonic clock stood still, the wall clock did not.
        assert!(next.reached(wall + 25 * hour, mono + 2 * hour));
        // The clock was set back by a week: a day of running time still makes it due.
        assert!(!next.reached(wall - 7 * DAY, mono + 23 * hour));
        assert!(next.reached(wall - 7 * DAY, mono + DAY));
    }

    #[test]
    fn a_failed_check_is_retried_an_hour_later_also_right_after_boot() {
        // The old code moved the last check back by 23 hours (`Instant::checked_sub`), which is
        // None on Windows during the first 23 hours after boot and made every 10-second tick
        // check again. Only additions now.
        let ups = Updates::default();
        assert!(ups.due(), "never checked: due");
        ups.schedule(RETRY);
        assert!(!ups.due(), "just failed: not due for an hour");
        let next = ups.next_check.lock().unwrap().unwrap();
        let (wall, mono) = (SystemTime::now(), Instant::now());
        assert!(!next.reached(wall + Duration::from_secs(10), mono + Duration::from_secs(10)));
        assert!(next.reached(wall + RETRY, mono + RETRY));
        ups.schedule(DAY);
        assert!(!ups.due());
    }

    #[test]
    fn the_restart_confirmation_counts_the_other_windows() {
        assert_eq!(other_windows(["main"]), (0, 0));
        assert_eq!(other_windows(["main", "term-1", "sftp-2", "dlg-settings", "dlg-host-abc"]), (2, 2));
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

    #[test]
    fn a_failed_package_installation_says_what_happened_and_how_to_install_by_hand() {
        let deb = "Cernux_0.2.4_amd64.deb";
        assert!(matches!(package_failure("deb", Some(126), deb), AppError::Cancelled));
        let no_agent = package_failure("deb", Some(127), deb).to_string();
        assert!(no_agent.contains("authentication agent"), "{no_agent}");
        assert!(no_agent.contains("sudo apt install ./Cernux_0.2.4_amd64.deb"), "{no_agent}");
        let dpkg = package_failure("deb", Some(1), deb).to_string();
        assert!(dpkg.starts_with("dpkg could not install the package (exit status 1)."), "{dpkg}");
        assert!(dpkg.contains("apt-get install -f"), "{dpkg}");
        let rpm = package_failure("rpm", Some(2), "Cernux-0.2.4-1.x86_64.rpm").to_string();
        assert!(rpm.starts_with("rpm could not install the package (exit status 2)."), "{rpm}");
        assert!(rpm.contains("sudo dnf install ./Cernux-0.2.4-1.x86_64.rpm"), "{rpm}");
        assert!(package_failure("rpm", None, "x.rpm").to_string().contains("it was stopped"));
    }

    #[test]
    fn the_manual_installation_names_the_release_file() {
        let url = |s: &str| tauri::Url::parse(s).unwrap();
        assert_eq!(
            file_name_of(&url("https://github.com/cernux/cernux/releases/download/v0.2.4/Cernux_0.2.4_amd64.deb")),
            "Cernux_0.2.4_amd64.deb"
        );
        assert_eq!(file_name_of(&url("https://example.com/x/a%20b.deb")), "the package");
        assert_eq!(file_name_of(&url("https://example.com/")), "the package");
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
