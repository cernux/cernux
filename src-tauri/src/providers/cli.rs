//! Running a password manager's official command-line tool (1Password `op`, Passbolt
//! `passbolt`) with the same rules as the Bitwarden connector:
//! * no shell; arguments are passed as a list and never contain a secret;
//! * a clean environment (only what the tool needs to run and reach its app or server);
//! * secrets only on standard input or in the child's own environment;
//! * a private working folder per password manager (deleted on lock), never the user's own
//!   configuration;
//! * a timeout that ends the tool (and its children on Windows).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use zeroize::Zeroizing;

/// Variables the tools need to run, find their files and reach the desktop app (1Password's
/// integration uses the session bus / user runtime folder on Linux).
const PASSTHROUGH_ENV: &[&str] = &[
    "PATH", "HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "SystemRoot", "SYSTEMROOT", "windir", "TEMP", "TMP", "TMPDIR",
    "PATHEXT", "ComSpec", "LANG", "LC_ALL", "USER", "USERNAME", "LOGNAME", "XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS",
    "DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY", "HTTPS_PROXY", "HTTP_PROXY", "NO_PROXY", "https_proxy", "http_proxy", "no_proxy",
    "SSL_CERT_FILE", "SSL_CERT_DIR",
];

pub struct CliOut {
    pub stdout: Zeroizing<Vec<u8>>,
    pub stderr: String,
    pub ok: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliErr {
    NotInstalled,
    Timeout,
    Failed(String),
}

/// Candidate executables: the configured path (a file, or a folder containing the tool), then
/// PATH, then usual install folders that are missing from PATH when the app is started from a
/// desktop menu.
pub fn executables(names: &[&str], configured: Option<&str>) -> Vec<String> {
    if let Some(p) = configured {
        let path = Path::new(p);
        if path.is_dir() {
            return names.iter().map(|n| path.join(n).to_string_lossy().to_string()).collect();
        }
        return vec![p.to_string()];
    }
    let mut v: Vec<String> = names.iter().map(|n| n.to_string()).collect();
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(h) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from) {
        for d in [".local/bin", "go/bin", "bin"] {
            dirs.push(h.join(d));
        }
    }
    for d in ["/usr/local/bin", "/usr/bin", "/snap/bin", "/opt/homebrew/bin", "/opt/1Password"] {
        dirs.push(d.into());
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        dirs.push(local.join("Microsoft").join("WinGet").join("Links"));
        dirs.push(local.join("Programs").join("1Password CLI"));
    }
    if let Some(pf) = std::env::var_os("ProgramFiles").map(PathBuf::from) {
        dirs.push(pf.join("1Password CLI"));
        dirs.push(pf.join("Passbolt"));
    }
    for d in dirs {
        for n in names {
            let f = d.join(n);
            if f.is_file() {
                v.push(f.to_string_lossy().to_string());
            }
        }
    }
    v.dedup();
    v
}

/// One of `names` is installed: on the PATH or in the usual folders `executables` looks in.
/// Looks at files only (nothing is run).
pub fn installed(names: &[&str]) -> bool {
    let on_path = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| names.iter().any(|n| d.join(n).is_file())))
        .unwrap_or(false);
    on_path || executables(names, None).iter().any(|p| Path::new(p).is_absolute() && Path::new(p).is_file())
}

/// The configured path must be the tool, not something else picked by mistake.
pub fn check_cli_path(p: &str, tool: &str) -> Result<(), String> {
    if p.chars().any(|c| c.is_control()) || p.len() > 1024 {
        return Err(format!("Invalid path to {tool}."));
    }
    if crate::model::is_certificate_path(p) {
        return Err(format!("\"{p}\" is a certificate, not {tool}."));
    }
    let path = Path::new(p);
    if !path.exists() {
        return Err(format!("{tool} was not found at \"{p}\"."));
    }
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if cfg!(windows) && path.is_file() && ext != "exe" {
        return Err(format!("\"{p}\" is not a program (expected {tool}.exe)."));
    }
    Ok(())
}

/// Run the tool. `env`: extra variables for the child only; `input`: written to its standard input.
pub async fn run(exes: &[String], args: &[&str], env: &[(&str, &std::ffi::OsStr)], input: Option<&[u8]>, cwd: &Path, timeout: Duration) -> Result<CliOut, CliErr> {
    for exe in exes {
        let mut cmd = tokio::process::Command::new(exe);
        cmd.args(args)
            .env_clear()
            .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .current_dir(cwd)
            .kill_on_drop(true);
        for k in PASSTHROUGH_ENV {
            if let Some(v) = std::env::var_os(k) {
                cmd.env(k, v);
            }
        }
        for (k, v) in env {
            cmd.env(k, v);
        }
        #[cfg(windows)]
        {
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            cmd.env("NoDefaultCurrentDirectoryInExePath", "1");
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(CliErr::Failed(format!("could not start '{exe}': {e}"))),
        };
        if let (Some(data), Some(mut stdin)) = (input, child.stdin.take()) {
            use tokio::io::AsyncWriteExt;
            // A tool that exits without reading is not an error here; its answer tells.
            let _ = stdin.write_all(data).await;
            drop(stdin);
        }
        #[cfg(windows)]
        let pid = child.id();
        let out = match tokio::time::timeout(timeout, child.wait_with_output()).await {
            Ok(r) => r.map_err(|e| CliErr::Failed(e.to_string()))?,
            Err(_) => {
                #[cfg(windows)]
                if let Some(pid) = pid {
                    super::bitwarden::kill_tree(pid);
                }
                return Err(CliErr::Timeout);
            }
        };
        return Ok(CliOut { stdout: Zeroizing::new(out.stdout), stderr: String::from_utf8_lossy(&out.stderr).to_string(), ok: out.status.success() });
    }
    Err(CliErr::NotInstalled)
}

/// First meaningful line of a tool's error output (never stdout, which may hold secrets).
pub fn first_line(s: &str) -> String {
    s.lines()
        .map(str::trim)
        .map(|l| l.trim_start_matches("[ERROR]").trim_start_matches("Error:").trim())
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .chars()
        .take(240)
        .collect()
}
