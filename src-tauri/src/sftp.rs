//! SFTP (scope change approved by the owner, DECISIONS D22): two-pane file transfer over an
//! authenticated SSH connection (an existing terminal session's connection, or a dedicated one
//! opened with the normal credential flow). Runs as the logged-in user (no sudo).
//!
//! Safety: remote names are validated before creating local files (no `..`, separators or
//! absolute paths: a malicious server cannot write outside the chosen local folder); remote
//! symlinks are not followed in recursive downloads; nothing is executed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use russh_sftp::client::SftpSession;
use serde::Serialize;
use tauri::ipc::Channel;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::error::{AppError, AppResult};
use crate::ssh::connect::ClientHandler;

pub struct SftpConn {
    pub id: String,
    pub title: String,
    /// Host id or "p:" + manual connection id (folders remembered per host); may be empty.
    pub subject: String,
    pub sftp: SftpSession,
    /// Dedicated SSH connection (None when opened on a terminal session's connection).
    pub handle: tokio::sync::Mutex<Option<russh::client::Handle<ClientHandler>>>,
    pub home: String,
}

#[derive(Default)]
pub struct SftpManager {
    conns: std::sync::Mutex<HashMap<String, Arc<SftpConn>>>,
    /// Running transfers: transfer id -> (SFTP session id, cancel flag).
    transfers: std::sync::Mutex<HashMap<String, (String, Arc<std::sync::atomic::AtomicBool>)>>,
}

impl SftpManager {
    fn transfers(&self) -> std::sync::MutexGuard<'_, HashMap<String, (String, Arc<std::sync::atomic::AtomicBool>)>> {
        self.transfers.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Register a transfer (id chosen by the SFTP window: short, letters/digits/dashes, unique).
    pub fn start_transfer(&self, sftp_id: &str, id: &str) -> AppResult<Arc<std::sync::atomic::AtomicBool>> {
        if id.is_empty() || id.len() > 64 || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Err(AppError::invalid("Invalid transfer id."));
        }
        let mut t = self.transfers();
        if t.contains_key(id) {
            return Err(AppError::invalid("Transfer already running."));
        }
        let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        t.insert(id.to_string(), (sftp_id.to_string(), flag.clone()));
        Ok(flag)
    }

    pub fn end_transfer(&self, id: &str) {
        self.transfers().remove(id);
    }

    /// Ask a running transfer of this SFTP session to stop (false: not running).
    pub fn cancel_transfer(&self, sftp_id: &str, id: &str) -> bool {
        match self.transfers().get(id) {
            Some((s, flag)) if s == sftp_id => {
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
                true
            }
            _ => false,
        }
    }

    /// Number of running transfers (the update confirmation mentions them).
    pub fn transfer_count(&self) -> usize {
        self.transfers().len()
    }

    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<SftpConn>>> {
        self.conns.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn get(&self, id: &str) -> AppResult<Arc<SftpConn>> {
        self.map().get(id).cloned().ok_or_else(|| AppError::NotFound("SFTP session".into()))
    }

    /// Start SFTP on an authenticated channel.
    pub async fn register(
        &self,
        title: String,
        subject: String,
        channel: russh::Channel<russh::client::Msg>,
        handle: Option<russh::client::Handle<ClientHandler>>,
    ) -> AppResult<Arc<SftpConn>> {
        channel
            .request_subsystem(true, "sftp")
            .await
            .map_err(|_| AppError::Other("The server refused the SFTP subsystem.".into()))?;
        let sftp = SftpSession::new(channel.into_stream())
            .await
            .map_err(|e| AppError::Other(format!("SFTP could not start: {e}")))?;
        let home = sftp.canonicalize(".").await.unwrap_or_else(|_| "/".into());
        let c = Arc::new(SftpConn {
            id: uuid::Uuid::new_v4().to_string(),
            title,
            subject,
            sftp,
            handle: tokio::sync::Mutex::new(handle),
            home,
        });
        self.map().insert(c.id.clone(), c.clone());
        Ok(c)
    }

    pub async fn close(&self, id: &str) {
        // Running transfers of this session stop (their half-copied file is deleted).
        for (s, flag) in self.transfers().values() {
            if s == id {
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        }
        // Give them a moment to stop and remove their partial copy (needs the session).
        for _ in 0..40 {
            if !self.transfers().values().any(|(s, _)| s == id) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let c = self.map().remove(id);
        if let Some(c) = c {
            let _ = c.sftp.close().await;
            if let Some(h) = c.handle.lock().await.take() {
                let _ = h.disconnect(russh::Disconnect::ByApplication, "", "en").await;
            }
        }
    }

    /// Lock: every session leaves the registry and every transfer is told to stop before any
    /// wait (a timeout around this call can then leave nothing open); the sessions are closed in
    /// parallel, each within a few seconds.
    pub async fn close_all(&self) {
        let all: Vec<Arc<SftpConn>> = self.map().drain().map(|(_, c)| c).collect();
        for (_, flag) in self.transfers().values() {
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        // A moment for them to stop and remove their partial copy (they hold their session).
        for _ in 0..40 {
            if self.transfers().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let mut set = tokio::task::JoinSet::new();
        for c in all {
            set.spawn(async move {
                let _ = tokio::time::timeout(Duration::from_secs(4), async {
                    let _ = c.sftp.close().await;
                    if let Some(h) = c.handle.lock().await.take() {
                        let _ = h.disconnect(russh::Disconnect::ByApplication, "", "en").await;
                    }
                })
                .await;
            });
        }
        while set.join_next().await.is_some() {}
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
    pub is_link: bool,
    pub size: u64,
    pub mtime: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Listing {
    pub path: String,
    pub entries: Vec<Entry>,
}

/// A single path component received from a server or typed by the user.
pub fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains('\0')
        && !(name.len() >= 2 && name.as_bytes()[1] == b':') // C: on Windows
}

/// A name received from the server that becomes a LOCAL file/folder name (downloads).
/// On Windows also rejects what the file system would reinterpret: alternate data streams
/// (`name:stream`), reserved characters, trailing dots/spaces (silently stripped by Windows,
/// so ".. " would become ".."), reserved device names (CON, NUL, COM1...).
pub fn safe_local_name(name: &str) -> bool {
    if !safe_name(name) || name.chars().any(|c| c.is_control()) {
        return false;
    }
    if cfg!(windows) || cfg!(test) {
        if name.chars().any(|c| matches!(c, ':' | '<' | '>' | '"' | '|' | '?' | '*')) || name.ends_with('.') || name.ends_with(' ') {
            return false;
        }
        let stem = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
        // COM0-9 / LPT0-9, also with superscript digits (Windows treats COM¹ as COM1).
        let port = stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT")).is_some_and(|r| {
            let mut c = r.chars();
            matches!((c.next(), c.next()), (Some(d), None) if d.is_ascii_digit() || matches!(d, '¹' | '²' | '³'))
        });
        let reserved = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str()) || port;
        if reserved {
            return false;
        }
    }
    true
}

pub fn remote_join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

#[cfg(test)]
fn remote_parent(path: &str) -> String {
    let t = path.trim_end_matches('/');
    match t.rfind('/') {
        Some(0) | None => "/".into(),
        Some(i) => t[..i].to_string(),
    }
}

fn remote_basename(path: &str) -> String {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or("").to_string()
}

fn sort_entries(v: &mut [Entry]) {
    v.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
}

pub async fn list_remote(c: &SftpConn, path: &str) -> AppResult<Listing> {
    let path = if path.trim().is_empty() { c.home.clone() } else { path.to_string() };
    let canon = c.sftp.canonicalize(path.as_str()).await.map_err(|e| AppError::Other(format!("{path}: {e}")))?;
    let rd = c.sftp.read_dir(canon.as_str()).await.map_err(|e| AppError::Other(format!("{canon}: {e}")))?;
    let mut entries: Vec<Entry> = rd
        .map(|e| {
            let m = e.metadata();
            let ft = e.file_type();
            Entry {
                name: e.file_name().to_string(),
                is_dir: ft.is_dir(),
                is_link: ft.is_symlink(),
                size: m.size.unwrap_or(0),
                mtime: m.mtime.unwrap_or(0) as u64,
            }
        })
        .filter(|e| safe_name(&e.name))
        .collect();
    sort_entries(&mut entries);
    Ok(Listing { path: canon, entries })
}

pub fn local_home() -> String {
    crate::model::home_dir().map(|h| h.to_string_lossy().to_string()).unwrap_or_else(|| "/".into())
}

pub fn list_local(path: &str) -> AppResult<Listing> {
    let path = if path.trim().is_empty() { local_home() } else { crate::model::clean_path(path).unwrap_or_default() };
    let p = std::fs::canonicalize(&path).map_err(|_| AppError::invalid(format!("Folder not found: {path}")))?;
    let rd = std::fs::read_dir(&p).map_err(|_| AppError::invalid(format!("Cannot open: {}", p.display())))?;
    let mut entries: Vec<Entry> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            let link = e.file_type().ok()?.is_symlink();
            let m = std::fs::metadata(e.path()).ok()?; // follows local links
            Some(Entry {
                name,
                is_dir: m.is_dir(),
                is_link: link,
                size: if m.is_dir() { 0 } else { m.len() },
                mtime: m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0),
            })
        })
        .collect();
    sort_entries(&mut entries);
    let shown = p.to_string_lossy().trim_start_matches(r"\\?\").to_string();
    Ok(Listing { path: shown, entries })
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TransferEvent {
    Progress { file: String, done: u64, total: u64, files_done: usize },
    Skipped { name: String, reason: String },
    Finished { files: usize, bytes: u64 },
    Failed { message: String },
    /// Stopped on request; the file being copied at that moment was deleted (never left half done).
    Cancelled { files: usize, bytes: u64 },
}

/// Error used internally when a transfer is cancelled.
pub const CANCELLED: &str = "Cancelled.";

struct Progress<'a> {
    ch: &'a Channel<TransferEvent>,
    cancel: &'a std::sync::atomic::AtomicBool,
    total: u64,
    done: u64,
    files: usize,
    last: Instant,
    /// Skipped items (only the first SKIP_SHOWN are reported one by one).
    skipped: usize,
}

const SKIP_SHOWN: usize = 50;

/// Bytes copied by all transfers so far (the inactivity lock waits while transfers move data).
static MOVED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn bytes_moved() -> u64 {
    MOVED.load(std::sync::atomic::Ordering::Relaxed)
}

impl Progress<'_> {
    fn cancelled(&self) -> bool {
        self.cancel.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn check(&self) -> AppResult<()> {
        if self.cancelled() {
            Err(AppError::Other(CANCELLED.into()))
        } else {
            Ok(())
        }
    }

    /// Report a skipped item (a folder with thousands of unsafe names must not flood the window).
    fn skip(&mut self, name: String, reason: &str) {
        self.skipped += 1;
        if self.skipped <= SKIP_SHOWN {
            let _ = self.ch.send(TransferEvent::Skipped { name, reason: reason.into() });
        }
    }

    /// Progress, at most one event per 150 ms (the end is reported by `finish`).
    fn tick(&mut self, file: &str, n: u64) {
        self.done += n;
        MOVED.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
        if self.last.elapsed() > Duration::from_millis(150) {
            self.last = Instant::now();
            let _ = self.ch.send(TransferEvent::Progress { file: file.to_string(), done: self.done, total: self.total, files_done: self.files });
        }
    }
}

const CHUNK: usize = 128 * 1024;

/// Local folders reached through a symbolic link are not followed (avoids cycles).
fn is_linked_dir(p: &Path) -> bool {
    std::fs::symlink_metadata(p).map(|m| m.file_type().is_symlink()).unwrap_or(false) && p.is_dir()
}

/// Temporary name next to the destination: the destination is only replaced once the copy is
/// complete (a cancelled or failed transfer never destroys an existing file).
fn part_name(name: &str) -> String {
    format!(".{name}.cernux-part-{}", hex::encode(crate::vault::rand_bytes::<4>()))
}

/// Where a file being replaced waits until its replacement has its name.
fn old_name(name: &str) -> String {
    format!(".{name}.cernux-old-{}", hex::encode(crate::vault::rand_bytes::<4>()))
}

/// Rename that never replaces an existing item (except a case-only rename of the same file on
/// a case-insensitive file system).
pub fn rename_no_replace(a: &Path, b: &Path) -> std::io::Result<()> {
    let exists = std::io::Error::new(std::io::ErrorKind::AlreadyExists, "already exists");
    if std::fs::symlink_metadata(b).is_ok() {
        return if same_file(a, b) { std::fs::rename(a, b) } else { Err(exists) };
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::ffi::OsStrExt;
        let (ca, cb) = (std::ffi::CString::new(a.as_os_str().as_bytes())?, std::ffi::CString::new(b.as_os_str().as_bytes())?);
        // SAFETY: valid NUL-terminated paths; AT_FDCWD resolves them like rename(2).
        let r = unsafe { libc::renameat2(libc::AT_FDCWD, ca.as_ptr(), libc::AT_FDCWD, cb.as_ptr(), libc::RENAME_NOREPLACE) };
        if r == 0 {
            return Ok(());
        }
        let e = std::io::Error::last_os_error();
        // File systems without RENAME_NOREPLACE: fall back to the check above.
        if !matches!(e.raw_os_error(), Some(libc::EINVAL) | Some(libc::ENOSYS)) {
            return Err(e);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
        let wide = |p: &Path| p.as_os_str().encode_wide().chain(std::iter::once(0)).collect::<Vec<u16>>();
        let (wa, wb) = (wide(a), wide(b));
        // SAFETY: NUL-terminated wide strings; flags 0 = fail if the destination exists.
        return if unsafe { MoveFileExW(wa.as_ptr(), wb.as_ptr(), 0) } != 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) };
    }
    // No atomic "no replace" rename (macOS, or a file system without it): a hard link fails if
    // the name exists, then the old name goes. Folders, and file systems without hard links,
    // fall back to the checked rename above.
    #[cfg(unix)]
    if std::fs::symlink_metadata(a).is_ok_and(|m| m.is_file()) {
        match std::fs::hard_link(a, b) {
            Ok(()) => return std::fs::remove_file(a),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Err(e),
            Err(_) => {}
        }
    }
    #[allow(unreachable_code)]
    std::fs::rename(a, b)
}

/// Both paths name the same file (e.g. "a.txt" and "A.txt" on a case-insensitive file system).
fn same_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        matches!((std::fs::symlink_metadata(a), std::fs::symlink_metadata(b)), (Ok(x), Ok(y)) if x.dev() == y.dev() && x.ino() == y.ino())
    }
    #[cfg(not(unix))]
    {
        matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(x), Ok(y)) if x == y)
    }
}

fn local_size(p: &Path) -> u64 {
    if is_linked_dir(p) {
        return 0;
    }
    match std::fs::metadata(p) {
        Ok(m) if m.is_dir() => std::fs::read_dir(p).map(|rd| rd.flatten().map(|e| local_size(&e.path())).sum()).unwrap_or(0),
        Ok(m) => m.len(),
        Err(_) => 0,
    }
}

/// Upload local files/folders into `remote_dir`.
pub async fn upload(
    c: &SftpConn,
    locals: Vec<String>,
    remote_dir: &str,
    overwrite: bool,
    ch: &Channel<TransferEvent>,
    cancel: &std::sync::atomic::AtomicBool,
) -> AppResult<()> {
    // Walking big local trees is blocking file-system work.
    let l2 = locals.clone();
    let total = tokio::task::spawn_blocking(move || l2.iter().map(|l| local_size(Path::new(l))).sum()).await.unwrap_or(0);
    let mut prog = Progress { ch, cancel, total, done: 0, files: 0, last: Instant::now(), skipped: 0 };
    let r = upload_all(c, locals, remote_dir, overwrite, &mut prog).await;
    finish(r, &prog)
}

/// Last event of a transfer: finished, cancelled or failed (the error is returned too).
fn finish(r: AppResult<()>, prog: &Progress<'_>) -> AppResult<()> {
    if prog.skipped > SKIP_SHOWN {
        let _ = prog.ch.send(TransferEvent::Skipped { name: format!("... and {} more", prog.skipped - SKIP_SHOWN), reason: "skipped".into() });
    }
    match r {
        Ok(()) => {
            let _ = prog.ch.send(TransferEvent::Finished { files: prog.files, bytes: prog.done });
            Ok(())
        }
        Err(_) if prog.cancelled() => {
            let _ = prog.ch.send(TransferEvent::Cancelled { files: prog.files, bytes: prog.done });
            Ok(())
        }
        Err(e) => {
            let _ = prog.ch.send(TransferEvent::Failed { message: e.to_string() });
            Err(e)
        }
    }
}

async fn upload_all(c: &SftpConn, locals: Vec<String>, remote_dir: &str, overwrite: bool, prog: &mut Progress<'_>) -> AppResult<()> {
    for l in locals {
        prog.check()?;
        let src = PathBuf::from(crate::model::clean_path(&l).unwrap_or_default());
        let name = src.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        if !safe_name(&name) {
            continue;
        }
        upload_one(c, &src, &remote_join(remote_dir, &name), overwrite, prog).await?;
    }
    Ok(())
}

fn upload_one<'a>(
    c: &'a SftpConn,
    src: &'a Path,
    dst: &'a str,
    overwrite: bool,
    prog: &'a mut Progress<'_>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = AppResult<()>> + Send + 'a>> {
    Box::pin(async move {
        prog.check()?;
        let meta = tokio::fs::metadata(src).await.map_err(|_| AppError::invalid(format!("Cannot read {}", src.display())))?;
        let linked = tokio::fs::symlink_metadata(src).await.map(|m| m.file_type().is_symlink()).unwrap_or(false);
        if meta.is_dir() && linked {
            prog.skip(src.display().to_string(), "linked folder (not followed)");
            return Ok(());
        }
        if meta.is_dir() {
            if !c.sftp.try_exists(dst).await.unwrap_or(false) {
                c.sftp.create_dir(dst).await.map_err(|e| AppError::Other(format!("{dst}: {e}")))?;
            }
            let mut rd = tokio::fs::read_dir(src).await.map_err(|_| AppError::invalid(format!("Cannot open {}", src.display())))?;
            while let Ok(Some(e)) = rd.next_entry().await {
                let name = e.file_name().to_string_lossy().to_string();
                if safe_name(&name) {
                    upload_one(c, &e.path(), &remote_join(dst, &name), overwrite, prog).await?;
                }
            }
            return Ok(());
        }
        let existing = c.sftp.symlink_metadata(dst).await.ok();
        if !overwrite && existing.is_some() {
            prog.skip(dst.to_string(), "already exists");
            return Ok(());
        }
        let mut f = tokio::fs::File::open(src).await.map_err(|_| AppError::invalid(format!("Cannot read {}", src.display())))?;
        // Upload to a temporary name in the same folder, then rename over the destination.
        let (dir, name) = dst.rsplit_once('/').unwrap_or(("", dst));
        let tmp = if dir.is_empty() { part_name(name) } else { format!("{dir}/{}", part_name(name)) };
        let mut out = c.sftp.create(tmp.as_str()).await.map_err(|e| AppError::Other(format!("{dst}: {e}")))?;
        let mut buf = vec![0u8; CHUNK];
        let copied: AppResult<()> = async {
            loop {
                prog.check()?;
                let n = f.read(&mut buf).await.map_err(|_| AppError::Other(format!("Read error: {}", src.display())))?;
                if n == 0 {
                    break;
                }
                out.write_all(&buf[..n]).await.map_err(|e| AppError::Other(format!("{dst}: {e}")))?;
                prog.tick(dst, n as u64);
            }
            out.shutdown().await.map_err(|e| AppError::Other(format!("{dst}: {e}")))?;
            // Keep the permissions of the file being replaced (e.g. an executable script).
            if let Some(perm) = existing.as_ref().filter(|m| !m.file_type().is_symlink()).and_then(|m| m.permissions) {
                let attrs = russh_sftp::protocol::FileAttributes { permissions: Some(perm), ..Default::default() };
                let _ = c.sftp.set_metadata(tmp.as_str(), attrs).await;
            }
            // Replace: atomic where the server supports posix-rename. Otherwise the old file moves
            // aside, the new one takes its name, and the old one is removed only then (or comes
            // back if that failed): a failure never loses both. No overwrite: plain SFTP rename
            // fails if the name appeared meanwhile.
            let renamed = if overwrite { c.sftp.posix_rename(tmp.as_str(), dst).await.unwrap_or(false) } else { false };
            if !renamed {
                let err = |e: russh_sftp::client::error::Error| AppError::Other(format!("{dst}: {e}"));
                if overwrite && existing.as_ref().is_some_and(|m| !m.is_dir()) {
                    let old = if dir.is_empty() { old_name(name) } else { format!("{dir}/{}", old_name(name)) };
                    c.sftp.rename(dst, old.as_str()).await.map_err(err)?;
                    if let Err(e) = c.sftp.rename(tmp.as_str(), dst).await {
                        let _ = c.sftp.rename(old.as_str(), dst).await;
                        return Err(err(e));
                    }
                    let _ = c.sftp.remove_file(old.as_str()).await;
                } else {
                    c.sftp.rename(tmp.as_str(), dst).await.map_err(err)?;
                }
            }
            Ok(())
        }
        .await;
        if let Err(e) = copied {
            // Cancelled or failed: never leave a half-copied file behind.
            drop(out);
            let _ = c.sftp.remove_file(tmp.as_str()).await;
            return Err(e);
        }
        prog.files += 1;
        prog.tick(dst, 0);
        Ok(())
    })
}

/// Download remote files/folders into `local_dir`.
pub async fn download(
    c: &SftpConn,
    remotes: Vec<String>,
    local_dir: &str,
    overwrite: bool,
    ch: &Channel<TransferEvent>,
    cancel: &std::sync::atomic::AtomicBool,
) -> AppResult<()> {
    let mut prog = Progress { ch, cancel, total: 0, done: 0, files: 0, last: Instant::now(), skipped: 0 };
    let r = download_all(c, remotes, local_dir, overwrite, &mut prog).await;
    finish(r, &prog)
}

async fn download_all(c: &SftpConn, remotes: Vec<String>, local_dir: &str, overwrite: bool, prog: &mut Progress<'_>) -> AppResult<()> {
    let base = PathBuf::from(crate::model::clean_path(local_dir).ok_or_else(|| AppError::invalid("Invalid local folder."))?);
    if !base.is_dir() {
        return Err(AppError::invalid("The local folder does not exist."));
    }
    let root = std::fs::canonicalize(&base).map_err(|_| AppError::invalid("The local folder does not exist."))?;
    for r in remotes {
        prog.check()?;
        let name = remote_basename(&r);
        if !safe_local_name(&name) {
            continue;
        }
        let meta = c.sftp.symlink_metadata(r.as_str()).await.map_err(|e| AppError::Other(format!("{r}: {e}")))?;
        prog.total += if meta.file_type().is_dir() { 0 } else { meta.size.unwrap_or(0) };
        download_one(c, &r, &base.join(&name), &root, overwrite, prog).await?;
    }
    Ok(())
}

/// `dst` still goes into the chosen local folder `root` (canonical): a folder swapped for a link
/// during the transfer is not written through.
fn still_inside(root: &Path, dst: &Path) -> AppResult<()> {
    match dst.parent().and_then(|p| std::fs::canonicalize(p).ok()) {
        Some(p) if p.starts_with(root) => Ok(()),
        _ => Err(AppError::Other(format!("{}: the local folder changed during the transfer (a link?). Stopped.", dst.display()))),
    }
}

fn download_one<'a>(
    c: &'a SftpConn,
    src: &'a str,
    dst: &'a Path,
    root: &'a Path,
    overwrite: bool,
    prog: &'a mut Progress<'_>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = AppResult<()>> + Send + 'a>> {
    Box::pin(async move {
        prog.check()?;
        let meta = c.sftp.symlink_metadata(src).await.map_err(|e| AppError::Other(format!("{src}: {e}")))?;
        let ft = meta.file_type();
        if ft.is_symlink() {
            // Never follow remote links (they could point anywhere on the server).
            prog.skip(src.to_string(), "symbolic link (not followed)");
            return Ok(());
        }
        // Never write through a local link either (it could point outside the chosen folder).
        let local = tokio::fs::symlink_metadata(dst).await.ok();
        if local.as_ref().is_some_and(|m| m.file_type().is_symlink()) {
            prog.skip(dst.display().to_string(), "local symbolic link (not followed)");
            return Ok(());
        }
        if ft.is_dir() {
            match &local {
                Some(m) if m.is_dir() => {} // merge into the existing folder
                Some(_) => return Err(AppError::Other(format!("{} exists and is not a folder.", dst.display()))),
                None => {
                    still_inside(root, dst)?;
                    tokio::fs::create_dir(dst).await.map_err(|_| AppError::Other(format!("Cannot create {}", dst.display())))?
                }
            }
            let rd = c.sftp.read_dir(src).await.map_err(|e| AppError::Other(format!("{src}: {e}")))?;
            for e in rd {
                let name = e.file_name().to_string();
                if !safe_local_name(&name) {
                    prog.skip(name, "unsafe name");
                    continue;
                }
                if !e.file_type().is_dir() {
                    prog.total += e.metadata().size.unwrap_or(0);
                }
                download_one(c, &remote_join(src, &name), &dst.join(&name), root, overwrite, prog).await?;
            }
            return Ok(());
        }
        if !overwrite && local.is_some() {
            prog.skip(dst.display().to_string(), "already exists");
            return Ok(());
        }
        if local.as_ref().is_some_and(|m| m.is_dir()) {
            return Err(AppError::Other(format!("{} is a folder.", dst.display())));
        }
        let mut f = c.sftp.open(src).await.map_err(|e| AppError::Other(format!("{src}: {e}")))?;
        // Write to a new temporary file next to the destination (create_new: never opens an
        // existing file or link), then rename it into place once complete.
        let name = dst.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let tmp = dst.with_file_name(part_name(&name));
        still_inside(root, dst)?;
        let mut out = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .await
            .map_err(|_| AppError::Other(format!("Cannot write {}", dst.display())))?;
        let mut buf = vec![0u8; CHUNK];
        let copied: AppResult<()> = async {
            loop {
                prog.check()?;
                let n = f.read(&mut buf).await.map_err(|e| AppError::Other(format!("{src}: {e}")))?;
                if n == 0 {
                    break;
                }
                out.write_all(&buf[..n]).await.map_err(|_| AppError::Other(format!("Write error: {}", dst.display())))?;
                prog.tick(src, n as u64);
            }
            out.flush().await.map_err(|_| AppError::Other(format!("Write error: {}", dst.display())))?;
            out.sync_all().await.map_err(|_| AppError::Other(format!("Write error: {}", dst.display())))?;
            Ok(())
        }
        .await;
        drop(out);
        let placed = match copied {
            Ok(()) => {
                let (t, d, r) = (tmp.clone(), dst.to_path_buf(), root.to_path_buf());
                tokio::task::spawn_blocking(move || {
                    still_inside(&r, &d)?;
                    if overwrite { std::fs::rename(&t, &d) } else { rename_no_replace(&t, &d) }.map_err(|e| AppError::Other(format!("{}: {e}", d.display())))
                })
                .await
                .unwrap_or_else(|_| Err(AppError::Other("internal error".into())))
            }
            Err(e) => Err(e),
        };
        if let Err(e) = placed {
            // Cancelled or failed: the destination is untouched; drop the partial copy.
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(e);
        }
        prog.files += 1;
        prog.tick(src, 0);
        Ok(())
    })
}

/// Delete local files/folders of `dir` (names as listed): to the Recycle Bin / Trash, or
/// permanently (folders with their content; links are removed, never followed).
pub async fn delete_local(dir: &str, names: &[String], permanent: bool) -> AppResult<()> {
    let base = PathBuf::from(crate::model::clean_path(dir).ok_or_else(|| AppError::invalid("Invalid local folder."))?);
    if !base.is_dir() {
        return Err(AppError::invalid("The local folder does not exist."));
    }
    if names.is_empty() || names.len() > 10_000 {
        return Err(AppError::invalid("Nothing to delete."));
    }
    let mut paths = Vec::with_capacity(names.len());
    for n in names {
        if !safe_name(n) || n == "." || n.chars().any(|c| c.is_control()) {
            return Err(AppError::invalid("Invalid name."));
        }
        let p = base.join(n);
        if std::fs::symlink_metadata(&p).is_ok() {
            paths.push(p);
        }
    }
    tokio::task::spawn_blocking(move || -> AppResult<()> {
        if !permanent {
            return trash::delete_all(&paths).map_err(|e| AppError::Other(format!("Could not move to the recycle bin: {e}")));
        }
        for p in &paths {
            let m = std::fs::symlink_metadata(p).map_err(|_| AppError::Other(format!("Cannot read {}", p.display())))?;
            let r = if m.is_dir() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
            r.map_err(|e| AppError::Other(format!("{}: {e}", p.display())))?;
        }
        Ok(())
    })
    .await
    .map_err(|_| AppError::Other("internal error".into()))?
}

/// Remove a remote file, or a folder recursively (links are removed, never followed).
pub fn remove_remote<'a>(c: &'a SftpConn, path: &'a str) -> std::pin::Pin<Box<dyn std::future::Future<Output = AppResult<()>> + Send + 'a>> {
    Box::pin(async move {
        let meta = c.sftp.symlink_metadata(path).await.map_err(|e| AppError::Other(format!("{path}: {e}")))?;
        if meta.file_type().is_dir() {
            let rd = c.sftp.read_dir(path).await.map_err(|e| AppError::Other(format!("{path}: {e}")))?;
            for e in rd {
                let name = e.file_name().to_string();
                if safe_name(&name) {
                    remove_remote(c, &remote_join(path, &name)).await?;
                }
            }
            c.sftp.remove_dir(path).await.map_err(|e| AppError::Other(format!("{path}: {e}")))
        } else {
            c.sftp.remove_file(path).await.map_err(|e| AppError::Other(format!("{path}: {e}")))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_names_from_server_are_windows_safe() {
        for bad in ["a:b", "file.txt:stream", ".. ", "x.", "x ", "CON", "nul.txt", "com1", "LPT9.log", "a|b", "q?", "a\nb", "a*", "COM¹", "lpt³.txt", "CONIN$", "conout$.log"] {
            assert!(!safe_local_name(bad), "{bad:?}");
        }
        for ok in ["report.txt", "COM10", "console.log", ".bashrc", "a b"] {
            assert!(safe_local_name(ok), "{ok}");
        }
    }

    #[test]
    fn rejects_traversal_names() {
        for bad in ["..", ".", "", "../etc", "a/b", "a\\b", "C:", "c:evil", "x\0y"] {
            assert!(!safe_name(bad), "{bad:?}");
        }
        for ok in ["file.txt", ".bashrc", "my folder", "résumé.log"] {
            assert!(safe_name(ok), "{ok}");
        }
    }

    #[test]
    fn remote_paths() {
        assert_eq!(remote_join("/home/a", "f"), "/home/a/f");
        assert_eq!(remote_join("/", "f"), "/f");
        assert_eq!(remote_parent("/home/a/f"), "/home/a");
        assert_eq!(remote_parent("/home"), "/");
        assert_eq!(remote_basename("/home/a/dir/"), "dir");
    }

    #[test]
    fn local_listing_sorted_dirs_first() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("b.txt"), "x").unwrap();
        std::fs::create_dir(d.path().join("zdir")).unwrap();
        let l = list_local(&d.path().to_string_lossy()).unwrap();
        let names: Vec<_> = l.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["zdir", "b.txt"]);
    }

    #[test]
    fn local_rename_never_replaces_another_file() {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (d.path().join("a.txt"), d.path().join("A.txt"));
        std::fs::write(&a, "a").unwrap();
        std::fs::write(&b, "B").unwrap();
        let same = same_file(&a, &b); // case-insensitive file system: one file
        let r = rename_no_replace(&a, &b);
        if same {
            assert!(r.is_ok());
        } else {
            assert_eq!(r.unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
            assert_eq!(std::fs::read_to_string(&b).unwrap(), "B", "other file replaced");
            rename_no_replace(&a, &d.path().join("c.txt")).unwrap();
            assert!(!a.exists());
        }
    }

}
