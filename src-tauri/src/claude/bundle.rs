//! Claude setup (D43): the commands shown in Settings and the Claude Desktop bundle (.mcpb: a
//! zip with `manifest.json` and a copy of this executable, started as `<copy> mcp`).

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::json;

use super::defs;

/// The executable Claude should start: this one (on Linux, the AppImage file rather than its
/// temporary mount).
pub fn exe_path() -> Option<PathBuf> {
    if cfg!(target_os = "linux") {
        if let Some(p) = std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_absolute() && p.is_file()) {
            return Some(p);
        }
    }
    std::env::current_exe().ok()
}

#[derive(Serialize)]
pub struct Setup {
    pub exe: String,
    /// For Claude Code (a terminal command).
    pub claude_code: String,
    /// For Claude Desktop's claude_desktop_config.json.
    pub desktop_json: String,
}

pub fn setup() -> Option<Setup> {
    let exe = exe_path()?.to_string_lossy().to_string();
    let desktop = json!({"mcpServers": {defs::SERVER_NAME: {"command": exe, "args": ["mcp"]}}});
    Some(Setup {
        claude_code: format!("claude mcp add --scope user {} -- \"{}\" mcp", defs::SERVER_NAME, exe),
        desktop_json: serde_json::to_string_pretty(&desktop).unwrap_or_default(),
        exe,
    })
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

/// manifest.json of the bundle (MCPB manifest version 0.3).
pub fn manifest(server_file: &str) -> serde_json::Value {
    let tools: Vec<serde_json::Value> = defs::tools()
        .as_array()
        .map(|a| a.iter().map(|t| json!({"name": t["name"], "description": t["description"]})).collect())
        .unwrap_or_default();
    json!({
        "manifest_version": "0.3",
        "name": defs::SERVER_NAME,
        "display_name": "Cernux",
        "version": env!("CARGO_PKG_VERSION"),
        "description": "Use the SSH sessions open in Cernux: each session authorized by you in Cernux, commands approved there.",
        "long_description": "Claude reaches only the SSH sessions open in the Cernux app on this computer, after you authorize each one in Cernux. Commands run in a separate \"Claude\" terminal tab, approved one by one unless you allow a host to run them freely; reading or typing in your own tab are separate options (typing is always approved). Requires Cernux running, unlocked, with Settings > Claude > \"Allow Claude to connect\" on. This bundle contains a copy of the Cernux program: set it up again after updating Cernux.",
        "author": {"name": "The Cernux authors", "url": "https://github.com/cernux/cernux"},
        "homepage": "https://github.com/cernux/cernux",
        "license": "GPL-3.0-or-later",
        "server": {
            "type": "binary",
            "entry_point": server_file,
            "mcp_config": {"command": format!("${{__dirname}}/{server_file}"), "args": ["mcp"]}
        },
        "tools": tools,
        "compatibility": {"platforms": [platform()]}
    })
}

/// Write the bundle to `dest`.
pub fn write_bundle(dest: &Path) -> std::io::Result<()> {
    let exe = exe_path().ok_or_else(|| std::io::Error::other("cannot find the Cernux program"))?;
    let bin = std::fs::read(&exe)?;
    let server_file = if cfg!(windows) { "server/cernux-mcp.exe" } else { "server/cernux-mcp" };
    let manifest = serde_json::to_vec_pretty(&manifest(server_file)).map_err(std::io::Error::other)?;
    let tmp = dest.with_extension("mcpb.part");
    let res = (|| {
        let mut f = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
        write_zip(&mut f, &[("manifest.json", &manifest, 0o644), (server_file, &bin, 0o755)])?;
        f.into_inner().map_err(|e| e.into_error())?.sync_all()
    })();
    match res {
        Ok(()) => std::fs::rename(&tmp, dest),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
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
        let m = manifest("server/cernux-mcp");
        for k in ["manifest_version", "name", "version", "description", "author", "server"] {
            assert!(!m[k].is_null(), "{k}");
        }
        assert_eq!(m["server"]["type"], "binary");
        assert_eq!(m["server"]["mcp_config"]["args"][0], "mcp");
        assert_eq!(m["tools"].as_array().unwrap().len(), defs::tools().as_array().unwrap().len());
        let s = setup().unwrap();
        assert!(s.claude_code.starts_with("claude mcp add --scope user cernux -- \"") && s.claude_code.ends_with("\" mcp"));
        let j: serde_json::Value = serde_json::from_str(&s.desktop_json).unwrap();
        assert_eq!(j["mcpServers"]["cernux"]["args"][0], "mcp");
    }
}
