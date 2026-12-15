//! Setting up an AI assistant (D43): the instructions shown in Settings for each kind of
//! assistant (with its key), and the Claude Desktop bundle (.mcpb: a zip with `manifest.json`
//! and a copy of this executable, started as `<copy> mcp`).

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::json;

use crate::model::{AiClient, AiKind};

use super::{bridge::KEY_ENV, defs};

/// The executable the assistant should start: this one (on Linux, the AppImage file rather than
/// its temporary mount).
pub fn exe_path() -> Option<PathBuf> {
    if cfg!(target_os = "linux") {
        if let Some(p) = std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_absolute() && p.is_file()) {
            return Some(p);
        }
    }
    std::env::current_exe().ok()
}

/// One step of the instructions: a sentence and, maybe, text to copy.
#[derive(Debug, Serialize)]
pub struct Step {
    pub text: String,
    pub code: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Setup {
    pub exe: String,
    pub steps: Vec<Step>,
    /// Claude Desktop: the .mcpb bundle can be saved.
    pub bundle: bool,
}

fn step(text: &str, code: Option<String>) -> Step {
    Step { text: text.into(), code }
}

/// A path for a terminal command: single quotes on Unix, double quotes on Windows (where a path
/// cannot contain `"`).
fn shell_path(p: &str) -> String {
    if cfg!(windows) {
        format!("\"{p}\"")
    } else {
        format!("'{}'", p.replace('\'', "'\\''"))
    }
}

fn pretty(v: serde_json::Value) -> String {
    serde_json::to_string_pretty(&v).unwrap_or_default()
}

/// The instructions for `c` with its key.
pub fn setup(c: &AiClient, key: &str) -> Option<Setup> {
    let exe = exe_path()?.to_string_lossy().to_string();
    let name = defs::SERVER_NAME;
    let server = json!({"command": exe, "args": ["mcp"], "env": {KEY_ENV: key}});
    let servers = pretty(json!({"mcpServers": {name: server}}));
    let mut bundle = false;
    let steps = match c.kind {
        // The leading space keeps the line (and its key) out of the history of most shells
        // (bash with ignorespace/ignoreboth, zsh with histignorespace).
        AiKind::ClaudeCode => vec![
            step("Run this once in a terminal (for every project of this user); it starts with a space, which keeps the key out of most shells' history:", Some(format!(
                " claude mcp add --transport stdio --scope user --env {KEY_ENV}={key} {name} -- {} mcp",
                shell_path(&exe)
            ))),
            step("Then start a new Claude Code session; /mcp lists the \"cernux\" tools.", None),
        ],
        AiKind::ClaudeDesktop => {
            bundle = true;
            vec![
                step("Save the extension below and open it in Claude Desktop, or merge this into claude_desktop_config.json (Settings › Developer › Edit Config) and restart Claude Desktop:", Some(servers)),
            ]
        }
        AiKind::Cursor => vec![step(
            "Merge this into ~/.cursor/mcp.json, then check Cursor's Settings › MCP:",
            Some(servers),
        )],
        AiKind::VsCode => vec![step(
            "In VS Code, run \"MCP: Open User Configuration\" and merge this into mcp.json:",
            Some(pretty(json!({"servers": {name: {"type": "stdio", "command": exe, "args": ["mcp"], "env": {KEY_ENV: key}}}}))),
        )],
        AiKind::GeminiCli => vec![step(
            "Merge this into ~/.gemini/settings.json, then restart Gemini CLI:",
            Some(servers),
        )],
        AiKind::Codex => {
            let q = |v: &str| serde_json::to_string(v).unwrap_or_default();
            vec![step(
                "Add this to ~/.codex/config.toml, then start Codex again:",
                Some(format!("[mcp_servers.{name}]\ncommand = {}\nargs = [\"mcp\"]\nenv = {{ {KEY_ENV} = {} }}", q(&exe), q(key))),
            )]
        }
        AiKind::Other => vec![step(
            &format!("Add Cernux as a local (stdio) MCP server: this program, with the argument \"mcp\" and its key in the environment variable {KEY_ENV}. In the common JSON format:"),
            Some(servers),
        )],
    };
    Some(Setup { exe, steps, bundle })
}

fn platform() -> &'static str {
    if cfg!(windows) {
        "win32"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    }
}

/// manifest.json of the bundle (MCPB manifest version 0.3), with the assistant's key.
pub fn manifest(server_file: &str, key: &str) -> serde_json::Value {
    let tools: Vec<serde_json::Value> = defs::tools()
        .as_array()
        .map(|a| a.iter().map(|t| json!({"name": t["name"], "description": t["description"]})).collect())
        .unwrap_or_default();
    json!({
        "manifest_version": "0.3",
        "name": defs::SERVER_NAME,
        "display_name": "Cernux",
        "version": env!("CARGO_PKG_VERSION"),
        "description": "Use your SSH servers through Cernux, as you allow for each server there.",
        "long_description": "Claude uses the SSH sessions open in Cernux on this computer, and can open one to a server saved there, as you allow for each server in Cernux (by default you are asked the first time). Commands run in a separate terminal tab named after this assistant, each approved unless you let them run without asking on that server; reading or typing in your tab are separate options (typing is always approved); becoming root is always approved, unless you set its tab to open as root on that server. Requires Cernux running and unlocked, with this assistant On in Settings › AI assistants. This bundle contains this assistant's key and a copy of the Cernux program: keep it private, and save it again after updating Cernux.",
        "author": {"name": "The Cernux authors", "url": "https://github.com/cernux/cernux"},
        "homepage": "https://github.com/cernux/cernux",
        "license": "GPL-3.0-or-later",
        "server": {
            "type": "binary",
            "entry_point": server_file,
            "mcp_config": {"command": format!("${{__dirname}}/{server_file}"), "args": ["mcp"], "env": {KEY_ENV: key}}
        },
        "tools": tools,
        "compatibility": {"platforms": [platform()]}
    })
}

/// Write the bundle to `dest` (it contains the assistant's key).
pub fn write_bundle(dest: &Path, key: &str) -> std::io::Result<()> {
    let exe = exe_path().ok_or_else(|| std::io::Error::other("cannot find the Cernux program"))?;
    let bin = std::fs::read(&exe)?;
    let server_file = if cfg!(windows) { "server/cernux-mcp.exe" } else { "server/cernux-mcp" };
    let manifest = serde_json::to_vec_pretty(&manifest(server_file, key)).map_err(std::io::Error::other)?;
    // A new file with an unpredictable name, readable only by the user (it holds the key): a
    // link or file planted at a predictable name in a shared folder is never written through.
    let name = dest.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let tmp = dest.with_file_name(format!(".{name}.{}.part", crate::model::new_id()));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let res = (|| {
        let mut f = std::io::BufWriter::new(opts.open(&tmp)?);
        write_zip(&mut f, &[("manifest.json", &manifest, 0o644), (server_file, &bin, 0o755)])?;
        f.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        std::fs::rename(&tmp, dest)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

fn crc32(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (i, t) in table.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
        *t = c;
    }
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc = table[((crc ^ b as u32) & 0xFF) as usize] ^ (crc >> 8);
    }
    !crc
}

/// A zip file with stored (uncompressed) entries: (name, data, Unix mode).
pub fn write_zip(out: &mut impl Write, files: &[(&str, &[u8], u32)]) -> std::io::Result<()> {
    let too_big = || std::io::Error::other("file too large for the bundle");
    let mut central = Vec::new();
    let mut offset: u32 = 0;
    for (name, data, mode) in files {
        let size = u32::try_from(data.len()).map_err(|_| too_big())?;
        let crc = crc32(data);
        let n = name.len() as u16;
        let mut h = Vec::with_capacity(30 + name.len());
        h.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        h.extend_from_slice(&20u16.to_le_bytes()); // version needed
        h.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 names
        h.extend_from_slice(&0u16.to_le_bytes()); // stored
        h.extend_from_slice(&0u16.to_le_bytes()); // time
        h.extend_from_slice(&0x0021u16.to_le_bytes()); // 1980-01-01
        h.extend_from_slice(&crc.to_le_bytes());
        h.extend_from_slice(&size.to_le_bytes());
        h.extend_from_slice(&size.to_le_bytes());
        h.extend_from_slice(&n.to_le_bytes());
        h.extend_from_slice(&0u16.to_le_bytes());
        h.extend_from_slice(name.as_bytes());
        out.write_all(&h)?;
        out.write_all(data)?;
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&((3u16 << 8) | 20).to_le_bytes()); // made by: Unix
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0x0800u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0x0021u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&n.to_le_bytes());
        central.extend_from_slice(&[0u8; 8]); // extra, comment, disk, internal attributes
        central.extend_from_slice(&((0o100000 | mode) << 16).to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
        offset = offset.checked_add(h.len() as u32).and_then(|o| o.checked_add(size)).ok_or_else(too_big)?;
    }
    let count = files.len() as u16;
    out.write_all(&central)?;
    let mut end = Vec::with_capacity(22);
    end.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    end.extend_from_slice(&[0u8; 4]);
    end.extend_from_slice(&count.to_le_bytes());
    end.extend_from_slice(&count.to_le_bytes());
    end.extend_from_slice(&(central.len() as u32).to_le_bytes());
    end.extend_from_slice(&offset.to_le_bytes());
    end.extend_from_slice(&0u16.to_le_bytes());
    out.write_all(&end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_and_zip_layout() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        let mut z = Vec::new();
        write_zip(&mut z, &[("manifest.json", b"{}", 0o644), ("server/x", b"bin", 0o755)]).unwrap();
        assert_eq!(&z[..4], b"PK\x03\x04");
        let eocd = &z[z.len() - 22..];
        assert_eq!(&eocd[..4], b"PK\x05\x06");
        assert_eq!(u16::from_le_bytes([eocd[10], eocd[11]]), 2);
        let cd_off = u32::from_le_bytes([eocd[16], eocd[17], eocd[18], eocd[19]]) as usize;
        assert_eq!(&z[cd_off..cd_off + 4], b"PK\x01\x02");
        // `unzip -t` / `python3 -m zipfile -t` accept it (checked in the build image when present).
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("t.zip");
        std::fs::write(&p, &z).unwrap();
        if let Ok(o) = std::process::Command::new("python3").args(["-m", "zipfile", "-t"]).arg(&p).output() {
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        }
    }

    #[test]
    fn manifest_has_the_required_fields() {
        let key = "k".repeat(64);
        let m = manifest("server/cernux-mcp", &key);
        for k in ["manifest_version", "name", "version", "description", "author", "server"] {
            assert!(!m[k].is_null(), "{k}");
        }
        assert_eq!(m["server"]["type"], "binary");
        assert_eq!(m["server"]["mcp_config"]["args"][0], "mcp");
        assert_eq!(m["server"]["mcp_config"]["env"][KEY_ENV], key);
        assert_eq!(m["tools"].as_array().unwrap().len(), defs::tools().as_array().unwrap().len());
    }

    #[test]
    fn setup_instructions_carry_the_key() {
        let key = "0123456789abcdef".repeat(4);
        let c = |kind| AiClient { id: "a".into(), name: "x".into(), kind, enabled: true };
        let code = |kind| setup(&c(kind), &key).unwrap().steps.iter().filter_map(|s| s.code.clone()).collect::<Vec<_>>().join("\n");
        let cc = code(AiKind::ClaudeCode);
        assert!(cc.starts_with(&format!(" claude mcp add --transport stdio --scope user --env CERNUX_AI_KEY={key} cernux -- ")) && cc.ends_with(" mcp"), "{cc}");
        for kind in [AiKind::ClaudeDesktop, AiKind::Cursor, AiKind::GeminiCli, AiKind::Other] {
            let j: serde_json::Value = serde_json::from_str(&code(kind)).unwrap();
            assert_eq!(j["mcpServers"]["cernux"]["args"][0], "mcp");
            assert_eq!(j["mcpServers"]["cernux"]["env"]["CERNUX_AI_KEY"], key);
        }
        let j: serde_json::Value = serde_json::from_str(&code(AiKind::VsCode)).unwrap();
        assert_eq!(j["servers"]["cernux"]["type"], "stdio");
        let t = code(AiKind::Codex);
        assert!(t.starts_with("[mcp_servers.cernux]\ncommand = \"") && t.contains(&format!("env = {{ CERNUX_AI_KEY = \"{key}\" }}")), "{t}");
        assert!(setup(&c(AiKind::ClaudeDesktop), &key).unwrap().bundle);
    }
}
