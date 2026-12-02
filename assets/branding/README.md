# Application icons

User-provided JPG source artwork (originals preserved):

- `Icon.jpg`: game and launcher.
- `ServerIcon.jpg`: server tool (`pbc-server`).

The matching ICO files contain 16, 24, 32, 48, 64, 128 and 256 pixel sizes.
`launcher/Icon.ico` is the launcher distribution copy of `Icon.ico`.

Windows `build.rs` compiles separate resources for `palmbeachcraft.exe` and
`pbc-server.exe`. It uses `rc.exe` from the Windows SDK for MSVC, or `windres`
for GNU. `PBC_RC` can override the resource compiler executable path. A missing
compiler is an explicit build error rather than silently shipping iconless EXEs.
Non-Windows builds do not compile Windows resources.

Rebuild both EXEs to update their Explorer icons. This resource change does not
set a runtime Bevy/winit window icon explicitly. The Windows Forms launcher sets
its window icon itself, and its installed Start Menu shortcut uses `Icon.ico`.
`Launcher.cmd` remains a batch file and retains Windows' batch-file association
icon; start it through the installed shortcut for the custom icon.

## Transparent runtime artwork

`Icon.png` and `ServerIcon.png` have an alpha channel. The edge-connected white
background is removed without replacing the original artwork. ICO files are
regenerated from these RGBA images, and the launcher window embeds `Icon.png`
instead of the opaque JPG. The launcher distribution copy is `launcher/Icon.ico`.

Regenerate PNG/ICO outputs after changing the source JPGs (Pillow is needed only
for this development command):

```sh
python tools/prepare_icons.py
```

The script is independent of the current working directory. Near-white regions
connected to the canvas boundary are removed; enclosed light details are retained.
Rebuild the game, server and launcher to embed the updated icons. Close the old
launcher and run the new build to refresh its AppData copy and `NativeIcon.ico`.
Windows Explorer may cache an older icon even after replacing the EXE.
