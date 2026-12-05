import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { chmod, mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { it } from "node:test";

it("audits real Debian archive metadata and rejects privileged additions and maintainer scripts", { skip: process.platform !== "linux" }, async () => {
  const root = await mkdtemp(join(tmpdir(), "goat2-deb-test-"));
  try {
    const pkg = join(root, "pkg");
    await mkdir(join(pkg, "DEBIAN"), { recursive: true });
    await mkdir(join(pkg, "opt/goat2-desktop"), { recursive: true });
    await mkdir(join(pkg, "usr/share/applications"), { recursive: true });
    for (const dir of ["", "opt", "opt/goat2-desktop", "usr", "usr/share", "usr/share/applications"]) await chmod(join(pkg, dir), 0o755);
    await writeFile(join(pkg, "DEBIAN/control"), "Package: goat2-desktop\nVersion: 1.2.3\nArchitecture: amd64\nMaintainer: Test <test@example.invalid>\nDescription: test\n");
    await writeFile(join(pkg, "opt/goat2-desktop/chrome-sandbox"), "sandbox");
    await chmod(join(pkg, "opt/goat2-desktop/chrome-sandbox"), 0o4755);
    await writeFile(join(pkg, "opt/goat2-desktop/install-update"), "helper");
    await chmod(join(pkg, "opt/goat2-desktop/install-update"), 0o755);
    await writeFile(join(pkg, "usr/share/applications/goat2-desktop.desktop"), "[Desktop Entry]\nExec=/opt/goat2-desktop/goat2-desktop %U\n");
    await chmod(join(pkg, "usr/share/applications/goat2-desktop.desktop"), 0o644);
    const deb = join(root, "test.deb");
    const build = () => execFileSync("dpkg-deb", ["--root-owner-group", "--build", pkg, deb], { stdio: "pipe" });
    const audit = () => spawnSync("python3", ["scripts/release/verify-deb.py", deb, "goat2-desktop", "1.2.3", "amd64"], { encoding: "utf8" });
    build();
    const valid = audit();
    assert.equal(valid.status, 0, valid.stderr);
    assert.notEqual(spawnSync("python3", ["scripts/release/verify-deb.py", deb, "goat2-desktop", "1.2.3", "arm64"]).status, 0);
    await chmod(join(pkg, "opt/goat2-desktop/chrome-sandbox"), 0o755);
    build();
    assert.notEqual(audit().status, 0);
    await chmod(join(pkg, "opt/goat2-desktop/chrome-sandbox"), 0o4755);
    await chmod(join(pkg, "opt/goat2-desktop/install-update"), 0o4755);
    build();
    assert.notEqual(audit().status, 0);
    await chmod(join(pkg, "opt/goat2-desktop/install-update"), 0o755);
    await writeFile(join(pkg, "usr/share/applications/goat2-desktop.desktop"), "[Desktop Entry]\nExec=/bin/sh %U\n");
    build();
    assert.notEqual(audit().status, 0);
    await writeFile(join(pkg, "usr/share/applications/goat2-desktop.desktop"), "[Desktop Entry]\nExec=/opt/goat2-desktop/goat2-desktop %U\n");
    await writeFile(join(pkg, "opt/goat2-desktop/evil"), "evil");
    await chmod(join(pkg, "opt/goat2-desktop/evil"), 0o4755);
    build();
    assert.notEqual(audit().status, 0);
    await chmod(join(pkg, "opt/goat2-desktop/evil"), 0o755);
    await writeFile(join(pkg, "DEBIAN/postinst"), "#!/bin/sh\nexit 0\n", { mode: 0o755 });
    build();
    assert.notEqual(audit().status, 0);
  } finally { await rm(root, { recursive: true, force: true }); }
});

it("drains tar padding and directs stderr to a file before waiting for dpkg-deb", { skip: process.platform !== "linux" }, () => {
  const code = `import importlib.util, io, tarfile
from unittest.mock import MagicMock, patch
spec = importlib.util.spec_from_file_location('verify_deb', 'scripts/release/verify-deb.py')
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
out = io.BytesIO()
with tarfile.open(fileobj=out, mode='w') as archive:
    archive.addfile(tarfile.TarInfo('control'))
out.write(bytes(2000000))
end = out.tell()
out.seek(0)
proc = MagicMock(stdout=out)
def wait():
    assert out.tell() == end, "stdout has undrained tar padding"
    return 0
proc.wait.side_effect = wait
def start(*args, stderr, **kwargs):
    stderr.write(bytes(200000))
    return proc
with patch.object(module.subprocess, 'Popen', side_effect=start):
    for archive in module.members('unused', '--ctrl-tarfile'):
        assert [entry.name for entry in archive] == ['control']
proc.wait.assert_called_once()
`;
  execFileSync("python3", ["-B", "-c", code], { stdio: "pipe" });
});
