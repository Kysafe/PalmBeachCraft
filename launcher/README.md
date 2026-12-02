# PalmBeachCraft — local launcher preview

Windows-only UI using Windows PowerShell 5.1 and Windows Forms. No Python, Rust,
WebView or additional launcher runtime is needed on the player's PC. Launch
`Launcher.cmd`, not the `.ps1` file directly. The CMD uses `-ExecutionPolicy
Bypass` for this process only; it does not change the machine's execution policy.
Managed Windows policies can still block scripts. Run only a trusted package;
the launcher executes the selected local EXE with normal user permissions.

## Prepare the game and launcher

From the repository root:

```powershell
cargo build --release --bin palmbeachcraft --bin pbc-server
python tools/package_portable.py --include-local-content
.\dist\PalmBeachCraft\Launcher.cmd
```

The packager generates `game-build.json` and a matching `versions.json` from
Cargo.toml, and includes Launcher.cmd/Launcher.ps1. Use a new `--output` folder
when repackaging; existing installations are not overwritten. Always build
before packaging: game-build.json describes the source manifest, not a binary
signature or a verified executable version.

Alternatively, `launcher/Launcher.cmd` in the repository defaults to
`../dist/PalmBeachCraft`. Use **Zmien folder** to choose another complete package.
A raw target/release folder without assets and game-build.json is not a package.

## Available UI

- Version dropdown: currently **0.1 — Early Access** only. It represents the
  real build 0.1.0; there are no fake downloadable/playable releases.
- Local source directory picker, remembered per version.
- **GRAJ**, with basic required-file and declared-version checks.
- CPU profiling checkbox (passes `--profile-cpu`).
- Open version data folder and diagnostic log folder.
- Running/exit status; duplicate clicks in this launcher are blocked while its
  child game process is running. Closing the launcher does not terminate the game.

The game itself installs resources to `%APPDATA%\PalmbeachCraft\010\` for build
0.1.0, preserves user settings, and creates logs there. Launcher preferences
are separate: `%APPDATA%\PalmbeachCraft\Launcher\settings.json`.
The launcher removes inherited PBC_DATA_DIR/PBC_CPU_PROFILE only for launching
its child (then restores them) so a development shell does not silently redirect
version data or override the profiling checkbox. There are no administrator
operations, save migration, automatic deletion, or background downloads.

## Source catalog

```json
{
  "schemaVersion": 1,
  "versions": [
    {
      "id": "0.1.0",
      "label": "0.1 - Early Access",
      "source": { "type": "local", "path": "." }
    }
  ]
}
```

Paths are relative to the launcher directory, not the terminal working directory.
The repository catalog points at dist/PalmBeachCraft; the packaged catalog points
at its own directory. Additional versions can be represented by additional
entries pointing at separate complete packages. IDs and compact AppData folder
names must be unique. UI labels do not determine installation directories.

`Source-Path` isolates local source lookup from the UI. For a server/GitHub source,
a future provider must implement downloading into a staging directory, integrity
verification, safe extraction, atomic activation and error/retry handling before
returning a local package path. Merely changing type/path to an HTTPS URL is
not supported: unknown source types fail explicitly. No networking is implemented.

## Validation

Python fixture tests exercise packaging of launcher files, catalog/build manifest
agreement, version changes, missing required files, unsafe output directories, and refusal to overwrite output. No Windows/PowerShell
runtime is available in the coding sandbox: GUI startup, folder dialogs,
process launch/exit and scaling must be smoke-tested on Windows. The full game
build remains subject to its existing dependency availability constraints.

Windows checklist: launch from an unrelated CWD and a path containing spaces;
select a valid/invalid source; enable/disable profiling; start/exit/restart the
game; reopen the launcher to verify preferences; check AppData/log-folder buttons.
