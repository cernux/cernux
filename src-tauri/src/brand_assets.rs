//! Generator of the official bundle icons (scripts/gen-brand-assets.sh, D35), not part of the app:
//!   BRAND_OUT=<dir> cargo test --lib brand_assets -- --ignored
//! Official palette and geometry (brand/cernux-icon.svg). Sizes up to ~90 px use the optical
//! stroke weight of the native icons (brand::optical) so the antlers stay visible in Explorer,
//! menus and docks; the macOS .icns keeps Apple's icon-grid margin, like the Dock icon.

use crate::brand::{icon_svg, optical, render_png, MACOS_MARGIN, OFFICIAL};

/// Official icon, `size` pixels, artwork inside `margin` (fraction of the size on each side).
fn png(size: u32, margin: f32) -> Vec<u8> {
    let drawn = (size as f32 * (1.0 - 2.0 * margin)).round() as u32;
    render_png(&optical(&icon_svg(&OFFICIAL), drawn), size, margin).expect("render")
}

/// Windows .ico with PNG frames (Windows Vista and later).
fn ico(sizes: &[u32]) -> Vec<u8> {
    let frames: Vec<(u32, Vec<u8>)> = sizes.iter().map(|&s| (s, png(s, 0.0))).collect();
    let mut out = vec![];
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&(frames.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * frames.len() as u32;
    for (s, data) in &frames {
        let dim = if *s >= 256 { 0 } else { *s as u8 };
        out.extend_from_slice(&[dim, dim, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += data.len() as u32;
    }
    for (_, data) in &frames {
        out.extend_from_slice(data);
    }
    out
}

/// macOS .icns with PNG entries.
fn icns() -> Vec<u8> {
    let entries: [(&[u8; 4], u32); 11] = [
        (b"icp4", 16),
        (b"icp5", 32),
        (b"icp6", 64),
        (b"ic07", 128),
        (b"ic08", 256),
        (b"ic09", 512),
        (b"ic10", 1024),
        (b"ic11", 32),
        (b"ic12", 64),
        (b"ic13", 256),
        (b"ic14", 512),
    ];
    let mut body = vec![];
    for (kind, size) in entries {
        let data = png(size, MACOS_MARGIN);
        body.extend_from_slice(kind);
        body.extend_from_slice(&(data.len() as u32 + 8).to_be_bytes());
        body.extend_from_slice(&data);
    }
    let mut out = b"icns".to_vec();
    out.extend_from_slice(&(body.len() as u32 + 8).to_be_bytes());
    out.extend_from_slice(&body);
    out
}

#[test]
fn ico_and_icns_are_well_formed() {
    let i = ico(&[16, 256]);
    assert_eq!(&i[..6], &[0, 0, 1, 0, 2, 0]);
    assert_eq!(i[6], 16);
    assert_eq!(i[22], 0, "256 px is written as 0");
    let first = u32::from_le_bytes(i[18..22].try_into().unwrap()) as usize;
    assert_eq!(&i[first..first + 4], b"\x89PNG");
    let m = icns();
    assert_eq!(&m[..4], b"icns");
    assert_eq!(u32::from_be_bytes(m[4..8].try_into().unwrap()) as usize, m.len());
    assert_eq!(&m[8..12], b"icp4");
}

#[test]
#[ignore]
fn generate_bundle_icons() {
    let dir = std::path::PathBuf::from(std::env::var("BRAND_OUT").expect("BRAND_OUT"));
    let write = |name: &str, data: Vec<u8>| std::fs::write(dir.join(name), data).expect(name);
    for (name, size) in [
        ("32x32.png", 32),
        ("64x64.png", 64),
        ("128x128.png", 128),
        ("128x128@2x.png", 256),
        ("icon.png", 512),
        // Windows Store logos (not used by the NSIS/MSI installers; kept in the official look).
        ("Square30x30Logo.png", 30),
        ("Square44x44Logo.png", 44),
        ("Square71x71Logo.png", 71),
        ("Square89x89Logo.png", 89),
        ("Square107x107Logo.png", 107),
        ("Square142x142Logo.png", 142),
        ("Square150x150Logo.png", 150),
        ("Square284x284Logo.png", 284),
        ("Square310x310Logo.png", 310),
        ("StoreLogo.png", 50),
    ] {
        write(name, png(size, 0.0));
    }
    write("icon.ico", ico(&[16, 20, 24, 32, 40, 48, 64, 128, 256]));
    write("icon.icns", icns());
    write("icon.svg", crate::brand::OFFICIAL_ICON_SVG.as_bytes().to_vec());
}
