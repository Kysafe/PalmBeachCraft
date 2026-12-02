# Application icons

User-provided source artwork (preserved without background removal):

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

Regenerate all ICO files after changing JPG artwork (Pillow required only for
this development step, not for compiling or running the game):

```python
from pathlib import Path
from PIL import Image
import shutil
root = Path('assets/branding')
for name in ('Icon', 'ServerIcon'):
    Image.open(root / f'{name}.jpg').convert('RGBA').save(
        root / f'{name}.ico',
        sizes=[(n, n) for n in (16, 24, 32, 48, 64, 128, 256)])
shutil.copy2(root / 'Icon.ico', 'launcher/Icon.ico')
```
