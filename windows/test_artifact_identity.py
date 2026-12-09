"""Pure synthetic PE and temporary staging checks. Never registers or installs Tingzi."""
import json
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile
import unittest

from package_release import COMPONENTS, ROOT_FILES, FLOAT_FILES, component_identity, digest, package
from build_installer import unpack


SHA = 'a' * 40


def executable(machine, sha=SHA):
    data = bytearray(128)
    data[:2] = b'MZ'
    struct.pack_into('<I', data, 0x3c, 64)
    data[64:68] = b'PE\0\0'
    struct.pack_into('<H', data, 68, machine)
    return bytes(data) + sha.encode('ascii')


class IdentityTests(unittest.TestCase):
    def setUp(self):
        self.entries = {name: executable(machine) for name, (_, machine) in COMPONENTS.items()}

    def test_components_have_source_role_architecture_and_hash(self):
        result = component_identity(self.entries, SHA)
        self.assertEqual(len(result), 9)
        self.assertEqual(result[0], dict(path='TingziTextService32.dll', role='tsf', architecture='x86',
                                         source_sha=SHA, sha256=digest(self.entries['TingziTextService32.dll'])))

    def test_mixed_source_fails_even_with_current_file_hash(self):
        self.entries['TingziLauncher.exe'] = executable(0x8664, 'b' * 40)
        with self.assertRaisesRegex(ValueError, 'source SHA differs'):
            component_identity(self.entries, SHA)

    def test_swapped_architecture_fails(self):
        self.entries['TingziTextService32.dll'] = self.entries['TingziTextService64.dll']
        with self.assertRaisesRegex(ValueError, 'architecture'):
            component_identity(self.entries, SHA)

    def test_truncated_pe_fails(self):
        self.entries['TingziLauncher.exe'] = b'MZ'
        with self.assertRaisesRegex(ValueError, 'PE component'):
            component_identity(self.entries, SHA)

    def test_package_and_installer_preserve_component_identity(self):
        with tempfile.TemporaryDirectory(prefix='tingzi-package-') as directory:
            base = Path(directory)
            source = base / 'source'
            for name in ROOT_FILES + ['TingziFloat/' + name for name in FLOAT_FILES] + ['VerifyTingzi.ps1']:
                path = source / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(self.entries.get(name, b'public synthetic fixture'))
            (source / 'build-source-sha.txt').write_text(SHA, encoding='ascii')
            metadata = base / 'cargo.json'
            metadata.write_text('{"workspace_members": [], "packages": []}', encoding='utf-8')
            archive = base / 'candidate.zip'
            package(source, archive, metadata)
            extracted = base / 'extracted'
            extracted.mkdir()
            self.assertEqual(unpack(archive, extracted), '0.12.0')
            self.assertEqual(archive.with_suffix('.manifest.json').read_bytes(),
                             (extracted / 'release-manifest.json').read_bytes(),
                             'The downloaded sidecar and installed manifest must have identical bytes')
            manifest = json.loads((extracted / 'release-manifest.json').read_text(encoding='utf-8'))
            self.assertEqual(manifest['source_sha'], SHA)
            self.assertEqual(manifest['release_channel'], 'candidate')
            self.assertEqual(len(manifest['components']), 9)
            self.assertEqual((extracted / 'TingziTextService32.dll').read_bytes(), executable(0x14c))

    @unittest.skipUnless(shutil.which('powershell.exe'), 'Requires Windows PowerShell for the shipped diagnostic')
    def test_shipped_staging_gate_detects_and_repairs_mixed_files(self):
        with tempfile.TemporaryDirectory(prefix='tingzi-identity-') as directory:
            root = Path(directory)
            self.entries['voice-build.txt'] = f"1\n{SHA}\n{digest(self.entries['TingziFloat/TingziFloat.exe'])}\ncandidate\n".encode('ascii')
            manifest = dict(schema_version=2, version='0.12.0', source_sha=SHA, release_channel='candidate',
                            components=component_identity(self.entries, SHA),
                            files=[dict(path=name, sha256=digest(data)) for name, data in self.entries.items()])
            for name, data in self.entries.items():
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(data)
            manifest_path = root / 'release-manifest.json'
            manifest_path.write_text(json.dumps(manifest), encoding='utf-8')
            def run(root_argument=str(root)):
                return subprocess.run(['powershell.exe', '-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass',
                                       '-File', str(Path(__file__).with_name('VerifyTingzi.ps1')), '-Root', root_argument, '-FilesOnly'],
                                      capture_output=True, text=True, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
            good = run()
            self.assertEqual(good.returncode, 0, good.stdout + good.stderr)
            self.assertTrue(json.loads(good.stdout)['integrity'])
            trailing = run(str(root) + '\\')
            self.assertEqual(trailing.returncode, 0, trailing.stdout + trailing.stderr)
            dll = root / 'TingziTextService32.dll'
            dll.write_bytes(executable(0x14c, 'b' * 40))
            mixed = run()
            self.assertEqual(mixed.returncode, 4, mixed.stdout + mixed.stderr)
            self.assertFalse(json.loads(mixed.stdout)['integrity'])
            dll.write_bytes(self.entries['TingziTextService32.dll'])
            self.assertEqual(run().returncode, 0)
            manifest['files'][0]['path'] = '../outside.dll'
            manifest_path.write_text(json.dumps(manifest), encoding='utf-8')
            unsafe = run()
            self.assertEqual(unsafe.returncode, 4, unsafe.stdout + unsafe.stderr)
            self.assertIn('Invalid manifest path', unsafe.stdout)


if __name__ == '__main__':
    unittest.main()
