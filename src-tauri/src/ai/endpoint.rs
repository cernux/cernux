//! The local endpoint between `cernux mcp` and the running app (D43).
//!
//! * Unix: a socket `mcp.sock` in the app's private data folder (mode 0700), itself 0600; both
//!   sides check that the other process runs as the same user (peer credentials), and the bridge
//!   that the socket file belongs to this user.
//! * Windows: the named pipe `\\.\pipe\cernux-mcp-<user SID>`, created with a DACL that gives
//!   access to this user only (the default one lets everybody read), as the first instance (a
//!   name taken by another process is never shared), remote clients refused; both sides check
//!   that the other process runs as this user.
//!
//! Any program the same user runs can still connect: it would only get what the user authorizes
//! in Cernux, tab by tab (documented in THREAT_MODEL.md).

use std::io;

use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncWrite};

/// Must match `identifier` in tauri.conf.json (the app's data folder name).
#[cfg_attr(not(unix), allow(dead_code))]
pub const IDENTIFIER: &str = "io.github.cernux.desktop";

/// Tests that set CERNUX_MCP_SOCKET run one at a time.
#[cfg(test)]
pub static ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

/// One newline-terminated message (without the newline); None at the end of the stream.
pub async fn read_line<R: AsyncBufRead + Unpin>(r: &mut R, max: usize) -> io::Result<Option<Vec<u8>>> {
    let mut buf = Vec::new();
    loop {
        let avail = r.fill_buf().await?;
        if avail.is_empty() {
            return Ok((!buf.is_empty()).then_some(buf));
        }
        if let Some(i) = avail.iter().position(|&b| b == b'\n') {
            buf.extend_from_slice(&avail[..i]);
            r.consume(i + 1);
            if buf.len() > max {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "message too large"));
            }
            return Ok(Some(buf));
        }
        let n = avail.len();
        buf.extend_from_slice(avail);
        r.consume(n);
        if buf.len() > max {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "message too large"));
        }
    }
}

fn untrusted() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, "untrusted endpoint")
}

#[cfg(unix)]
mod imp {
    use super::*;
    use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
    use std::path::{Path, PathBuf};

    fn uid() -> u32 {
        // SAFETY: getuid has no preconditions.
        unsafe { libc::getuid() }
    }

    /// Where the app listens (its data folder; `CERNUX_MCP_SOCKET` overrides it for tests). An
    /// assistant may start the bridge with its own XDG_DATA_HOME (VS Code installed as a snap
    /// does), while Cernux runs with the user's: the usual folder is tried too.
    fn client_path() -> Option<PathBuf> {
        if let Some(p) = std::env::var_os("CERNUX_MCP_SOCKET") {
            return Some(PathBuf::from(p));
        }
        let usual = dirs::home_dir().filter(|_| cfg!(target_os = "linux")).map(|h| h.join(".local/share"));
        first_socket(dirs::data_dir().into_iter().chain(usual))
    }

    /// The socket in the first of these data folders that has one (else the first one's, for the
    /// error).
    pub(super) fn first_socket(dirs: impl Iterator<Item = PathBuf>) -> Option<PathBuf> {
        let paths: Vec<PathBuf> = dirs.map(|d| d.join(IDENTIFIER).join("mcp.sock")).collect();
        paths.iter().find(|p| p.exists()).or_else(|| paths.first()).cloned()
    }

    pub struct Listener {
        inner: tokio::net::UnixListener,
        path: PathBuf,
    }

    impl Listener {
        pub fn bind(data_dir: &Path) -> io::Result<Self> {
            let path = data_dir.join("mcp.sock");
            if std::fs::symlink_metadata(&path).is_ok() {
                // Someone answers there: another Cernux (never taken over).
                if std::os::unix::net::UnixStream::connect(&path).is_ok() {
                    return Err(io::Error::new(io::ErrorKind::AddrInUse, "another program is already listening for AI assistants"));
                }
                std::fs::remove_file(&path)?;
            }
            let inner = tokio::net::UnixListener::bind(&path)?;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
            Ok(Listener { inner, path })
        }

        /// The next client running as this user (others are dropped).
        pub async fn accept(&mut self) -> io::Result<Box<dyn Stream>> {
            loop {
                let (s, _) = self.inner.accept().await?;
                if s.peer_cred().is_ok_and(|c| c.uid() == uid()) {
                    return Ok(Box::new(s));
                }
            }
        }
    }

    impl Drop for Listener {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }

    pub async fn connect() -> io::Result<Box<dyn Stream>> {
        let path = client_path().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no data folder"))?;
        let meta = std::fs::metadata(&path)?;
        // Only a socket of this user...
        if !meta.file_type().is_socket() || meta.uid() != uid() {
            return Err(untrusted());
        }
        let s = tokio::net::UnixStream::connect(&path).await?;
        // ...served by a process of this user (the path could have been swapped meanwhile).
        if s.peer_cred()?.uid() != uid() {
            return Err(untrusted());
        }
        Ok(Box::new(s))
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions};

    fn pipe_name() -> io::Result<String> {
        let sid = crate::winsec::current_user_sid().ok_or_else(|| io::Error::other("cannot read the user's SID"))?;
        Ok(format!(r"\\.\pipe\cernux-mcp-{sid}"))
    }

    pub struct Listener {
        name: String,
        sa: Box<crate::winsec::UserOnly>,
        next: NamedPipeServer,
    }

    fn create(name: &str, sa: &crate::winsec::UserOnly, first: bool) -> io::Result<NamedPipeServer> {
        let mut o = ServerOptions::new();
        o.first_pipe_instance(first).reject_remote_clients(true);
        // SAFETY: `sa.attrs` is a valid SECURITY_ATTRIBUTES whose descriptor outlives the call.
        unsafe { o.create_with_security_attributes_raw(name, &sa.attrs as *const _ as *mut std::ffi::c_void) }
    }

    impl Listener {
        pub fn bind(_data_dir: &Path) -> io::Result<Self> {
            let name = pipe_name()?;
            let sid = crate::winsec::current_user_sid().ok_or_else(|| io::Error::other("cannot read the user's SID"))?;
            let sa = crate::winsec::UserOnly::new(&sid).ok_or_else(|| io::Error::other("cannot build the pipe's security descriptor"))?;
            let next = create(&name, &sa, true).map_err(|e| {
                if e.kind() == io::ErrorKind::PermissionDenied {
                    io::Error::new(io::ErrorKind::AddrInUse, "another program is already listening for AI assistants")
                } else {
                    e
                }
            })?;
            Ok(Listener { name, sa, next })
        }

        pub async fn accept(&mut self) -> io::Result<Box<dyn Stream>> {
            loop {
                self.next.connect().await?;
                let fresh = create(&self.name, &self.sa, false)?;
                let s = std::mem::replace(&mut self.next, fresh);
                if crate::winsec::pipe_client_is_current_user(s.as_raw_handle()) {
                    return Ok(Box::new(s));
                }
            }
        }
    }

    pub async fn connect() -> io::Result<Box<dyn Stream>> {
        let name = pipe_name()?;
        let mut tries = 0;
        let s = loop {
            match ClientOptions::new().open(&name) {
                Ok(s) => break s,
                // All instances busy (another client connecting): retry briefly.
                Err(e) if e.raw_os_error() == Some(231) && tries < 20 => {
                    tries += 1;
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                }
                Err(e) => return Err(e),
            }
        };
        if !crate::winsec::pipe_server_is_current_user(s.as_raw_handle()) {
            return Err(untrusted());
        }
        Ok(Box::new(s))
    }
}

pub use imp::{connect, Listener};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifier_matches_the_app() {
        let conf: serde_json::Value = serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
        assert_eq!(conf["identifier"], IDENTIFIER);
    }

    #[tokio::test]
    async fn lines_are_limited() {
        let data = b"{\"a\":1}\n{\"b\":2}\nlast".to_vec();
        let mut r = tokio::io::BufReader::new(&data[..]);
        assert_eq!(read_line(&mut r, 100).await.unwrap().unwrap(), b"{\"a\":1}");
        assert_eq!(read_line(&mut r, 100).await.unwrap().unwrap(), b"{\"b\":2}");
        assert_eq!(read_line(&mut r, 100).await.unwrap().unwrap(), b"last");
        assert!(read_line(&mut r, 100).await.unwrap().is_none());
        let big = vec![b'x'; 300];
        let mut r = tokio::io::BufReader::new(&big[..]);
        assert!(read_line(&mut r, 100).await.is_err());
    }

    #[cfg(unix)]
    #[test]
    fn the_socket_is_found_when_the_assistant_changed_the_data_folder() {
        let d = tempfile::tempdir().unwrap();
        let (snap, usual) = (d.path().join("snap"), d.path().join("usual"));
        let dirs = || [snap.clone(), usual.clone()].into_iter();
        assert_eq!(imp::first_socket(dirs()), Some(snap.join(IDENTIFIER).join("mcp.sock")), "none: the first, for the error");
        std::fs::create_dir_all(usual.join(IDENTIFIER)).unwrap();
        std::fs::write(usual.join(IDENTIFIER).join("mcp.sock"), b"").unwrap();
        assert_eq!(imp::first_socket(dirs()), Some(usual.join(IDENTIFIER).join("mcp.sock")));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn unix_endpoint_round_trip() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let _env = ENV_LOCK.lock().await;
        let d = tempfile::tempdir().unwrap();
        let mut l = Listener::bind(d.path()).unwrap();
        let path = d.path().join("mcp.sock");
        let mode = std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&path).unwrap().permissions());
        assert_eq!(mode & 0o777, 0o600);
        std::env::set_var("CERNUX_MCP_SOCKET", &path);
        let server = tokio::spawn(async move {
            let mut s = l.accept().await.unwrap();
            let mut b = [0u8; 4];
            s.read_exact(&mut b).await.unwrap();
            s.write_all(&b).await.unwrap();
            l
        });
        let mut c = connect().await.unwrap();
        c.write_all(b"ping").await.unwrap();
        let mut b = [0u8; 4];
        c.read_exact(&mut b).await.unwrap();
        assert_eq!(&b, b"ping");
        let l = server.await.unwrap();
        // A second app may not take it over.
        assert_eq!(Listener::bind(d.path()).err().map(|e| e.kind()), Some(io::ErrorKind::AddrInUse));
        drop(l);
        assert!(!path.exists(), "socket removed when the listener stops");
    }
}
