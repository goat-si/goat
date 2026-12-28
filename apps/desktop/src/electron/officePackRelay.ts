// Fetches Office viewer pack files for the renderer. They are GitHub release assets, which send no CORS header, so the page asks
// its own origin (/office-packs/<content hash>) and the main process relays the answer. The page cannot choose an address: only
// names listed in the packaged office-packs.json are served, each from its one release. The page checks every file against the
// hash in its own signed bundle before use, so this relay is not what makes a file trusted.
import { readFile } from "node:fs/promises";
import { join } from "node:path";
import { GOAT2_RELEASES_REPOSITORY } from "../app/desktopChannel.ts";

const RELEASE_BASE_URL = `https://github.com/${GOAT2_RELEASES_REPOSITORY}/releases/download`;
const ASSET_PATH = /^\/office-packs\/([0-9a-f]{64}\.(?:gz|bin))$/u;
const PACK_TAG = /^office-pack-[a-z]+-[0-9a-f]{16}$/u;
const RANGE = /^bytes=\d+-$/u;

export type RelayFetch = (url: string, init: { headers: Record<string, string>; signal: AbortSignal }) => Promise<Response>;

export interface OfficePackRelayOptions {
  /** The packaged web build, which holds office-packs.json. */
  readonly assetDirectory: string;
  readonly fetch: RelayFetch;
  /** A stand-in release server for development. See officePackBaseUrl. */
  readonly baseUrl?: string | undefined;
}

/** The release address, or a loopback stand-in that only a Dev build accepts. */
export function officePackBaseUrl(isDevChannel: boolean, override: string | undefined): string {
  if (!isDevChannel || !override) return RELEASE_BASE_URL;
  const url = URL.canParse(override) ? new URL(override) : null;
  if (url?.protocol !== "http:" || url.hostname !== "127.0.0.1") {
    throw new Error("GOAT2_OFFICE_PACK_BASE_URL must be an http://127.0.0.1 address");
  }
  return override.replace(/\/+$/u, "");
}

async function releaseTag(assetDirectory: string, name: string): Promise<string | null> {
  const index = JSON.parse(await readFile(join(assetDirectory, "office-packs.json"), "utf8")) as {
    assets?: Record<string, { tag?: unknown }>;
  };
  const tag = Object.hasOwn(index.assets ?? {}, name) ? index.assets?.[name]?.tag : undefined;
  return typeof tag === "string" && PACK_TAG.test(tag) ? tag : null;
}

export async function serveOfficePackAsset(request: Request, options: OfficePackRelayOptions): Promise<Response> {
  const { host, pathname } = new URL(request.url);
  if (host !== "app") return new Response(null, { status: 404 });
  if (request.method !== "GET") return new Response(null, { status: 405 });
  const name = ASSET_PATH.exec(pathname)?.[1];
  if (name === undefined) return new Response(null, { status: 404 });
  const tag = await releaseTag(options.assetDirectory, name).catch(() => null);
  if (tag === null) return new Response(null, { status: 404 });
  const range = request.headers.get("range");
  let upstream: Response;
  try {
    upstream = await options.fetch(`${options.baseUrl ?? RELEASE_BASE_URL}/${tag}/${name}`, {
      headers: range !== null && RANGE.test(range) ? { range } : {},
      signal: request.signal,
    });
  } catch {
    return new Response(null, { status: 502 });
  }
  const headers = new Headers({ "content-type": "application/octet-stream", "cache-control": "no-store" });
  for (const header of ["content-length", "content-range"]) {
    const value = upstream.headers.get(header);
    if (value !== null) headers.set(header, value);
  }
  return new Response(upstream.body, { status: upstream.status, headers });
}
