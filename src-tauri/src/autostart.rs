//! "Start Cernux when I sign in to this computer" (D52): the system's own per-user list, no
//! administrator rights. Kept there and not in the vault: it belongs to this computer, and must
//! be known before the vault is unlocked.
//!
//! * Windows: `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, value "Cernux" (the
//!   installer's uninstaller removes a value with the product's name).
//! * macOS: a LaunchAgent in `~/Library/LaunchAgents`.
//! * Linux: a desktop entry in `~/.config/autostart` (XDG).

use std::path::PathBuf;

use crate::error::{AppError, AppResult};

fn failed(e: impl std::fmt::Display) -> AppError {
    AppError::Other(format!("Could not change what starts with this computer: {e}"))
}

/// The program to start: the AppImage itself, not the copy mounted while it runs.
fn program() -> AppResult<PathBuf> {
    #[cfg(target_os = "linux")]
    if let Some(p) = std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_absolute() && p.is_file()) {
        return Ok(p);
    }
    let p = std::env::current_exe().map_err(failed)?;
    // Linux names a program replaced by an update since it started "... (deleted)".
    #[cfg(target_os = "linux")]
    if let Some(s) = p.to_str().and_then(|s| s.strip_suffix(" (deleted)")) {
        return Ok(PathBuf::from(s));
    }
    Ok(p)
}

fn program_text() -> AppResult<String> {
    let p = program()?;
    let s = p.to_str().ok_or_else(|| failed("the program's path has unusual characters"))?;
    if s.chars().any(char::is_control) {
        return Err(failed("the program's path has unusual characters"));
    }
    Ok(s.to_string())
}

/// One argument of a desktop entry's `Exec` (quoted, with field codes and escapes neutralised).
#[cfg(any(target_os = "linux", test))]
fn desktop_exec(path: &str) -> String {
    let mut q = String::from("\"");
    for c in path.chars() {
        match c {
            // The value is unescaped once as a string, then once more as a quoted argument.
            '\\' => q.push_str("\\\\\\\\"),
            '"' | '`' | '$' => {
                q.push_str("\\\\");
                q.push(c);
            }
            '%' => q.push_str("%%"),
            c => q.push(c),
        }
    }
    q.push('"');
    q
}

#[cfg(any(target_os = "macos", test))]
fn xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

#[cfg(unix)]
mod imp {
    use super::*;

    #[cfg(target_os = "macos")]
    fn file() -> AppResult<PathBuf> {
        Ok(dirs::home_dir().ok_or_else(|| failed("no home folder"))?.join("Library/LaunchAgents/io.github.cernux.desktop.plist"))
    }

    #[cfg(target_os = "macos")]
    fn content(program: &str) -> String {
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n\t<key>Label</key>\n\t<string>io.github.cernux.desktop</string>\n\t<key>ProgramArguments</key>\n\t<array>\n\t\t<string>{}</string>\n\t</array>\n\t<key>RunAtLoad</key>\n\t<true/>\n\t<key>ProcessType</key>\n\t<string>Interactive</string>\n</dict>\n</plist>\n",
            xml(program)
        )
    }

    #[cfg(not(target_os = "macos"))]
    fn file() -> AppResult<PathBuf> {
        Ok(dirs::config_dir().ok_or_else(|| failed("no configuration folder"))?.join("autostart/io.github.cernux.desktop.desktop"))
    }

    #[cfg(not(target_os = "macos"))]
    fn content(program: &str) -> String {
        format!("[Desktop Entry]\nType=Application\nName=Cernux\nComment=Where hosts meet credentials.\nExec={}\nTerminal=false\n", desktop_exec(program))
    }

    pub fn enabled() -> bool {
        file().is_ok_and(|f| f.is_file())
    }

    pub fn set(on: bool) -> AppResult<()> {
        let f = file()?;
        if !on {
            return match std::fs::remove_file(&f) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(failed(e)),
                _ => Ok(()),
            };
        }
        if let Some(d) = f.parent() {
            std::fs::create_dir_all(d).map_err(failed)?;
        }
        std::fs::write(&f, content(&program_text()?)).map_err(failed)
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ};

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }
    fn key() -> Vec<u16> {
        wide("Software\\Microsoft\\Windows\\CurrentVersion\\Run")
    }

    pub fn enabled() -> bool {
        let (k, n) = (key(), wide("Cernux"));
        // SAFETY: NUL-terminated strings that outlive the call; no buffer is asked for.
        unsafe {
            RegGetValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) == ERROR_SUCCESS
        }
    }

    pub fn set(on: bool) -> AppResult<()> {
        let (k, n) = (key(), wide("Cernux"));
        let r = if on {
            let v = wide(&format!("\"{}\"", program_text()?));
            // SAFETY: as above; the size is the value's, in bytes, with its NUL.
            unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr(), REG_SZ, v.as_ptr().cast(), (v.len() * 2) as u32) }
        } else {
            // SAFETY: as above.
            match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr()) } {
                ERROR_FILE_NOT_FOUND => ERROR_SUCCESS,
                r => r,
            }
        };
        if r == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(failed(std::io::Error::from_raw_os_error(r as i32)))
        }
    }
}

pub use imp::{enabled, set};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_escaped() {
        assert_eq!(desktop_exec("/opt/My Apps/Cernux.AppImage"), "\"/opt/My Apps/Cernux.AppImage\"");
        assert_eq!(desktop_exec("/a/100%$x"), "\"/a/100%%\\\\$x\"");
        assert_eq!(xml("/A & B/<x>"), "/A &amp; B/&lt;x&gt;");
    }
}
