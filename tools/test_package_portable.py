import json
import hashlib
import tempfile
import unittest
from pathlib import Path
import package_portable as p


class PortableTests(unittest.TestCase):
    def test_required_files_local_content_and_no_overwrite(self):
        old_root = p.ROOT
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            p.ROOT = root
            try:
                for path in ['assets/shaders/voxel_shader.wesl', 'assets/textures/test.png',
                             'LICENSE', 'README.md', 'licenses/test.txt',
                             'vendor/amd_fidelityfx/LICENSE.txt', 'settings.json',
                             'resourcepacks/custom.zip', 'mods/test.json', 'saves/private.dat']:
                    f = root / path
                    f.parent.mkdir(parents=True, exist_ok=True)
                    f.write_text('fixture')
                (root / 'Cargo.toml').write_text('[package]\nname = "test"\nversion = "0.1.0"\n')
                binary = root / 'target/release'
                binary.mkdir(parents=True)
                with self.assertRaises(FileNotFoundError):
                    p.package(binary, root / 'missing')
                self.assertFalse((root / 'missing').exists())
                for name in ['palmbeachcraft.exe', 'pbc-server.exe',
                             'amd_fidelityfx_loader_vk.dll', 'amd_fidelityfx_upscaler_vk.dll']:
                    (binary / name).write_text('fixture')
                with self.assertRaises(ValueError):
                    p.package(binary, root / 'assets/nested-output')
                output = root / 'portable'
                p.package(binary, output)
                self.assertTrue((output / 'assets/textures/test.png').is_file())
                self.assertTrue((output / 'Profile-CPU.cmd').is_file())
                self.assertTrue((output / 'Launcher.cmd').is_file())
                self.assertTrue((output / 'Launcher.ps1').is_file())
                catalog = json.loads((output / 'versions.json').read_text())
                self.assertEqual(catalog['versions'][0]['id'], '0.1.0')
                self.assertEqual([v['id'] for v in catalog['versions']], ['0.1.0', 'latest'])
                for channel in catalog['versions']:
                    self.assertEqual(channel['source']['type'], 'github')
                    self.assertEqual(channel['source']['ref'], 'main')
                    self.assertEqual(channel['source']['binaries']['type'], 'local')
                self.assertTrue((output / 'Get-GamePackage.ps1').is_file())
                self.assertEqual((output / 'Icon.ico').read_bytes(), (p.LAUNCHER / 'Icon.ico').read_bytes())
                self.assertEqual(json.loads((output / 'game-build.json').read_text())['version'], '0.1.0')
                self.assertFalse((output / 'resourcepacks/custom.zip').exists())
                self.assertFalse((output / 'settings.json').exists())
                with self.assertRaises(FileExistsError):
                    p.package(binary, output)
                local = root / 'local'
                p.package(binary, local, True)
                self.assertTrue((local / 'resourcepacks/custom.zip').is_file())
                self.assertTrue((local / 'settings.json').is_file())
                self.assertTrue((local / 'Install-Game.ps1').is_file())
                manifest = json.loads((local / 'game-build.json').read_text())
                self.assertEqual(manifest['schemaVersion'], 1)
                entries = {entry['path']: entry for entry in manifest['files']}
                self.assertEqual(len(entries), len(manifest['files']))
                for name, entry in entries.items():
                    data = (local / name).read_bytes()
                    self.assertEqual(entry['size'], len(data))
                    self.assertEqual(entry['sha256'], hashlib.sha256(data).hexdigest())
                    self.assertEqual(entry['seedOnly'], name == 'settings.json' or
                                     name.split('/')[0] in ('resourcepacks', 'mods', 'inactive-shaderpacks'))
                for required in ('palmbeachcraft.exe', 'pbc-server.exe',
                                 'amd_fidelityfx_loader_vk.dll', 'amd_fidelityfx_upscaler_vk.dll',
                                 'assets/shaders/voxel_shader.wesl', 'licenses/AMD-FidelityFX.txt'):
                    self.assertIn(required, entries)
                    self.assertFalse(entries[required]['seedOnly'])
                self.assertNotIn('saves/private.dat', entries)
                self.assertNotIn('game-build.json', entries)
                self.assertNotIn('Launcher.ps1', entries)
                self.assertFalse((local / 'saves').exists())
                # A successful/cached Cargo build need not leave DLLs beside EXEs.
                for name in ('amd_fidelityfx_loader_vk.dll', 'amd_fidelityfx_upscaler_vk.dll'):
                    (binary / name).unlink()
                    (root / 'vendor/amd_fidelityfx' / name).write_bytes(b'vendor-runtime')
                fallback = root / 'vendor-fallback'
                p.package(binary, fallback)
                for name in ('amd_fidelityfx_loader_vk.dll', 'amd_fidelityfx_upscaler_vk.dll'):
                    self.assertEqual((fallback / name).read_bytes(), b'vendor-runtime')
                missing_dll = root / 'vendor/amd_fidelityfx/amd_fidelityfx_loader_vk.dll'
                missing_dll.unlink()
                with self.assertRaisesRegex(FileNotFoundError, 'Restore the vendor DLLs'):
                    p.package(binary, root / 'missing-runtime')
                self.assertFalse((root / 'missing-runtime').exists())
                missing_dll.write_bytes(b'vendor-runtime')
                (root / 'Cargo.toml').write_text('[package]\nversion = "0.2.0"\n')
                next_build = root / 'next'
                p.package(binary, next_build)
                next_catalog = json.loads((next_build / 'versions.json').read_text())
                self.assertEqual(next_catalog['versions'][0]['id'], '0.2.0')
                (root / 'Cargo.toml').write_text('[package]\nversion = "../invalid"\n')
                with self.assertRaises(ValueError):
                    p.package(binary, root / 'invalid')
                self.assertFalse((root / 'invalid').exists())
            finally:
                p.ROOT = old_root


if __name__ == '__main__':
    unittest.main()
