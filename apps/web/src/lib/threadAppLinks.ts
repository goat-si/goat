// #5665: thread links a person can open from outside GOAT. GOAT 2 never registers goat-thread:// with the OS (GOAT 1 keeps
// it, apps/desktop/src/mainReady.ts), so the desktop app links a thread in its own channel scheme (goat2://,
// goat2-nightly://, which apps/desktop/src/app/deepLinks.ts parseAppThreadLink reads) and a page in a browser links it at
// its own origin. goat-thread://v1/<id> stays the in-app form agents write. Kept free of other imports: the sidebar's
// copy shortcut loads it with the entry bundle (P14-5).

export type ThreadLinkBase =
  | { readonly kind: "scheme"; readonly scheme: string }
  | { readonly kind: "origin"; readonly origin: string };

const CHANNEL_SCHEME = /^goat2(?:-[a-z0-9]+)?:$/;

/** Where this page's thread links point: the desktop channel scheme it is served from, its http(s) origin, or nowhere. */
export function threadLinkBase(
  loc: Pick<Location, "protocol" | "origin"> | undefined = typeof window !== "undefined" ? window.location : undefined,
): ThreadLinkBase | null {
  if (!loc) return null;
  if (CHANNEL_SCHEME.test(loc.protocol)) return { kind: "scheme", scheme: loc.protocol.slice(0, -1) };
  if ((loc.protocol === "http:" || loc.protocol === "https:") && loc.origin !== "null") return { kind: "origin", origin: loc.origin };
  return null;
}

/** `goat2-nightly://threads/<id>` or `https://<origin>/threads/<id>`, with `?machine=<node id>` for another machine's thread. */
export function threadAppLinkUrl(base: ThreadLinkBase, threadId: string, machineId?: string | null): string {
  const query = machineId ? "?machine=" + encodeURIComponent(machineId) : "";
  return (base.kind === "scheme" ? base.scheme + "://" : base.origin + "/") + "threads/" + encodeURIComponent(threadId) + query;
}

export interface ThreadStartPath {
  readonly threadId: string;
  readonly machineId: string | null;
  /** `?panel=1`: the thread opens with its right panel, holding the tab the opening page saved for it. */
  readonly panel?: true;
  /** The address to leave in place of the link: the root with the page's other query parameters and hash. */
  readonly rest: string;
}

/** A page opened at `/threads/<id>[?machine=<node id>]`: the thread to open. Ids are checked where the thread is opened. */
export function parseThreadStartPath(loc: Pick<Location, "pathname" | "search" | "hash">): ThreadStartPath | null {
  const match = /^\/threads\/([^/]+)\/?$/.exec(loc.pathname);
  if (!match?.[1]) return null;
  let threadId: string;
  try {
    threadId = decodeURIComponent(match[1]);
  } catch {
    return null;
  }
  const params = new URLSearchParams(loc.search);
  const machines = params.getAll("machine");
  if (machines.length > 1) return null;
  params.delete("machine");
  const panel = params.get("panel") === "1";
  params.delete("panel");
  const query = params.toString();
  return { threadId, machineId: machines[0] || null, ...(panel ? { panel: true } : {}), rest: "/" + (query ? "?" + query : "") + loc.hash };
}

const CHANNEL_THREAD_HREF = /^goat2(?:-[a-z0-9]+)?:\/\/threads\/(?:([^/?#\s]+)\/)?([^/?#\s]+)\/?(?:\?machine=([^&#\s]+))?$/i;

function decodedPart(part: string | undefined): string | null {
  if (part === undefined) return null;
  try {
    const decoded = decodeURIComponent(part);
    // The desktop's rule for a linked id (apps/desktop/src/app/deepLinks.ts): no separators, whitespace or controls.
    const ok = decoded.length > 0 && decoded.length <= 256 && decoded !== "." && decoded !== ".." && !/[/\\?#\s\u0000-\u001f\u007f]/.test(decoded);
    return ok ? decoded : null;
  } catch {
    return null;
  }
}

/**
 * A thread link Copy > Thread link wrote, found in a message: `goat2*://threads/[<environment>/]<id>[?machine=<node>]`, or
 * the same at this page's origin (`<origin>/threads/<id>`). GOAT renders it as its thread link (chat Markdown).
 */
export function parseThreadAppLinkHref(
  href: string,
  loc: Pick<Location, "origin"> | undefined = typeof window !== "undefined" ? window.location : undefined,
): { readonly threadId: string; readonly machineId: string | null } | null {
  let channel = CHANNEL_THREAD_HREF.exec(href);
  if (!channel && loc && loc.origin !== "null" && href.startsWith(loc.origin + "/threads/")) {
    channel = CHANNEL_THREAD_HREF.exec("goat2://" + href.slice(loc.origin.length + 1));
    if (channel?.[1] !== undefined) return null;
  }
  if (!channel) return null;
  const threadId = decodedPart(channel[2]);
  if (threadId === null) return null;
  if (channel[3] === undefined) return { threadId, machineId: null };
  const machineId = decodedPart(channel[3]);
  return machineId === null ? null : { threadId, machineId };
}
