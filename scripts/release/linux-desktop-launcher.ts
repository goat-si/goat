// The one Linux desktop launcher GOAT 2 ships, and its .desktop entry (package-platform-release.ts puts both in the tar.gz).
import { PRESERVED_EXTRA_CA_CERTS_ENV } from "../../apps/desktop/src/app/linuxSandboxProbe.ts";
import type { ReleaseChannel } from "./release-types.ts";

/** The Linux desktop executable, and the base name of its .desktop file. */
export function linuxDesktopExeName(channel: ReleaseChannel): string {
  return channel === "nightly" ? "goat2-desktop-nightly" : "goat2-desktop";
}

export function linuxDesktopWrapperName(channel: ReleaseChannel): string {
  return channel === "nightly" ? "goat2-desktop-nightly.sh" : "goat2-desktop.sh";
}

export function buildLinuxDesktopWrapper(exeName: string): string {
  return [
    "#!/usr/bin/env sh",
    // Electron's node-options fuse removes NODE_EXTRA_CA_CERTS before the app runs; DesktopShellEnvironment.ts reads this name.
    'if [ -n "${NODE_EXTRA_CA_CERTS:-}" ]; then',
    `  export ${PRESERVED_EXTRA_CA_CERTS_ENV}="$NODE_EXTRA_CA_CERTS"`,
    'fi',
    'script="$0"',
    'while [ -L "$script" ]; do',
    '  dir=$(CDPATH= cd "$(dirname "$script")" && pwd)',
    '  target=$(readlink "$script")',
    '  case "$target" in /*) script="$target" ;; *) script="$dir/$target" ;; esac',
    "done",
    'dir=$(CDPATH= cd "$(dirname "$script")" && pwd) || exit 1',
    'if command -v ldd >/dev/null 2>&1; then',
    `  missing=$(LC_ALL=C ldd "$dir/${exeName}" 2>/dev/null | awk '$2 == "=>" && $3 == "not" && $4 == "found" { print $1 }' | sort -u)`,
    '  if [ -n "$missing" ]; then',
    "    printf 'GOAT 2: Missing Linux runtime libraries:\\n%s\\n' \"$missing\" >&2",
    '    echo "Install the runtime packages for your Ubuntu version: https://github.com/goat-si/goat/blob/goat2/docs/RELEASE.md#start-the-linux-desktop" >&2',
    '    exit 127',
    '  fi',
    'fi',
    'helper="$dir/chrome-sandbox"',
    // Match GOAT 1's helper check. Probe as the invoking user because sysctls alone miss per-process restrictions.
    // The app shows a start with --no-sandbox in Settings (apps/desktop/src/app/linuxSandboxProbe.ts).
    // On a nosuid mount the helper cannot become root and Chromium aborts, so it counts as not configured there.
    'if ! { [ -f "$helper" ] && [ -x "$helper" ] && [ "$(stat -Lc %u:%a -- "$helper" 2>/dev/null)" = 0:4755 ] &&',
    '    case ",$(findmnt -no OPTIONS -T "$helper" 2>/dev/null)," in *,nosuid,*) false ;; esac; }; then',
    '  if command -v unshare >/dev/null && ! unshare --user --map-root-user /bin/true 2>/dev/null; then',
    '    echo "GOAT 2: chrome-sandbox is not configured and user namespaces are restricted. Starting Electron with --no-sandbox." >&2',
    '    set -- --no-sandbox "$@"',
    '  fi',
    'fi',
    `exec "$dir/${exeName}" "$@"`,
    "",
  ].join("\n");
}

export function buildLinuxDesktopEntry(params: {
  readonly appName: string;
  readonly exeName: string;
  readonly channel: ReleaseChannel;
}): string {
  const wrapperName = linuxDesktopWrapperName(params.channel);
  // Match desktopChannel.ts `runtimeAppName` (passed to `app.setName`) and `scheme` so GNOME/KDE
  // associate notifications, windows, and xdg-open deep links with this desktop entry.
  const runtimeAppName = params.channel === "nightly" ? "GOAT 2 Nightly" : "GOAT 2";
  const scheme = params.channel === "nightly" ? "goat2-nightly" : "goat2";
  return [
    `# Extract the tarball and add its directory to PATH, or replace Exec=/TryExec= with the full path to ${wrapperName}.`,
    "[Desktop Entry]",
    "Type=Application",
    `Name=${params.appName}`,
    "Comment=GOAT 2 Desktop",
    `Exec=${wrapperName} %U`,
    `TryExec=${wrapperName}`,
    "Icon=icon",
    "Terminal=false",
    "Categories=Development;Utility;",
    `MimeType=x-scheme-handler/${scheme};`,
    `StartupWMClass=${runtimeAppName}`,
    "X-GNOME-UsesNotifications=true",
    `X-GOAT2-Binary=${params.exeName}`,
    `X-GOAT2-Channel=${params.channel}`,
    "",
  ].join("\n");
}
