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
        let c = self.map().remove(id);
        if let Some(c) = c {
            let _ = c.sftp.close().await;
            if let Some(h) = c.handle.lock().await.take() {
                let _ = h.disconnect(russh::Disconnect::ByApplication, "", "en").await;
            }
        }
    }

    pub async fn close_all(&self) {
        let ids: Vec<String> = self.map().keys().cloned().collect();
        for id in ids {
            self.close(&id).await;
        }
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
        let reserved = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
            || ((stem.starts_with("COM") || stem.starts_with("LPT")) && stem.len() == 4 && stem.as_bytes()[3].is_ascii_digit());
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
    std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_else(|_| "/".into())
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

    fn tick(&mut self, file: &str, n: u64, force: bool) {
        self.done += n;
        if force || self.last.elapsed() > Duration::from_millis(150) {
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
    let total = locals.iter().map(|l| local_size(Path::new(l))).sum();
    let mut prog = Progress { ch, cancel, total, done: 0, files: 0, last: Instant::now() };
    let r = upload_all(c, locals, remote_dir, overwrite, &mut prog).await;
    finish(r, &prog)
}

/// Last event of a transfer: finished, cancelled or failed (the error is returned too).
fn finish(r: AppResult<()>, prog: &Progress<'_>) -> AppResult<()> {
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
        let meta = std::fs::metadata(src).map_err(|_| AppError::invalid(format!("Cannot read {}", src.display())))?;
        if meta.is_dir() && is_linked_dir(src) {
            let _ = prog.ch.send(TransferEvent::Skipped { name: src.display().to_string(), reason: "linked folder (not followed)".into() });
            return Ok(());
        }
        if meta.is_dir() {
            if !c.sftp.try_exists(dst).await.unwrap_or(false) {
                c.sftp.create_dir(dst).await.map_err(|e| AppError::Other(format!("{dst}: {e}")))?;
            }
            for e in std::fs::read_dir(src).map_err(|_| AppError::invalid(format!("Cannot open {}", src.display())))?.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if safe_name(&name) {
                    upload_one(c, &e.path(), &remote_join(dst, &name), overwrite, prog).await?;
                }
            }
            return Ok(());
        }
        if !overwrite && c.sftp.try_exists(dst).await.unwrap_or(false) {
            let _ = prog.ch.send(TransferEvent::Skipped { name: dst.to_string(), reason: "already exists".into() });
            return Ok(());
        }
        let mut f = tokio::fs::File::open(src).await.map_err(|_| AppError::invalid(format!("Cannot read {}", src.display())))?;
        let mut out = c.sftp.create(dst).await.map_err(|e| AppError::Other(format!("{dst}: {e}")))?;
        let mut buf = vec![0u8; CHUNK];
        loop {
            if prog.cancelled() {
                // Never leave a half-copied file behind.
                let _ = out.shutdown().await;
                drop(out);
                let _ = c.sftp.remove_file(dst).await;
                return Err(AppError::Other(CANCELLED.into()));
            }
            let n = f.read(&mut buf).await.map_err(|_| AppError::Other(format!("Read error: {}", src.display())))?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n]).await.map_err(|e| AppError::Other(format!("{dst}: {e}")))?;
            prog.tick(dst, n as u64, false);
        }
        out.shutdown().await.map_err(|e| AppError::Other(format!("{dst}: {e}")))?;
        prog.files += 1;
        prog.tick(dst, 0, true);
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
    let mut prog = Progress { ch, cancel, total: 0, done: 0, files: 0, last: Instant::now() };
    let r = download_all(c, remotes, local_dir, overwrite, &mut prog).await;
    finish(r, &prog)
}

async fn download_all(c: &SftpConn, remotes: Vec<String>, local_dir: &str, overwrite: bool, prog: &mut Progress<'_>) -> AppResult<()> {
    let base = PathBuf::from(crate::model::clean_path(local_dir).ok_or_else(|| AppError::invalid("Invalid local folder."))?);
    if !base.is_dir() {
        return Err(AppError::invalid("The local folder does not exist."));
    }
    for r in remotes {
        prog.check()?;
        let name = remote_basename(&r);
        if !safe_local_name(&name) {
            continue;
        }
        let meta = c.sftp.symlink_metadata(r.as_str()).await.map_err(|e| AppError::Other(format!("{r}: {e}")))?;
        prog.total += if meta.file_type().is_dir() { 0 } else { meta.size.unwrap_or(0) };
        download_one(c, &r, &base.join(&name), overwrite, prog).await?;
    }
    Ok(())
}

fn download_one<'a>(
    c: &'a SftpConn,
    src: &'a str,
    dst: &'a Path,
    overwrite: bool,
    prog: &'a mut Progress<'_>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = AppResult<()>> + Send + 'a>> {
    Box::pin(async move {
        prog.check()?;
        let meta = c.sftp.symlink_metadata(src).await.map_err(|e| AppError::Other(format!("{src}: {e}")))?;
        let ft = meta.file_type();
        if ft.is_symlink() {
            // Never follow remote links (they could point anywhere on the server).
            let _ = prog.ch.send(TransferEvent::Skipped { name: src.to_string(), reason: "symbolic link (not followed)".into() });
            return Ok(());
        }
        if ft.is_dir() {
            std::fs::create_dir_all(dst).map_err(|_| AppError::Other(format!("Cannot create {}", dst.display())))?;
            let rd = c.sftp.read_dir(src).await.map_err(|e| AppError::Other(format!("{src}: {e}")))?;
            for e in rd {
                let name = e.file_name().to_string();
                if !safe_local_name(&name) {
                    let _ = prog.ch.send(TransferEvent::Skipped { name, reason: "unsafe name".into() });
                    continue;
                }
                if !e.file_type().is_dir() {
                    prog.total += e.metadata().size.unwrap_or(0);
                }
                download_one(c, &remote_join(src, &name), &dst.join(&name), overwrite, prog).await?;
            }
            return Ok(());
        }
        if !overwrite && dst.exists() {
            let _ = prog.ch.send(TransferEvent::Skipped { name: dst.display().to_string(), reason: "already exists".into() });
            return Ok(());
        }
        let mut f = c.sftp.open(src).await.map_err(|e| AppError::Other(format!("{src}: {e}")))?;
        let mut out = tokio::fs::File::create(dst).await.map_err(|_| AppError::Other(format!("Cannot write {}", dst.display())))?;
        let mut buf = vec![0u8; CHUNK];
        loop {
            if prog.cancelled() {
                // Never leave a half-copied file behind.
                drop(out);
                let _ = tokio::fs::remove_file(dst).await;
                return Err(AppError::Other(CANCELLED.into()));
            }
            let n = f.read(&mut buf).await.map_err(|e| AppError::Other(format!("{src}: {e}")))?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n]).await.map_err(|_| AppError::Other(format!("Write error: {}", dst.display())))?;
            prog.tick(src, n as u64, false);
        }
        out.flush().await.ok();
        prog.files += 1;
        prog.tick(src, 0, true);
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
        for bad in ["a:b", "file.txt:stream", ".. ", "x.", "x ", "CON", "nul.txt", "com1", "LPT9.log", "a|b", "q?", "a\nb", "a*"] {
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
}
