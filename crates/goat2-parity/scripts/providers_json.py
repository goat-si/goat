#!/usr/bin/env python3
"""Rewrite each scenario's providers.json from the provider transcripts on disk.

Usage: python3 crates/goat2-parity/scripts/providers_json.py
Each scenarios/<scenario>/transcripts/<provider>.ndjson whose transcript_start metadata carries
"engine" (the scenario.json Engine value) and "authored" ({date, follows, reason}) becomes one
providers.json entry with its sha256, so a hand edit of a transcript only needs this rerun.
"""
import hashlib, json, pathlib, sys

PROVIDERS = ["claude", "cursor", "opencode", "antigravity", "grok", "pi"]
root = pathlib.Path(__file__).resolve().parent.parent / "scenarios"
for scenario in sorted(p for p in root.iterdir() if (p / "scenario.json").is_file()):
    entries = {}
    for provider in PROVIDERS:
        path = scenario / "transcripts" / f"{provider}.ndjson"
        if not path.is_file():
            continue
        data = path.read_bytes()
        start = json.loads(data.split(b"\n", 1)[0])
        meta = start.get("metadata") or {}
        if "engine" not in meta or "authored" not in meta:
            sys.exit(f"{path}: transcript_start metadata needs engine and authored")
        sha = hashlib.sha256(data).hexdigest()
        entries[provider] = {
            "engine": meta["engine"],
            "transcript": f"transcripts/{provider}.ndjson",
            "provenance": {
                "source": f"crates/goat2-parity/scenarios/{scenario.name}/transcripts/{provider}.ndjson",
                "commit": "none",
                "sourceSha256": sha,
                "sha256": sha,
                "authored": meta["authored"],
            },
        }
    out = scenario / "providers.json"
    if entries:
        out.write_text(json.dumps(entries, indent=2) + "\n")
    elif out.exists():
        out.unlink()
