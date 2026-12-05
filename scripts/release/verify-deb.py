#!/usr/bin/env python3
"""Audit a Debian archive before allowing dpkg-deb to extract it."""
import posixpath
import subprocess
import sys
import tarfile
import tempfile


def fail(message):
    raise ValueError(message)


def members(package, option):
    with tempfile.TemporaryFile() as errors:
        proc = subprocess.Popen(["dpkg-deb", option, package], stdout=subprocess.PIPE, stderr=errors)
        try:
            with tarfile.open(fileobj=proc.stdout, mode="r|*") as archive:
                yield archive
            while proc.stdout.read(65536):
                pass
            if proc.wait() != 0:
                errors.seek(0)
                stderr = errors.read().decode("utf-8", "replace")
                fail(f"dpkg-deb {option}: {stderr}")
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
            proc.stdout.close()


def audit(package, name, version, arch):
    for field, expected in (("Package", name), ("Version", version), ("Architecture", arch)):
        actual = subprocess.run(["dpkg-deb", "--field", package, field], check=True, capture_output=True, text=True).stdout.strip()
        if actual != expected:
            fail(f"{field}: expected {expected}, got {actual}")
    for archive in members(package, "--ctrl-tarfile"):
        for entry in archive:
            path = entry.name.removeprefix("./").rstrip("/")
            if path in ("", ".") and entry.isdir():
                continue
            if path not in ("control", "md5sums") or not entry.isfile():
                fail(f"unexpected control archive entry: {entry.name}")
    seen = set()
    links = set()
    required = {f"opt/{name}/chrome-sandbox": 0o4755, f"opt/{name}/install-update": 0o755,
                f"usr/share/applications/{name}.desktop": 0o644}
    menu = f"usr/share/applications/{name}.desktop"
    parents = {"", ".", "opt", "usr", "usr/share", "usr/share/applications"}
    for archive in members(package, "--fsys-tarfile"):
        for entry in archive:
            raw = entry.name.removeprefix("./").rstrip("/")
            path = posixpath.normpath(raw or ".")
            if raw.startswith("/") or path != (raw or ".") or path == ".." or path.startswith("../"):
                fail(f"unsafe path: {entry.name}")
            if path in seen:
                fail(f"duplicate path: {path}")
            seen.add(path)
            if not (path in parents or path == f"opt/{name}" or path.startswith(f"opt/{name}/") or path == menu):
                fail(f"unexpected path: {path}")
            if entry.uid != 0 or entry.gid != 0:
                fail(f"non-root ownership: {path}")
            if any(key.startswith(("SCHILY.xattr.", "LIBARCHIVE.xattr.")) for key in entry.pax_headers):
                fail(f"extended attributes are not allowed: {path}")
            if not (entry.isfile() or entry.isdir() or entry.issym()):
                fail(f"unexpected entry type: {path}")
            if not entry.issym() and entry.mode & 0o022:
                fail(f"group/world writable entry: {path}")
            if path in parents and not entry.isdir():
                fail(f"non-directory parent: {path}")
            if entry.mode & 0o6000 and path != f"opt/{name}/chrome-sandbox":
                fail(f"unexpected privileged mode: {path}")
            if path in required and (not entry.isfile() or entry.mode != required[path]):
                fail(f"wrong type or mode: {path}")
            if entry.issym():
                target = posixpath.normpath(posixpath.join(posixpath.dirname(path), entry.linkname))
                if entry.linkname.startswith("/") or not target.startswith(f"opt/{name}/"):
                    fail(f"unsafe symlink: {path}")
                links.add(path)
            if path == menu:
                data = archive.extractfile(entry).read(65537).decode("utf-8")
                if len(data) > 65536 or [line for line in data.splitlines() if line.startswith("Exec=")] != [f"Exec=/opt/{name}/{name} %U"]:
                    fail("invalid system desktop Exec")
    if not required.keys() <= seen:
        fail(f"missing required entries: {sorted(required.keys() - seen)}")
    for path in seen:
        ancestor = posixpath.dirname(path)
        while ancestor not in ("", "."):
            if ancestor in links:
                fail(f"entry below symlink: {path}")
            ancestor = posixpath.dirname(ancestor)


if __name__ == "__main__":
    try:
        audit(*sys.argv[1:])
    except (ValueError, OSError, subprocess.SubprocessError, tarfile.TarError, UnicodeError) as error:
        print(str(error), file=sys.stderr)
        sys.exit(1)
