# codex 0.180.0 app-server schema

- Source: installed `codex --version` = `codex-cli 0.180.0`
- Command: `codex app-server generate-json-schema --experimental --out schema/codex-0.180.0`
- Generated: 2026-12-27T20:07:15Z on Linux x86_64
- `--experimental` because the driver initializes with `experimentalApi: true` (as GOAT v1 does).
- Regenerate and diff with `scripts/codex-schema-refresh.sh`; never edit files in the bundle by hand.
