# Cernux — visual identity and implementation

## Brand
- Name: Cernux
- Technical name: `cernux`
- Origin: Cernunnos (Celtic mythology, the antlered figure) + Unix/Linux. An invented name.
- Official tagline: **Where hosts meet credentials.**
- Logo: version 01B (2026-12-13: the original 01A drawing cleaned up, with one stroke weight, no dots at the tips and more room around it), a geometric stag with two branching antlers. The left one stands for the host sources and inventories; the right one for the credential managers. The head is the application, where both meet.
- Positioning: an open-source SSH client that matches hosts with the credentials of the password managers people already use, without copying and pasting passwords.

## Official palette — Celtic green

| Element | Colour | CSS variable |
|---|---|---|
| Background | `#101915` | `--logo-background` |
| Hosts (primary) | `#97D8A7` | `--logo-hosts` |
| Credentials (secondary) | `#DCC18D` | `--logo-credentials` |
| Outline, details and text | `#E4EFE6` | `--logo-face` |
| Face fill | `#17231D` | `--logo-face-fill` |

## Files
- `cernux-logo.svg`: full logo with name and tagline.
- `cernux-icon.svg`: square icon with a rounded background.
- `cernux-icon-transparent.svg`: icon without the outer background.

## How the app uses it (implemented in 0.1.38, DECISIONS D35)
- Windows, Linux and macOS are supported.
- The Cernux name, logo and icon appear in the relevant places of the interface and in the distribution resources.
- The official palette is the default for the public brand: GitHub, website and installers.
- Inside the app, the colours of the logo and icon follow the active theme. The 01B geometry and the visual difference between the two antlers are always kept, with enough contrast to stay legible.
- The five CSS variables of the SVG follow the current theme's colours. When the theme changes, they update at once, without restarting; the theme preference is kept by the existing mechanism.
- In the web interface the SVG is inlined (a document's variables do not reach an external SVG loaded with `<img>`). Where CSS variables are not supported (native icons), an SVG with explicit colours is generated from the theme, without changing the geometry.
- The window, taskbar and tray icons are updated as well where the platform and framework allow it; otherwise the official icon stays. Native icons are rendered from the SVG with the resolved colours, in the format each platform needs (PNG/ICO on Windows, PNG/SVG on Linux, PNG/ICNS on macOS).
- Windows: window, taskbar and notification-area icons. Linux: window and system-tray icons, depending on the desktop. macOS: Dock and window icons, keeping the monochrome template mode of the menu bar where it applies. The application package keeps the official icon in its static resources.
- Shortcut and installer icons are never changed automatically: they keep the official identity.
- Checked: light and dark themes, live changes, legibility at 16, 24 and 32 px.
