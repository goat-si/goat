// Direct route candidates of a paired machine (Part 8 TS-4): which network a candidate is on, the manual routes a
// person types on the phone, and the list a dial passes on. Pure TypeScript, shared by phone and web.
//
// A candidate is canonical text: `a.b.c.d:port`, `[v6]:port` (RFC 5952) or `<node>.<tailnet>.ts.net:port`. The phone's
// Pen dialer dials only private, Tailscale and MagicDNS candidates (IP literals: pen/internal/phoneoracle
// DialableDirectIP and DirectCandidate, which the Rust transport matches; names: goat2-mobile-transport
// pen/magicnames.rs); these rules match it so a route the form accepts is one the dialer keeps.

/** tailnet: 100.64.0.0/10 or fd7a:115c:a1e0::/48; magicdns: a `*.ts.net` name (resolved on the tailnet only); lan: RFC 1918 or other fc00::/7. */
export type DirectCandidateClass = "tailnet" | "magicdns" | "lan";

export type ManualRouteRefusal =
  | "empty"
  | "format"
  | "port"
  | "zone"
  | "public"
  | "loopback"
  | "link-local"
  | "multicast"
  | "unspecified"
  | "name";

export type ManualRouteResult =
  | { readonly ok: true; readonly route: string; readonly kind: DirectCandidateClass }
  | { readonly ok: false; readonly reason: ManualRouteRefusal };

/** Routes a person may add on the phone for one machine. */
export const MAX_MANUAL_DIRECT_ROUTES = 4;
/** Candidates one dial passes on: manual routes, then the pairing QR's (at most 4 each). */
export const MAX_DIRECT_ROUTES = 8;

type Ip = { readonly bytes: Uint8Array; readonly v6: boolean };

function parseIpv4(text: string): Uint8Array | null {
  const parts = text.split(".");
  if (parts.length !== 4) return null;
  const out = new Uint8Array(4);
  for (const [index, part] of parts.entries()) {
    if (!/^(0|[1-9][0-9]{0,2})$/.test(part)) return null;
    const value = Number(part);
    if (value > 255) return null;
    out[index] = value;
  }
  return out;
}

function parseIpv6(raw: string): Uint8Array | null {
  const text = raw.toLowerCase();
  if (!/^[0-9a-f:]+$/.test(text)) return null;
  const halves = text.split("::");
  if (halves.length > 2) return null;
  const groups = (part: string) => (part === "" ? [] : part.split(":"));
  const head = groups(halves[0] ?? "");
  const tail = halves.length === 2 ? groups(halves[1] ?? "") : [];
  const missing = 8 - head.length - tail.length;
  if (halves.length === 2 ? missing < 1 : missing !== 0) return null;
  const all = [...head, ...new Array<string>(halves.length === 2 ? missing : 0).fill("0"), ...tail];
  const out = new Uint8Array(16);
  for (const [index, group] of all.entries()) {
    if (!/^[0-9a-f]{1,4}$/.test(group)) return null;
    const value = parseInt(group, 16);
    out[index * 2] = value >> 8;
    out[index * 2 + 1] = value & 255;
  }
  return out;
}

/** RFC 5952 text: lowercase, no leading zeros, the first longest run of two or more zero groups as ::. */
function ipv6Text(ip: Uint8Array): string {
  const groups: Array<number> = [];
  for (let i = 0; i < 16; i += 2) groups.push(((ip[i] ?? 0) << 8) | (ip[i + 1] ?? 0));
  let best = -1;
  let bestLength = 1;
  for (let i = 0; i < 8; ) {
    if (groups[i] !== 0) {
      i++;
      continue;
    }
    let j = i;
    while (j < 8 && groups[j] === 0) j++;
    if (j - i > bestLength) {
      best = i;
      bestLength = j - i;
    }
    i = j;
  }
  const hex = (part: ReadonlyArray<number>) => part.map((g) => g.toString(16)).join(":");
  return best < 0 ? hex(groups) : hex(groups.slice(0, best)) + "::" + hex(groups.slice(best + bestLength));
}

function ipText(ip: Ip, port: number): string {
  return ip.v6 ? `[${ipv6Text(ip.bytes)}]:${port}` : `${ip.bytes.join(".")}:${port}`;
}

/** Why the dialer would drop this address, or its class. */
function ipClass(ip: Ip): DirectCandidateClass | Exclude<ManualRouteRefusal, "empty" | "format" | "port" | "zone" | "name"> {
  const b = ip.bytes;
  const at = (index: number) => b[index] ?? 0;
  if (!ip.v6) {
    if (b.every((byte) => byte === 0)) return "unspecified";
    if (at(0) === 127) return "loopback";
    if (at(0) === 169 && at(1) === 254) return "link-local";
    if (at(0) >= 224) return at(0) < 240 ? "multicast" : "public";
    if (at(0) === 100 && (at(1) & 0xc0) === 64) return "tailnet";
    if (at(0) === 10 || (at(0) === 172 && (at(1) & 0xf0) === 16) || (at(0) === 192 && at(1) === 168)) return "lan";
    return "public";
  }
  if (b.every((byte) => byte === 0)) return "unspecified";
  if (b.slice(0, 15).every((byte) => byte === 0) && at(15) === 1) return "loopback";
  if (at(0) === 0xfe && (at(1) & 0xc0) === 0x80) return "link-local";
  if (at(0) === 0xff) return "multicast";
  if ((at(0) & 0xfe) === 0xfc) {
    // fd7a:115c:a1e0::/48, Tailscale's ULA prefix.
    const tailscale = [0xfd, 0x7a, 0x11, 0x5c, 0xa1, 0xe0].every((byte, index) => at(index) === byte);
    return tailscale ? "tailnet" : "lan";
  }
  return "public";
}

const LABEL = /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/;

/** pen/internal/magicdns ValidName: lowercase, trailing dot dropped, at least `<node>.<tailnet>.ts.net`, LDH labels, <= 253 bytes. */
export function validMagicDnsName(raw: string): string | null {
  let name = raw.toLowerCase();
  if (name.endsWith(".")) name = name.slice(0, -1);
  if (name.length === 0 || name.length > 253) return null;
  const labels = name.split(".");
  if (labels.length < 4 || labels.at(-1) !== "net" || labels.at(-2) !== "ts") return null;
  return labels.every((label) => LABEL.test(label)) ? name : null;
}

function parsePort(text: string): number | null {
  if (!/^[0-9]{1,5}$/.test(text)) return null;
  const port = Number(text);
  return port >= 1 && port <= 65535 ? port : null;
}

/** The class of a canonical candidate, or null when it is not one the phone dials. */
export function classifyDirectCandidate(text: string): DirectCandidateClass | null {
  const parsed = parseManualDirectRoute(text, 0);
  return parsed.ok && parsed.route === text ? parsed.kind : null;
}

/** A tailnet address or a MagicDNS name: reachable only while Tailscale runs on both devices. */
export function isTailnetCandidate(text: string): boolean {
  const kind = classifyDirectCandidate(text);
  return kind === "tailnet" || kind === "magicdns";
}

/**
 * A route as a person types it: an IPv4, an IPv6 (bare or in brackets), or a MagicDNS name, with or without a port
 * (defaultPort when absent; 0 requires a port). Returns the canonical candidate or why it is refused.
 */
export function parseManualDirectRoute(input: string, defaultPort: number): ManualRouteResult {
  const text = input.trim();
  if (text === "") return { ok: false, reason: "empty" };
  if (text.includes("%")) return { ok: false, reason: "zone" };
  if (/[/@?#]/.test(text) || text.includes("://")) return { ok: false, reason: "format" };
  let host = text;
  let portText: string | null = null;
  const bracketed = /^\[([^\]]+)\](?::([^:]*))?$/.exec(text);
  if (bracketed !== null) {
    host = bracketed[1] ?? "";
    portText = bracketed[2] ?? null;
  } else if (text.split(":").length === 2) {
    const [left, right] = text.split(":");
    host = left ?? "";
    portText = right ?? "";
  }
  let port = defaultPort;
  if (portText !== null) {
    const parsed = parsePort(portText);
    if (parsed === null) return { ok: false, reason: "port" };
    port = parsed;
  }
  if (port < 1 || port > 65535) return { ok: false, reason: "port" };
  const v4 = /^[0-9.]+$/.test(host) ? parseIpv4(host) : null;
  if (/^[0-9.]+$/.test(host) && v4 === null) return { ok: false, reason: "format" };
  const v6 = v4 === null && host.includes(":") ? parseIpv6(host) : null;
  if (v4 === null && host.includes(":") && v6 === null) return { ok: false, reason: "format" };
  if (v4 !== null || v6 !== null) {
    const ip: Ip = v4 !== null ? { bytes: v4, v6: false } : { bytes: v6 as Uint8Array, v6: true };
    const kind = ipClass(ip);
    if (kind !== "tailnet" && kind !== "lan" && kind !== "magicdns") return { ok: false, reason: kind };
    return { ok: true, route: ipText(ip, port), kind };
  }
  const name = validMagicDnsName(host);
  if (name === null) return { ok: false, reason: "name" };
  return { ok: true, route: `${name}:${port}`, kind: "magicdns" };
}

/** The candidates one dial passes on: the phone's own routes first, then the paired ones, without repeats, capped. */
export function mergeDirectRoutes(manual: ReadonlyArray<string>, paired: ReadonlyArray<string>): string[] {
  const out: string[] = [];
  for (const route of [...manual.slice(0, MAX_MANUAL_DIRECT_ROUTES), ...paired]) {
    if (out.length >= MAX_DIRECT_ROUTES) break;
    if (!out.includes(route)) out.push(route);
  }
  return out;
}
