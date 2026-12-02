# PalmBeachCraft — native Rust launcher

The primary launcher is now the independent Rust project in this directory.
It uses **eframe/egui**, not CMD, PowerShell, a browser or Bevy. The old scripts
remain as a legacy Windows installer; they do not provide the new UI/features.
Do not run a legacy installer and the native launcher against one version together:
they use different lock mechanisms.

## Build / run

From the repository root:

```sh
cargo build --release --manifest-path launcher/Cargo.toml
```

Run **`launcher/target/release/pbc-launcher.exe`** on Windows, or
**`launcher/target/release/pbc-launcher`** on Linux. It is a separate build from
the game's `cargo build`. Windows uses the GUI subsystem; spawning the game also
uses CREATE_NO_WINDOW and redirected stdout/stderr. No CMD window is necessary.

Windows requires a Rust MSVC build environment. Linux needs the usual native GUI
build prerequisites (C/C++ toolchain, pkg-config, X11/Wayland/OpenGL development
libraries; package names vary by distribution). macOS should use a native Rust
build too; app bundles/signing/distribution are not implemented. Native game
binaries for the selected OS must be provided — Windows EXEs will not run on Linux.
The embedded logo/icon come from `../assets/`; build this crate from the complete
repository. Runtime does not require the source artwork. The embedded VT323 font is covered
by `assets/fonts/OFL-VT323.txt`; preserve that license when distributing. The existing Python game packager
includes the native launcher binary if you build it first; it does not compile it.

This environment has no Rust toolchain or Windows desktop: compilation, Rust
tests, UI layout and Windows console behavior have **not** been runtime-verified.

## Controls

- **Local**: copies both game binaries from the selected binary folder and assets
  from a local project/package root. No network needed. Point resources at a
  directory containing `assets/`, not directly at `assets/`.
- **Cloud**: resolves GitHub branch to a commit, fetches assets/vendor DLLs;
  both **0.1** and **latest** currently point to `main`.
- **Use local binaries** in Cloud is the test mode until releases are uploaded.
  Disable it for the configured HTTPS ZIP (Google Drive direct download + SHA256).
  Both game/server binaries must be at ZIP root, compiled for the current OS.
  Drive HTML confirmation/login/quota responses are not bypassed.
- **CPU profiling**: passes `--profile-cpu`, without inheriting a conflicting
  `PBC_CPU_PROFILE` from the shell.
- **Player name**: persisted in native launcher settings and passed through
  `PBC_PLAYER_NAME`. The updated game validates and shows it in the main menu
  and startup output. 3–16 ASCII letters/digits/underscore. This is a local
  display name, **not authentication or a multiplayer protocol identity**.
- **Show game logs**: toggleable panel with stdout/stderr, copy and clear controls.
  Retains 3000 lines, up to 8 KiB per line. CPU profiling additionally retains
  the game's existing diagnostic files. The panel is not a full on-disk log archive.
- **Update / repair** reinstalls managed files; Play does not need the source
  or network. Saves/settings are never imported or deleted; existing mods/packs
  are preserved. Obsolete managed files are not removed.

The launcher stays open while installing/running the game to preserve its process
lock and drain game logs. Close the game before closing the launcher. Install work
and log readers run off the UI thread. The installer uses a staging directory,
verifies copied files, and disables Play with `.install-incomplete` if a commit
is interrupted; it is **not** a whole-directory atomic transaction/rollback.
Don't run game/server binaries manually while installing.

## Data / configuration

- Windows: `%APPDATA%/PalmbeachCraft/010` and `latest`.
- Linux: `$XDG_DATA_HOME/PalmbeachCraft/…` or `~/.local/share/PalmbeachCraft/…`.
- macOS: user Application Support/PalmbeachCraft/….
- Settings: `Launcher/native-settings.json` under that data root.
- Catalog: `versions.json` beside the native executable, if present; otherwise
  the build embeds `launcher/versions.json`. Edit `source.ref` to select a version
  branch. The native catalog requires GitHub source metadata even for Local mode.
- Windows legacy `.installed.json` does not count as native readiness: use the
  native install/repair once; user data is preserved.

### First launch from Downloads (Windows)

The native executable copies itself to
`%APPDATA%/PalmbeachCraft/Launcher/pbc-launcher.exe`, writes its icon and creates
**Desktop → PalmBeachCraft Launcher** pointing at that installed copy. It then
starts that copy and exits the downloaded process. The Desktop path is resolved
through Windows, including redirected/OneDrive desktops. No admin rights needed.
After a successful bootstrap you can delete the downloaded launcher EXE; game
installations and preferences remain in AppData. This does not preserve local
game binary/resource source folders — retain them for Local repair/reinstallation.

The desktop shortcut is created only when absent; existing shortcuts are not
overwritten. A missing shortcut is recreated on a later launch. Existing installed
`versions.json` is preserved, including release URLs; on a fresh install an adjacent
catalog is copied, or the bundled catalog is written. To change installed channels,
edit the AppData catalog (a new downloaded launcher does not overwrite it).

Downloading and running a newer launcher replaces the installed executable, with
a temporary copy and previous-file backup. Close the old launcher first. No updater
downloads new launcher versions automatically. Failures are shown in the GUI;
do not delete the download until installation has succeeded. Preferences/worlds
are never removed. A hidden Windows PowerShell process is used **only** to create
the `.lnk` via Windows Shell, not for the GUI or game installation. Windows policies
blocking PowerShell may prevent shortcut creation and are reported as errors.

This bootstrap is Windows-only. Linux/macOS continue to run the executable from
its chosen location; desktop/app integration and signing are not implemented.
Legacy Menu Start shortcuts still point at PowerShell; the new Desktop shortcut
has the distinct name `PalmBeachCraft Launcher`.

## Files

```text
Cargo.toml             independent native crate
src/main.rs            GUI, preferences, game process, live log panel
src/backend.rs         Local/Cloud installer, paths, catalog, locks, ZIP validation
versions.json          channels + resource branches + future binary release URLs
Icon.ico               existing Windows icon asset
src/*.ps1, Launcher.cmd legacy implementation (not used by Rust)
```

## Tests

```sh
cargo test --manifest-path launcher/Cargo.toml
```

Manual Windows/Linux checks: build and launch without console; install Local;
Cloud with missing/local/HTTPS binaries; invalid SHA256/Drive HTML; update while
preserving worlds/settings; switch 0.1/latest; enter valid/invalid username;
verify username in rebuilt game's menu; toggle profiling and log panel; exit
and restart game; test paths with spaces/Unicode; second instance must not
install or launch an already locked version. UI has not been smoke-tested here.

## File-location reference

See [the shared game/launcher file map](../docs/file-locations.md) before adding
new resources, writable directories or installer allowlist entries. It records
which files are managed, seed-only, user-owned or temporary.

### Build all three applications on Windows

Double-click `Build-All.bat` in the repository root. It first runs Cargo for the
game and server, then for the independent launcher crate. Stops on failure and
keeps the console visible. `Build-All.bat --no-pause` is suitable for a terminal
or automation and preserves the success/failure exit code. It does not start
the game, server, launcher or Python packager.

Windows bootstrap checks still required: fresh launch from Downloads; Unicode/space
paths; redirected Desktop; delete download then start shortcut; preserve installed
settings/catalog on upgrade; upgrading while old EXE is running; blocked PowerShell;
read-only AppData; missing desktop shortcut on next launch.

### Explorer EXE icon

`launcher/build.rs` embeds `launcher/Icon.ico` in the Windows executable, separately
from the runtime window icon. Cargo automatically runs this build script. It uses
Windows SDK `rc.exe` (MSVC) or `windres` (GNU); `PBC_RC` overrides the compiler path.
Rebuild the launcher after changing the icon. Explorer can cache the old icon:
first verify a newly named copy of the rebuilt EXE before clearing any OS caches.
Close the installed launcher before running the newly built download to update
the AppData copy. Non-Windows builds skip Windows resources.
