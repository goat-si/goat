import { isWindowsDrivePath } from "@goat2/client/path";

import { entryAt } from "./entryAt.ts";

export type CloneProtocol = "ssh" | "https";

const SCP_LIKE_URL = /^(?:[^@/\s]+@)?(\[[^\]@/\s]+\]|[^:/\s[\]]+):(?!\/)(.+)$/;
// Userinfo may contain `@`; the last one before the first slash separates the host.
const SSH_URL = /^ssh:\/\/(?:[^/\s]*@)?(\[[^\]@/\s]+\]|[^@:/\s]+)(:\d+)?\/(.+)$/;
const HTTPS_URL = /^https?:\/\/(?:[^/\s]*@)?(\[[^\]@/\s]+\]|[^@:/\s]+)(:\d+)?\/(.+)$/;

export function parseCloneUrl(url: string): {
  protocol: CloneProtocol;
  host: string;
  path: string;
  customPort: boolean;
  scp: boolean;
} | null {
  const trimmed = url.trim();
  const ssh = SSH_URL.exec(trimmed);
  if (ssh)
    return {
      protocol: "ssh",
      host: entryAt(ssh, 1),
      path: entryAt(ssh, 3),
      customPort: !!ssh[2],
      scp: false,
    };
  const https = HTTPS_URL.exec(trimmed);
  if (https)
    return {
      protocol: "https",
      host: entryAt(https, 1),
      path: entryAt(https, 3),
      customPort: !!https[2],
      scp: false,
    };
  const scp = SCP_LIKE_URL.exec(trimmed);
  if (scp)
    return {
      protocol: "ssh",
      host: entryAt(scp, 1),
      path: entryAt(scp, 2),
      customPort: false,
      scp: true,
    };
  return null;
}

const UNSAFE_SEGMENT = /^\.{1,2}$|[\\:*?"<>|\p{Cc}]|[ .]$/u;
const WINDOWS_DEVICE_NAME =
  /^(?:con|prn|aux|nul|conin\$|conout\$|com[0-9¹²³]|lpt[0-9¹²³])(?: *\.| *$)/i;

/**
 * The `<host>/<owner>/<repo>` folders ghq clones a URL into, or null for local paths and
 * anything with a folder that could leave the root.
 */
export function cloneUrlRepositoryPath(url: string): string | null {
  if (isWindowsDrivePath(url.trim())) return null;
  const parsed = parseCloneUrl(url);
  if (!parsed) return null;
  let pathSegments = (parsed.path.split(parsed.scp ? "?" : /[?#]/, 1)[0] ?? "")
    .split("/")
    .filter(Boolean);
  if (!parsed.scp) {
    try {
      pathSegments = pathSegments.map(decodeURIComponent);
    } catch {
      return null;
    }
    if (pathSegments.some((segment) => segment.includes("/"))) return null;
  }
  const segments = [parsed.host, ...pathSegments];
  const last = segments.at(-1) ?? "";
  if (last.endsWith(".git")) segments[segments.length - 1] = last.slice(0, -".git".length);
  if (
    segments.length < 2 ||
    segments.some((s) => s === "" || UNSAFE_SEGMENT.test(s) || WINDOWS_DEVICE_NAME.test(s))
  )
    return null;
  return segments.join("/");
}
