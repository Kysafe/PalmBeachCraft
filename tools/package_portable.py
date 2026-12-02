#!/usr/bin/env python3
"""Assemble an existing native release build, without copying saves or logs.
For local use; check third-party asset/pack licenses before redistribution.
"""
import argparse
from pathlib import Path
import shutil
import json
import hashlib
import re

ROOT = Path(__file__).resolve().parents[1]
LAUNCHER = ROOT / "launcher"


def package(binary_dir: Path, output: Path, include_local_content: bool = False):
    manifest = (ROOT / 'Cargo.toml').read_text(encoding='utf-8')
    package_section = re.search(r'(?ms)^\[package\]\s*$(.*?)(?=^\[|\Z)', manifest)
    match = re.search(r'(?m)^version\s*=\s*"([0-9]+(?:\.[0-9]+)*)"\s*$', package_section.group(1) if package_section else '')
    if not match:
        raise ValueError('Cargo.toml must declare a numeric package version.')
    version = match.group(1)
    windows = (binary_dir / 'palmbeachcraft.exe').is_file()
    suffix = '.exe' if windows else ''
    required = [binary_dir / (name + suffix) for name in ('palmbeachcraft', 'pbc-server')]
    if windows:
        for name in ('amd_fidelityfx_loader_vk.dll', 'amd_fidelityfx_upscaler_vk.dll'):
            # Cargo may reuse a cached build script after runtime DLLs were removed.
            # The checked-in vendor runtime is also a valid packaging source.
            dll = binary_dir / name
            if not dll.is_file():
                dll = ROOT / 'vendor/amd_fidelityfx' / name
            if not dll.is_file():
                raise FileNotFoundError(
                    f'Missing runtime DLL {name}: checked {binary_dir} and '
                    f'{ROOT / "vendor/amd_fidelityfx"}. Restore the vendor DLLs '
                    'from the repository; rebuilding the EXE alone will not supply them.')
            required.append(dll)
    for path in required + [ROOT / 'assets/shaders/voxel_shader.wesl']:
        if not path.is_file():
            raise FileNotFoundError(f'Missing {path}; build both release binaries first.')
    for source in [binary_dir, ROOT / 'assets', ROOT / 'licenses', ROOT / 'resourcepacks', ROOT / 'mods', ROOT / 'inactive-shaderpacks']:
        if output.resolve().is_relative_to(source.resolve()):
            raise ValueError(f'Output must not be inside a source directory: {source}')
    # Never overwrite an installed game containing user settings/worlds.
    if output.exists():
        raise FileExistsError(f'{output} already exists; choose a new output folder.')
    output.mkdir(parents=True)
    for path in required:
        shutil.copy2(path, output / path.name)
    shutil.copytree(ROOT / 'assets', output / 'assets')
    for name in ('LICENSE', 'README.md'):
        shutil.copy2(ROOT / name, output / name)
    shutil.copytree(ROOT / 'licenses', output / 'licenses')
    shutil.copy2(ROOT / 'vendor/amd_fidelityfx/LICENSE.txt', output / 'licenses/AMD-FidelityFX.txt')
    for name in ('resourcepacks', 'mods', 'inactive-shaderpacks'):
        if include_local_content and (ROOT / name).is_dir():
            shutil.copytree(ROOT / name, output / name)
        else:
            (output / name).mkdir()
    if include_local_content and (ROOT / 'settings.json').is_file():
        shutil.copy2(ROOT / 'settings.json', output / 'settings.json')
    files = []
    for path in sorted(output.rglob('*')):
        if not path.is_file():
            continue
        relative = path.relative_to(output).as_posix()
        digest = hashlib.sha256()
        with path.open('rb') as stream:
            for block in iter(lambda: stream.read(1024 * 1024), b''):
                digest.update(block)
        files.append({
            'path': relative, 'size': path.stat().st_size, 'sha256': digest.hexdigest(),
            'seedOnly': relative == 'settings.json' or relative.split('/')[0] in ('resourcepacks', 'mods', 'inactive-shaderpacks'),
        })
    (output / 'game-build.json').write_text(json.dumps({'schemaVersion': 1, 'version': version, 'files': files}, indent=2) + '\n', encoding='utf-8')
    native_launcher = LAUNCHER / 'target/release' / ('pbc-launcher' + suffix)
    if native_launcher.is_file():
        shutil.copy2(native_launcher, output / native_launcher.name)
        shutil.copy2(LAUNCHER / 'README.md', output / 'Native-Launcher-README.md')
    if windows:
        shutil.copy2(LAUNCHER / 'docs/github-sources.md', output / 'Launcher-README.md')
        for name in ('Launcher.cmd', 'Launcher.ps1', 'Install-Game.ps1', 'Get-GamePackage.ps1', 'Icon.ico'):
            source = LAUNCHER / name if name in ('Launcher.cmd', 'Icon.ico') else LAUNCHER / 'src' / name
            shutil.copy2(source, output / name)
        catalog = {
            'schemaVersion': 1,
            'versions': [{
                'id': version,
                'label': ('0.1' if version == '0.1.0' else version) + ' - Early Access',
                'source': {'type': 'github', 'repository': 'Kysafe/PalmBeachCraft',
                           'ref': 'main', 'path': '.', 'binaries': {'type': 'local'}},
            }],
        }
        catalog['versions'].append({
            'id': 'latest', 'label': 'latest',
            'source': {'type': 'github', 'repository': 'Kysafe/PalmBeachCraft',
                       'ref': 'main', 'path': '.', 'binaries': {'type': 'local'}},
        })
        (output / 'versions.json').write_text(json.dumps(catalog, indent=2) + '\n', encoding='utf-8')
        (output / 'Profile-CPU.cmd').write_text(
            '@echo off\r\ncd /d "%~dp0"\r\npalmbeachcraft.exe --profile-cpu\r\npause\r\n',
            encoding='ascii')
    (output / 'PORTABLE.txt').write_text(
        'Keep this ENTIRE folder together, not only the executable.\n'
        'Windows: start Launcher.cmd, select the version, click ZAINSTALUJ, then GRAJ.\n'
        'CPU diagnostic: run palmbeachcraft --profile-cpu (Windows: Profile-CPU.cmd).\n'
        'Logs: debug_reports/chunk-apply-*.log; fallback: OS temp/PalmBeachCraft-debug.\n'
        'Windows data: %APPDATA%/PalmbeachCraft/<Cargo-version-without-dots>/ (0.1.0 => 010).\n'
        'Launcher installs EXEs, DLLs and assets; existing user settings/packs are preserved.\n'
        'Settings, saves and debug_reports are in that versioned data directory.\n'
        'Local packs/settings are included ONLY with --include-local-content.\n'
        'Absolute paths in copied settings may need updating on another machine.\n'
        'No saves, screenshots, or previous diagnostic logs are copied.\n'
        'Third-party assets retain their original licenses; packaging is not permission to redistribute.\n',
        encoding='utf-8')
    print(f'Portable game: {output.resolve()}')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary-dir', type=Path, default=ROOT / 'target/release')
    parser.add_argument('--output', type=Path, default=ROOT / 'dist/PalmBeachCraft')
    parser.add_argument('--include-local-content', action='store_true',
                        help='Copy local resource packs, mods, inactive packs and settings (not saves).')
    args = parser.parse_args()
    package(args.binary_dir.resolve(), args.output.resolve(), args.include_local_content)
