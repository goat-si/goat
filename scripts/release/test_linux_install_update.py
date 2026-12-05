import base64
import importlib.machinery
import importlib.util
import io
import pathlib
import subprocess
import tempfile
import unittest
from unittest import mock

PATH = pathlib.Path(__file__).with_name('linux-install-update')
loader = importlib.machinery.SourceFileLoader('installer', str(PATH))
spec = importlib.util.spec_from_loader(loader.name, loader)
installer = importlib.util.module_from_spec(spec)
loader.exec_module(installer)
real_trusted_install = installer.trusted_install
real_tempdir = tempfile.TemporaryDirectory

class InstallerTests(unittest.TestCase):
    def setUp(self):
        self.signature = base64.b64encode(b'x' * 64).decode()
        self.calls = []
        self.dir = tempfile.TemporaryDirectory()
        self.addCleanup(self.dir.cleanup)
        self.patchers = [mock.patch.object(installer, 'trusted_install', return_value=('/opt/goat2-desktop', 'goat2-desktop')), mock.patch.object(installer.tempfile, 'TemporaryDirectory', side_effect=lambda **_: real_tempdir(dir=self.dir.name)), mock.patch.object(installer, 'run', side_effect=self.run_command)]
        for patcher in self.patchers:
            patcher.start()
            self.addCleanup(patcher.stop)

    def run_command(self, args, **kwargs):
        self.calls.append(args)
        if args[0] == '/usr/bin/openssl' and args[1] == 'pkey':
            return bytes.fromhex('302a300506032b6570032100') + b'k' * 32
        if args[0] == '/usr/bin/dpkg-deb':
            return {'Package': b'goat2-desktop\n', 'Architecture': b'amd64\n', 'Version': b'2.0\n'}[args[-1]]
        if args[0] == '/usr/bin/dpkg-query':
            version = '2.0' if any('--install' in c for c in self.calls) else '1.0'
            return f'install ok installed\t{version}\tamd64\n'.encode()
        return b''

    def invoke(self, data=b'deb', signature=None):
        return installer.install(['/opt/goat2-desktop/install-update', signature or self.signature], io.BytesIO(data))

    def test_valid_installs_only_after_verification(self):
        self.invoke()
        self.assertEqual([x[0].split('/')[-1] for x in self.calls], ['openssl', 'openssl', 'dpkg-deb', 'dpkg-deb', 'dpkg-deb', 'dpkg-query', 'dpkg', 'dpkg', 'dpkg-query'])
        self.assertIn('--refuse-downgrade', self.calls[-2])

    def test_bad_signature_and_oversized_stream_stop_early(self):
        with self.assertRaises(installer.Refused): self.invoke(signature='!')
        with mock.patch.object(installer, 'MAX_BYTES', 2):
            with self.assertRaises(installer.Refused): self.invoke()
        self.assertEqual(self.calls, [])

    def test_verify_failure_never_parses(self):
        def fail(args, **kwargs):
            if args[1] == 'pkeyutl': raise installer.Refused('bad signature')
            return self.run_command(args, **kwargs)
        with mock.patch.object(installer, 'run', side_effect=fail):
            with self.assertRaises(installer.Refused): self.invoke()
        self.assertFalse(any(c[0].endswith('dpkg-deb') for c in self.calls))

    def test_mismatch_and_uninstalled_stop(self):
        original = self.run_command
        for field, value in [('Package', b'other\n'), ('Architecture', b'arm64\n'), ('installed', b'deinstall ok config-files\t1.0\tamd64\n')]:
            self.calls.clear()
            def altered(args, **kwargs):
                if args[0].endswith('dpkg-deb') and args[-1] == field: return value
                if args[0].endswith('dpkg-query') and field == 'installed': return value
                return original(args, **kwargs)
            with mock.patch.object(installer, 'run', side_effect=altered):
                with self.assertRaises(installer.Refused): self.invoke()
            self.assertFalse(any(c[0].endswith('/dpkg') and '--install' in c for c in self.calls))

    def test_reject_location(self):
        with self.assertRaises(installer.Refused): real_trusted_install('/tmp/install-update')

class CryptoIntegrationTests(unittest.TestCase):
    def test_signed_bytes_and_version_gate(self):
        with real_tempdir() as root:
            root = pathlib.Path(root)
            (root / 'resources').mkdir()
            private = root / 'private.pem'
            public = root / 'resources/release-public-key.pem'
            payload = root / 'payload'
            signature = root / 'signature'
            subprocess.run(['/usr/bin/openssl', 'genpkey', '-algorithm', 'Ed25519', '-out', str(private)], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            subprocess.run(['/usr/bin/openssl', 'pkey', '-in', str(private), '-pubout', '-out', str(public)], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            payload.write_bytes(b'package bytes')
            subprocess.run(['/usr/bin/openssl', 'pkeyutl', '-sign', '-inkey', str(private), '-rawin', '-in', str(payload), '-out', str(signature)], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            encoded = base64.b64encode(signature.read_bytes()).decode()
            real_run = installer.run
            installs = []
            version = '2.0'
            def commands(args):
                if args[0] == '/usr/bin/dpkg-deb':
                    return {'Package': b'goat2-desktop', 'Architecture': b'amd64', 'Version': version.encode()}[args[-1]]
                if args[0] == '/usr/bin/dpkg-query': return b'install ok installed\t2.0\tamd64\n' if installs else b'install ok installed\t1.0\tamd64\n'
                if args[0] == '/usr/bin/dpkg' and '--install' in args:
                    installs.append(pathlib.Path(args[-1]).read_bytes())
                    return b''
                return real_run(args)
            with mock.patch.object(installer, 'trusted_install', return_value=(str(root), 'goat2-desktop')), mock.patch.object(installer.tempfile, 'TemporaryDirectory', side_effect=lambda **_: real_tempdir(dir=root)), mock.patch.object(installer, 'run', side_effect=commands):
                installer.install(['ignored', encoded], io.BytesIO(b'package bytes'))
                self.assertEqual(installs, [b'package bytes'])
                with self.assertRaises(installer.Refused): installer.install(['ignored', encoded], io.BytesIO(b'tampered'))
                version = '1.0'
                with self.assertRaises(installer.Refused): installer.install(['ignored', encoded], io.BytesIO(b'package bytes'))
                self.assertEqual(len(installs), 1)

if __name__ == '__main__': unittest.main()
