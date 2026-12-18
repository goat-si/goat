import { pathToFileURL } from "node:url";
import {
  ALLOW_UNSAFE_NO_SANDBOX_ENV,
  PRESERVED_EXTRA_CA_CERTS_ENV,
} from "../src/app/linuxSandboxProbe.ts";

/**
 * Builds a POSIX shell launcher for Linux AppImage / tarball distributions that:
 * 1. Preserves `NODE_EXTRA_CA_CERTS` in `GOAT2_PRESERVED_NODE_EXTRA_CA_CERTS` across Electron's
 *    `EnableNodeOptionsEnvironmentVariable=false` fuse.
 * 2. Probes Chromium sandbox readiness fail-closed (non-symlink `0:4755` `chrome-sandbox` OR working
 *    unprivileged user namespaces via `unshare --user --map-root-user /bin/true`).
 * 3. Refuses to silently downgrade to `--no-sandbox` unless `GOAT2_ALLOW_UNSAFE_NO_SANDBOX=1` is set.
 */
export function buildFailClosedLinuxAppImageWrapper(exeName: string): string {
  if (!/^[a-zA-Z0-9._-]+$/.test(exeName)) {
    throw new Error(`Invalid Linux desktop executable name: ${exeName}`);
  }
  return [
    "#!/bin/sh",
    "set -eu",
    'dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)',
    'if [ -n "${NODE_EXTRA_CA_CERTS:-}" ]; then',
    `  export ${PRESERVED_EXTRA_CA_CERTS_ENV}="$NODE_EXTRA_CA_CERTS"`,
    "fi",
    'helper="$dir/chrome-sandbox"',
    'sandbox_ok=0',
    'if [ ! -L "$helper" ] && [ -f "$helper" ] && [ -x "$helper" ] && [ "$(stat -c %u:%a -- "$helper" 2>/dev/null)" = "0:4755" ]; then',
    "  sandbox_ok=1",
    'elif command -v unshare >/dev/null 2>&1 && unshare --user --map-root-user /bin/true 2>/dev/null; then',
    "  sandbox_ok=1",
    "fi",
    'if [ "$sandbox_ok" -ne 1 ]; then',
    `  if [ "\${${ALLOW_UNSAFE_NO_SANDBOX_ENV}:-}" = "1" ]; then`,
    `    echo "GOAT 2: WARNING: starting with --no-sandbox because ${ALLOW_UNSAFE_NO_SANDBOX_ENV}=1 is set." >&2`,
    '    set -- --no-sandbox "$@"',
    "  else",
    '    echo "GOAT 2: refusing to start without Chromium sandbox. Configure root:4755 chrome-sandbox or enable unprivileged user namespaces." >&2',
    "    exit 1",
    "  fi",
    "fi",
    `exec "$dir/${exeName}" "$@"`,
    "",
  ].join("\n");
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const exeName = process.argv[2] ?? "goat2-desktop";
  process.stdout.write(buildFailClosedLinuxAppImageWrapper(exeName));
}
