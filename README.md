# COSMIC Extras

COSMIC Extras brings settings for community applets together in one window. The executable remains `cosmic-applet-settings` so applets can open their own settings directly.

![COSMIC Extras overview with eight registered applets](screenshots/hub-overview.png)

## Using COSMIC Extras

- **Overview** lists every registered applet, including ones you haven’t added to the panel or dock. Choose **Refresh** after installing or removing an applet or changing your panel layout.
- **Applet Settings** opens the selected applet’s controls. When inline settings are unavailable, **Open Settings** runs the applet’s standalone command.
- **Discover** opens the [COSMIC Orbit catalogue](https://orbit.system76.com/) and its [project submission form](https://orbit.system76.com/contribute/) in your browser. Follow each project’s own installation instructions.
- **About** shows the version of COSMIC Extras and links to this project.

“Active” means the applet appears in a COSMIC panel or dock configuration. The overview reads local registration and layout files without starting applets. An entry can remain after an incomplete uninstall. Versions, developer names and project links come from the registration file, so older registrations may omit them.

Any developer can integrate an applet, in any language. Orbit listing is optional. See the [registration and settings protocol](PROTOCOL.md) and the [working Python example](examples/extras-example-clock).

## Compatible applets

These projects ship registration files. COSMIC Extras discovers other applets through the same protocol.

| Applet | Purpose |
|---|---|
| [AI Assistant](https://github.com/reality2-roycdavies/cosmic-ai-applet) | Local and cloud AI assistant |
| [Bing Wallpaper](https://github.com/reality2-roycdavies/cosmic-bing-wallpaper) | Daily Bing wallpaper |
| [Clevetura TouchOnKeys](https://github.com/reality2-roycdavies/cosmic-clevetura) | Clevetura keyboard configuration |
| [Cosmic Konnect](https://github.com/reality2-roycdavies/cosmic-konnect) | Desktop and [Android phone](https://github.com/reality2-roycdavies/cosmic-konnect-android) connectivity |
| [Pie Menu](https://github.com/reality2-roycdavies/cosmic-pie-menu) | Radial application launcher |
| [RunKat](https://github.com/reality2-roycdavies/cosmic-runkat) | Animated CPU indicator |
| [Tailscale VPN](https://github.com/reality2-roycdavies/cosmic-tailscale) | Tailscale VPN controls |
| [WiFi Hotspot](https://github.com/reality2-roycdavies/cosmic-hotspot) | Wi-Fi hotspot controls |

## Installation

### Prerequisites

- [Rust](https://rustup.rs/) toolchain (1.93+)
- [just](https://github.com/casey/just) command runner
- System libraries:

```bash
# Debian/Ubuntu/Pop!_OS
sudo apt install libwayland-dev libxkbcommon-dev libssl-dev pkg-config just

# Fedora
sudo dnf install wayland-devel libxkbcommon-devel openssl-devel just

# Arch
sudo pacman -S wayland libxkbcommon openssl just
```

### Build and Install

```bash
git clone https://github.com/reality2-roycdavies/cosmic-applet-settings.git
cd cosmic-applet-settings

# Build release binary
just build-release

# Install binary, desktop entries, and icon to ~/.local
just install-local
```

### Other just commands

```bash
just build-debug       # Debug build
just run               # Build debug and run
just run-release       # Build release and run
just check             # Run clippy checks
just fmt               # Format code
just clean             # Clean build artifacts
just uninstall-local   # Remove installed files
```

### Uninstalling

```bash
just uninstall-local
```

## Commands

Launch the overview or jump directly to a registered applet, including an inactive one.

```sh
cosmic-applet-settings
cosmic-applet-settings io.github.reality2_roycdavies.cosmic-bing-wallpaper
```

Run the tests from this repository with `cargo test --locked`. The example test uses Python 3.8 or newer. Browser links use `xdg-open`.

## Licence

[MIT](LICENSE). Built with [libcosmic](https://github.com/pop-os/libcosmic) for the [COSMIC desktop](https://system76.com/cosmic).
