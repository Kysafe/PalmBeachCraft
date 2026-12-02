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
                binary = root / 'target/release'
                binary.mkdir(parents=True)
                with self.assertRaises(FileNotFoundError):
                    p.package(binary, root / 'missing')
                self.assertFalse((root / 'missing').exists())
                for name in ['palmbeachcraft.exe', 'pbc-server.exe',
                             'amd_fidelityfx_loader_vk.dll', 'amd_fidelityfx_upscaler_vk.dll']:
                    (binary / name).write_text('fixture')
                output = root / 'portable'
                p.package(binary, output)
                self.assertTrue((output / 'assets/textures/test.png').is_file())
                self.assertTrue((output / 'Profile-CPU.cmd').is_file())
                self.assertFalse((output / 'resourcepacks/custom.zip').exists())
                self.assertFalse((output / 'settings.json').exists())
                with self.assertRaises(FileExistsError):
                    p.package(binary, output)
                local = root / 'local'
                p.package(binary, local, True)
                self.assertTrue((local / 'resourcepacks/custom.zip').is_file())
                self.assertTrue((local / 'settings.json').is_file())
                self.assertFalse((local / 'saves').exists())
            finally:
                p.ROOT = old_root


if __name__ == '__main__':
    unittest.main()
