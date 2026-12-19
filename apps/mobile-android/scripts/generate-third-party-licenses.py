#!/usr/bin/env python3
"""Generate apps/mobile-android/app/src/main/assets/third_party_licenses.json.

Resolves the real runtime dependencies of the Android production release build
via `./gradlew :app:dependencies --configuration productionReleaseRuntimeClasspath`,
reads each resolved module's POM (following `<parent>` POMs when metadata is
inherited) and archives in the local Gradle cache, and emits a schemaVersion 1
manifest matching `SettingsLicenseManifest.kt`.

Every notice text is read from an actual license/notice file found inside a
resolved artifact's `.jar`/`.aar` (including nested `classes.jar`) in the Gradle
cache, or — when an artifact ships no embedded license file — from the canonical
text of its declared license extracted from another resolved artifact on disk.
License texts are never synthesized from memory.

How to run (from `apps/mobile-android` or anywhere in the repository):

    export ANDROID_HOME="$HOME/Android/Sdk"
    export JAVA_HOME="$HOME/.gradle/jdks/eclipse_adoptium-17-amd64-linux.2"
    python3 apps/mobile-android/scripts/generate-third-party-licenses.py

Or, to reuse a previously captured `dependencies` output file without invoking
Gradle again:

    python3 apps/mobile-android/scripts/generate-third-party-licenses.py \\
        --deps-file /path/to/productionReleaseRuntimeClasspath.txt
"""

from __future__ import annotations

import argparse
import hashlib
import io
import json
import os
import re
import subprocess
import sys
import urllib.parse
import xml.etree.ElementTree as ET
import zipfile
from pathlib import Path

GRADLE_LINE_RE = re.compile(r"^[|+\\ ]*[+\\]---\s+(.+)$")

LICENSE_NAME_MAP = {
    "the apache software license, version 2.0": "Apache-2.0",
    "the apache license, version 2.0": "Apache-2.0",
    "apache license, version 2.0": "Apache-2.0",
    "apache-2.0": "Apache-2.0",
    "apache 2.0": "Apache-2.0",
    "lgpl-2.1-or-later": "LGPL-2.1-or-later",
    "gnu lesser general public license, version 2.1": "LGPL-2.1-or-later",
}

LICENSE_URL_MAP = {
    "http://www.apache.org/licenses/license-2.0.txt": "Apache-2.0",
    "https://www.apache.org/licenses/license-2.0.txt": "Apache-2.0",
    "http://www.apache.org/licenses/license-2.0": "Apache-2.0",
    "https://www.apache.org/licenses/license-2.0": "Apache-2.0",
    "https://www.gnu.org/licenses/old-licenses/lgpl-2.1": "LGPL-2.1-or-later",
    "http://www.gnu.org/licenses/old-licenses/lgpl-2.1.txt": "LGPL-2.1-or-later",
}

NOTICE_FILENAME_KEYWORDS = (
    "LICENSE",
    "LICENCE",
    "NOTICE",
    "COPYING",
    "AL2.0",
    "LGPL",
)


def strip_ns(tag: str) -> str:
    return tag.split("}", 1)[-1] if "}" in tag else tag


def normalize_single_license(name: str | None, url: str | None) -> str:
    if name:
        key = " ".join(name.strip().split()).lower()
        if key in LICENSE_NAME_MAP:
            return LICENSE_NAME_MAP[key]
    if url:
        key = url.strip().lower()
        if key in LICENSE_URL_MAP:
            return LICENSE_URL_MAP[key]
    if name and name.strip():
        return " ".join(name.strip().split())
    if url and url.strip():
        return url.strip()
    return ""


def normalize_license_list(licenses: list[tuple[str | None, str | None]]) -> str:
    normalized: list[str] = []
    for name, url in licenses:
        spdx = normalize_single_license(name, url)
        if spdx and spdx not in normalized:
            normalized.append(spdx)
    if not normalized:
        return ""
    if len(normalized) == 1:
        return normalized[0]
    # Keep deterministic SPDX OR order (Apache-2.0 first when dual-licensed).
    normalized.sort(key=lambda s: (0 if s == "Apache-2.0" else 1, s))
    return " OR ".join(normalized)


def sanitize_http_url(raw: str | None) -> str | None:
    if not raw:
        return None
    candidate = raw.strip()
    parsed = urllib.parse.urlparse(candidate)
    if parsed.scheme.lower() in ("http", "https") and parsed.netloc:
        return candidate
    return None


def run_gradle_dependencies(android_dir: Path, configuration: str) -> str:
    cmd = [
        str(android_dir / "gradlew"),
        "--no-daemon",
        "--max-workers=3",
        "-Dorg.gradle.jvmargs=-Xmx4g",
        ":app:dependencies",
        "--configuration",
        configuration,
    ]
    proc = subprocess.run(
        cmd,
        cwd=str(android_dir),
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode != 0:
        sys.stderr.write(proc.stdout)
        sys.stderr.write(proc.stderr)
        raise RuntimeError(f"Gradle dependencies failed with exit code {proc.returncode}")
    return proc.stdout


def parse_resolved_modules(deps_output: str) -> list[tuple[str, str, str]]:
    modules: set[tuple[str, str, str]] = set()
    for line in deps_output.splitlines():
        match = GRADLE_LINE_RE.match(line)
        if not match:
            continue
        body = match.group(1).strip()
        if body.endswith("(c)"):
            # Skip dependency constraints; real resolved artifacts appear without (c).
            continue
        body = re.sub(r"\s+\([*cn]\)$", "", body).strip()
        if " -> " in body:
            left, right = body.split(" -> ", 1)
            parts = left.split(":")
            if len(parts) < 2:
                continue
            group, artifact = parts[0].strip(), parts[1].strip()
            version = right.strip().split()[0]
        else:
            parts = body.split(":")
            if len(parts) < 3:
                continue
            group, artifact = parts[0].strip(), parts[1].strip()
            version = parts[2].strip().split()[0]
        if group and artifact and version:
            modules.add((group, artifact, version))
    return sorted(modules, key=lambda item: (f"{item[0]}:{item[1]}", item[2]))


def find_pom(cache_dir: Path, group: str, artifact: str, version: str) -> Path | None:
    module_dir = cache_dir / group / artifact / version
    if not module_dir.exists():
        return None
    matches = sorted(module_dir.rglob(f"{artifact}-{version}.pom"))
    return matches[0] if matches else None


def parse_pom(
    pom_path: Path,
) -> tuple[list[tuple[str | None, str | None]], str | None, str | None, tuple[str, str, str] | None]:
    root = ET.parse(pom_path).getroot()
    licenses: list[tuple[str | None, str | None]] = []
    scm_url: str | None = None
    project_url: str | None = None
    parent: tuple[str, str, str] | None = None

    for child in root:
        tag = strip_ns(child.tag)
        if tag == "licenses":
            for lic in child:
                if strip_ns(lic.tag) != "license":
                    continue
                name: str | None = None
                url: str | None = None
                for field in lic:
                    ftag = strip_ns(field.tag)
                    if ftag == "name" and field.text:
                        name = field.text.strip()
                    elif ftag == "url" and field.text:
                        url = field.text.strip()
                if name or url:
                    licenses.append((name, url))
        elif tag == "url" and child.text:
            project_url = child.text.strip()
        elif tag == "scm":
            for field in child:
                if strip_ns(field.tag) == "url" and field.text:
                    scm_url = field.text.strip()
        elif tag == "parent":
            pg = pa = pv = None
            for field in child:
                ftag = strip_ns(field.tag)
                if ftag == "groupId" and field.text:
                    pg = field.text.strip()
                elif ftag == "artifactId" and field.text:
                    pa = field.text.strip()
                elif ftag == "version" and field.text:
                    pv = field.text.strip()
            if pg and pa and pv:
                parent = (pg, pa, pv)

    return licenses, scm_url, project_url, parent


def resolve_pom_metadata(
    cache_dir: Path,
    group: str,
    artifact: str,
    version: str,
    depth: int = 0,
) -> tuple[list[tuple[str | None, str | None]], str | None]:
    if depth > 6:
        return [], None
    pom_path = find_pom(cache_dir, group, artifact, version)
    if pom_path is None:
        return [], None
    licenses, scm_url, project_url, parent = parse_pom(pom_path)
    source_url = sanitize_http_url(scm_url) or sanitize_http_url(project_url)
    if parent and (not licenses or not source_url):
        parent_licenses, parent_url = resolve_pom_metadata(cache_dir, *parent, depth=depth + 1)
        if not licenses:
            licenses = parent_licenses
        if not source_url:
            source_url = parent_url
    return licenses, source_url


def extract_notice_files_from_zip(zf: zipfile.ZipFile, prefix: str = "") -> list[tuple[str, str]]:
    found: list[tuple[str, str]] = []
    for name in sorted(zf.namelist()):
        if name.endswith("/"):
            continue
        base = os.path.basename(name).upper()
        if any(keyword in base for keyword in NOTICE_FILENAME_KEYWORDS):
            raw = zf.read(name)
            text = raw.decode("utf-8", errors="replace").replace("\r\n", "\n").strip()
            if text:
                found.append((prefix + name, text))
        elif name.endswith(".jar"):
            inner_bytes = zf.read(name)
            try:
                with zipfile.ZipFile(io.BytesIO(inner_bytes)) as inner_zf:
                    found.extend(extract_notice_files_from_zip(inner_zf, prefix + name + "!"))
            except zipfile.BadZipFile:
                pass
    return found


def extract_module_notice_files(
    cache_dir: Path,
    group: str,
    artifact: str,
    version: str,
) -> list[tuple[str, str]]:
    module_dir = cache_dir / group / artifact / version
    if not module_dir.exists():
        return []
    found: list[tuple[str, str]] = []
    for pattern in ("*.aar", "*.jar"):
        for archive in sorted(module_dir.rglob(pattern)):
            if archive.name.endswith("-sources.jar") or archive.name.endswith("-javadoc.jar"):
                continue
            try:
                with zipfile.ZipFile(archive) as zf:
                    found.extend(extract_notice_files_from_zip(zf))
            except zipfile.BadZipFile:
                continue
    return found


def notice_sort_key(path_and_text: tuple[str, str]) -> tuple[int, str]:
    path = path_and_text[0].upper()
    base = os.path.basename(path.split("!")[-1])
    if base.startswith("LICENSE") or base.startswith("LICENCE"):
        return (0, path)
    if base.startswith("NOTICE"):
        return (1, path)
    return (2, path)


def combine_notice_files(files: list[tuple[str, str]]) -> str:
    seen_texts: set[str] = set()
    parts: list[str] = []
    for _, text in sorted(files, key=notice_sort_key):
        if text not in seen_texts:
            seen_texts.add(text)
            parts.append(text)
    return "\n\n---\n\n".join(parts)


def make_text_id(license_label: str, text: str, used_ids: dict[str, str]) -> str:
    slug = re.sub(r"[^a-z0-9]+", "-", license_label.lower()).strip("-") or "license"
    if slug not in used_ids or used_ids[slug] == text:
        return slug
    digest = hashlib.sha256(text.encode("utf-8")).hexdigest()[:8]
    return f"{slug}-{digest}"


def build_manifest(
    modules: list[tuple[str, str, str]],
    cache_dir: Path,
) -> dict:
    resolved_rows: list[dict] = []
    canonical_texts: dict[str, str] = {}

    for group, artifact, version in modules:
        raw_licenses, source_url = resolve_pom_metadata(cache_dir, group, artifact, version)
        license_label = normalize_license_list(raw_licenses)
        if not license_label:
            raise RuntimeError(
                f"Could not resolve license from POM for {group}:{artifact}:{version}"
            )
        files = extract_module_notice_files(cache_dir, group, artifact, version)
        notice_text = combine_notice_files(files) if files else None
        if notice_text and len(files) == 1 and license_label not in canonical_texts:
            canonical_texts[license_label] = notice_text
        resolved_rows.append(
            {
                "name": f"{group}:{artifact}",
                "version": version,
                "license": license_label,
                "sourceUrl": source_url,
                "noticeText": notice_text,
            }
        )

    texts_by_content: dict[str, str] = {}
    texts_map: dict[str, str] = {}
    entries: list[dict] = []

    for row in resolved_rows:
        notice_text = row["noticeText"]
        if not notice_text:
            notice_text = canonical_texts.get(row["license"])
        if not notice_text:
            raise RuntimeError(
                f"No real license text found on disk for {row['name']}:{row['version']} "
                f"(license: {row['license']})"
            )

        text_id = texts_by_content.get(notice_text)
        if text_id is None:
            text_id = make_text_id(row["license"], notice_text, texts_map)
            texts_by_content[notice_text] = text_id
            texts_map[text_id] = notice_text

        entries.append(
            {
                "kind": "package",
                "name": row["name"],
                "version": row["version"],
                "license": row["license"],
                "bundles": ["android"],
                "noticeTextId": text_id,
                "sourceUrl": row["sourceUrl"],
            }
        )

    return {
        "schemaVersion": 1,
        "texts": texts_map,
        "entries": entries,
    }


def main() -> int:
    script_path = Path(__file__).resolve()
    android_dir = script_path.parent.parent
    default_out = android_dir / "app/src/main/assets/third_party_licenses.json"
    default_cache = Path.home() / ".gradle/caches/modules-2/files-2.1"

    parser = argparse.ArgumentParser(
        description="Generate Android third_party_licenses.json from resolved Gradle runtime dependencies."
    )
    parser.add_argument(
        "--configuration",
        default="productionReleaseRuntimeClasspath",
        help="Gradle configuration to inspect (default: productionReleaseRuntimeClasspath).",
    )
    parser.add_argument(
        "--deps-file",
        type=Path,
        default=None,
        help="Optional pre-captured output of `./gradlew :app:dependencies --configuration ...`.",
    )
    parser.add_argument(
        "--gradle-cache",
        type=Path,
        default=default_cache,
        help=f"Gradle modules-2/files-2.1 cache path (default: {default_cache}).",
    )
    parser.add_argument(
        "--output",
        type=Path,
        default=default_out,
        help=f"Output manifest JSON path (default: {default_out}).",
    )
    args = parser.parse_args()

    if args.deps_file is not None:
        deps_output = args.deps_file.read_text(encoding="utf-8")
    else:
        deps_output = run_gradle_dependencies(android_dir, args.configuration)

    modules = parse_resolved_modules(deps_output)
    if not modules:
        raise RuntimeError("No resolved modules found in Gradle dependency output.")

    manifest = build_manifest(modules, args.gradle_cache)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(
        json.dumps(manifest, indent=2, ensure_ascii=False) + "\n",
        encoding="utf-8",
    )
    print(
        f"Wrote {len(manifest['entries'])} entries ({len(manifest['texts'])} unique license texts) "
        f"to {args.output}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
