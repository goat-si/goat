# codex 0.179.0 app-server schema

- Source: installed `codex --version` = `codex-cli 0.179.0`
- Command: `codex app-server generate-json-schema --experimental --out schema/codex-0.179.0`
- Generated: 2026-12-20T19:00:38Z on Linux x86_64
- `--experimental` because the driver initializes with `experimentalApi: true` (as GOAT v1 does).
- Regenerate and diff with `scripts/codex-schema-refresh.sh`; never edit files in the bundle by hand.
