//! One-time move from the app's former name (D35): "SSH Client", identifier
//! `io.github.sshclient.desktop`. Its data folder sits next to Cernux's (same parent: %APPDATA%,
//! ~/.local/share, ~/Library/Application Support). On the first start of Cernux the encrypted
//! vault and the window positions are COPIED from it; the old folder is never modified, so an
//! installed SSH Client keeps working and uninstalling it (even with "delete application data")
//! cannot touch Cernux's data. Checked once: a marker file records it, so resetting Cernux later
//! never brings the old data back.

use std::fs;
use std::path::Path;

use crate::vault;

pub const LEGACY_IDENTIFIER: &str = "io.github.sshclient.desktop";
const MARKER: &str = "legacy-import.done";
const FILES: [&str; 2] = [vault::VAULT_FILE, "window-state.json"];

/// Returns true when data was copied (shown once on the unlock screen).
pub fn import(new_dir: &Path) -> bool {
    let Some(old_dir) = new_dir.parent().map(|p| p.join(LEGACY_IDENTIFIER)) else { return false };
    if old_dir == new_dir || new_dir.join(MARKER).exists() {
        return false;
    }
    let copied = if !vault::exists(new_dir) && vault::exists(&old_dir) {
        match copy(&old_dir, new_dir) {
            Ok(()) => true,
            Err(e) => {
                // Not marked: tried again on the next start.
                eprintln!("Could not copy the data of SSH Client ({}): {e}", old_dir.display());
                return false;
            }
        }
    } else {
        false
    };
    let _ = vault::atomic_write(&new_dir.join(MARKER), LEGACY_IDENTIFIER.as_bytes());
    copied
}

fn copy(old_dir: &Path, new_dir: &Path) -> std::io::Result<()> {
    for name in FILES {
        let (src, dst) = (old_dir.join(name), new_dir.join(name));
        if !src.is_file() || dst.exists() {
            continue;
        }
        let bytes = fs::read(&src)?;
        // Same guarantees as every vault write: 0600, fsync, atomic rename.
        vault::atomic_write(&dst, &bytes).map_err(|e| std::io::Error::other(e.to_string()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dirs() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let old = root.path().join(LEGACY_IDENTIFIER);
        let new = root.path().join("io.github.cernux.desktop");
        fs::create_dir_all(&old).unwrap();
        fs::create_dir_all(&new).unwrap();
        (root, old, new)
    }

    #[test]
    fn copies_once_and_leaves_the_old_folder_alone() {
        let (_root, old, new) = dirs();
        fs::write(old.join(vault::VAULT_FILE), b"{\"vault\":1}").unwrap();
        fs::write(old.join("window-state.json"), b"{}").unwrap();
        fs::write(old.join("other.txt"), b"x").unwrap();
        assert!(import(&new));
        assert_eq!(fs::read(new.join(vault::VAULT_FILE)).unwrap(), b"{\"vault\":1}");
        assert_eq!(fs::read(new.join("window-state.json")).unwrap(), b"{}");
        assert!(!new.join("other.txt").exists());
        assert!(old.join(vault::VAULT_FILE).exists() && old.join("window-state.json").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(new.join(vault::VAULT_FILE)).unwrap().permissions().mode() & 0o777, 0o600);
        }
        // Reset in Cernux, then restart: the old data does not come back.
        fs::remove_file(new.join(vault::VAULT_FILE)).unwrap();
        assert!(!import(&new));
        assert!(!new.join(vault::VAULT_FILE).exists());
    }

    #[test]
    fn never_overwrites_cernux_data() {
        let (_root, old, new) = dirs();
        fs::write(old.join(vault::VAULT_FILE), b"old").unwrap();
        fs::write(new.join(vault::VAULT_FILE), b"new").unwrap();
        assert!(!import(&new));
        assert_eq!(fs::read(new.join(vault::VAULT_FILE)).unwrap(), b"new");
        assert!(new.join(MARKER).exists());
    }

    #[test]
    fn nothing_to_import() {
        let (_root, old, new) = dirs();
        fs::remove_dir(&old).unwrap();
        assert!(!import(&new));
        assert!(new.join(MARKER).exists());
    }
}
