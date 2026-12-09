// Network egress policy and loopback SOCKS5 policy proxy for @goat2/browser-helper.
// Lifted and adapted from GOAT v1 apps/server/src/htmlRender/publicProxy.ts @ 916b5ccc1b2:
// resolve DNS once, reject the entire answer if any IP is disallowed, and connect only to
// the checked addresses (preventing direct, redirect, subrequest, and DNS-rebinding access
// to cloud metadata endpoints and private/non-public networks).
import * as NodeDnsPromises from "node:dns/promises";
import * as NodeNet from "node:net";
import * as NodeOs from "node:os";
import { agentBrowserPolicy, isBlockedBrowserHost } from "./browserPolicy.ts";

const MAX_URL_CHARS = 8192;
const MAX_EARLY_BYTES = 64 * 1024;
const SOCKS_HANDSHAKE_TIMEOUT_MS = 15_000;
const UPSTREAM_CONNECT_TIMEOUT_MS = 15_000;

/** Cloud metadata and instance-identity hostnames that are unconditionally refused. */
const METADATA_HOSTNAMES: ReadonlySet<string> = new Set([
  "metadata.google.internal",
  "metadata.goog",
  "metadata",
  "instance-data",
  "instance-data.ec2.internal",
]);

/** Non-loopback IPv4 ranges that are unconditionally refused (metadata, link-local, RFC1918, CGNAT, etc.). */
const BLOCKED_NON_LOOPBACK_IPV4 = new NodeNet.BlockList();
for (const [network, prefix] of [
  ["0.0.0.0", 8],
  ["10.0.0.0", 8],
  ["100.64.0.0", 10], // CGNAT + Alibaba Cloud metadata (100.100.100.200)
  ["169.254.0.0", 16], // Link-local + AWS/GCP/Azure/DO/Oracle metadata (169.254.169.254, 169.254.170.2)
  ["172.16.0.0", 12],
  ["192.0.0.0", 24], // RFC 6890 IETF protocol assignments (includes Oracle legacy IMDS 192.0.0.192)
  ["192.168.0.0", 16],
  ["198.18.0.0", 15],
  ["224.0.0.0", 3], // Multicast + reserved + broadcast
] as const) {
  BLOCKED_NON_LOOPBACK_IPV4.addSubnet(network, prefix, "ipv4");
}

const LOOPBACK_IPV4 = new NodeNet.BlockList();
LOOPBACK_IPV4.addSubnet("127.0.0.0", 8, "ipv4");

/** Non-loopback IPv6 ranges that are unconditionally refused. */
const BLOCKED_NON_LOOPBACK_IPV6 = new NodeNet.BlockList();
for (const [network, prefix] of [
  ["::ffff:0:0:0", 96], // RFC 2765 IPv4-translated IPv6
  ["64:ff9b:1::", 48], // Local-use NAT64
  ["2001::", 32], // Teredo
  ["fc00::", 7], // ULA (includes AWS IPv6 IMDS fd00:ec2::254)
  ["fe80::", 10], // Link-local
  ["fec0::", 10], // Deprecated site-local
  ["ff00::", 8], // Multicast
] as const) {
  BLOCKED_NON_LOOPBACK_IPV6.addSubnet(network, prefix, "ipv6");
}

const IPV4_MAPPED_V6 = new NodeNet.BlockList();
IPV4_MAPPED_V6.addSubnet("::ffff:0:0", 96, "ipv6");

const IPV4_COMPAT_OR_UNSPECIFIED_V6 = new NodeNet.BlockList();
IPV4_COMPAT_OR_UNSPECIFIED_V6.addSubnet("::", 96, "ipv6");

const NAT64_V6 = new NodeNet.BlockList();
NAT64_V6.addSubnet("64:ff9b::", 96, "ipv6");

const SIX_TO_FOUR_V6 = new NodeNet.BlockList();
SIX_TO_FOUR_V6.addSubnet("2002::", 16, "ipv6");

export interface ResolvedAddress {
  readonly address: string;
  readonly family: number;
}

export type HostLookupFn = (host: string) => Promise<ReadonlyArray<ResolvedAddress>>;

export type AddressClass = "public" | "loopback" | "blocked";

function stripBracketsAndZone(raw: string): string {
  let host = raw.trim();
  if (host.startsWith("[") && host.endsWith("]")) {
    host = host.slice(1, -1);
  }
  const zoneIdx = host.indexOf("%");
  if (zoneIdx !== -1) {
    host = host.slice(0, zoneIdx);
  }
  return host;
}

function normalizeHostname(raw: string): string {
  return stripBracketsAndZone(raw).toLowerCase().replace(/\.+$/, "");
}

function parseIpv6Groups(address: string): number[] | null {
  const bare = stripBracketsAndZone(address);
  const dotted = /(\d+)\.(\d+)\.(\d+)\.(\d+)$/.exec(bare);
  let text = bare;
  if (dotted && dotted[1] && dotted[2] && dotted[3] && dotted[4]) {
    const a = Number(dotted[1]);
    const b = Number(dotted[2]);
    const c = Number(dotted[3]);
    const d = Number(dotted[4]);
    if (a > 255 || b > 255 || c > 255 || d > 255) return null;
    text = `${bare.slice(0, dotted.index)}${((a << 8) | b).toString(16)}:${((c << 8) | d).toString(16)}`;
  }
  const parts = text.split("::");
  if (parts.length > 2) return null;
  const head = parts[0] ?? "";
  const tail = parts[1];
  const left = head ? head.split(":") : [];
  const right = tail ? tail.split(":") : [];
  const fill = tail === undefined ? 0 : 8 - left.length - right.length;
  if (fill < 0 || left.length + fill + right.length !== 8) return null;
  const rawGroups = [...left, ...Array<string>(fill).fill("0"), ...right];
  const groups: number[] = [];
  for (const g of rawGroups) {
    if (!/^[0-9a-fA-F]{1,4}$/.test(g)) return null;
    groups.push(Number.parseInt(g, 16));
  }
  return groups;
}

function ipv4FromGroups(high: number, low: number): string {
  return `${(high >> 8) & 0xff}.${high & 0xff}.${(low >> 8) & 0xff}.${low & 0xff}`;
}

function ownNonLoopbackAddresses(): NodeNet.BlockList {
  const own = new NodeNet.BlockList();
  let interfaces: NodeJS.Dict<NodeOs.NetworkInterfaceInfo[]>;
  try {
    interfaces = NodeOs.networkInterfaces();
  } catch {
    return own;
  }
  for (const entries of Object.values(interfaces)) {
    if (!entries) continue;
    for (const entry of entries) {
      const addr = stripBracketsAndZone(entry.address);
      const family = entry.family === "IPv6" ? "ipv6" : "ipv4";
      if (family === "ipv4" && LOOPBACK_IPV4.check(addr, "ipv4")) continue;
      if (family === "ipv6" && addr === "::1") continue;
      if (NodeNet.isIP(addr) !== 0) {
        own.addAddress(addr, family);
      }
    }
  }
  return own;
}

/** Classifies a resolved IP address into `"public"`, `"loopback"`, or `"blocked"`. */
export function classifyIpAddress(
  rawAddress: string,
  family?: number,
  ownNonLoopback: NodeNet.BlockList = ownNonLoopbackAddresses(),
): AddressClass {
  const addr = stripBracketsAndZone(rawAddress);
  const detected = family === 4 || family === 6 ? family : NodeNet.isIP(addr);
  if (detected === 4) {
    if (LOOPBACK_IPV4.check(addr, "ipv4")) return "loopback";
    if (BLOCKED_NON_LOOPBACK_IPV4.check(addr, "ipv4") || ownNonLoopback.check(addr, "ipv4")) {
      return "blocked";
    }
    return "public";
  }
  if (detected === 6) {
    const groups = parseIpv6Groups(addr);
    if (!groups) return "blocked";
    const isExactLoopback =
      groups[0] === 0 &&
      groups[1] === 0 &&
      groups[2] === 0 &&
      groups[3] === 0 &&
      groups[4] === 0 &&
      groups[5] === 0 &&
      groups[6] === 0 &&
      groups[7] === 1;
    if (isExactLoopback) return "loopback";

    if (IPV4_MAPPED_V6.check(addr, "ipv6")) {
      const high = groups[6] ?? 0;
      const low = groups[7] ?? 0;
      return classifyIpAddress(ipv4FromGroups(high, low), 4, ownNonLoopback);
    }
    if (IPV4_COMPAT_OR_UNSPECIFIED_V6.check(addr, "ipv6")) {
      return "blocked";
    }
    if (NAT64_V6.check(addr, "ipv6")) {
      const high = groups[6] ?? 0;
      const low = groups[7] ?? 0;
      // NAT64 wrapping loopback or private/metadata IPv4 is always blocked.
      return classifyIpAddress(ipv4FromGroups(high, low), 4, ownNonLoopback) === "public"
        ? "public"
        : "blocked";
    }
    if (SIX_TO_FOUR_V6.check(addr, "ipv6")) {
      const high = groups[1] ?? 0;
      const low = groups[2] ?? 0;
      return classifyIpAddress(ipv4FromGroups(high, low), 4, ownNonLoopback) === "public"
        ? "public"
        : "blocked";
    }
    if (BLOCKED_NON_LOOPBACK_IPV6.check(addr, "ipv6") || ownNonLoopback.check(addr, "ipv6")) {
      return "blocked";
    }
    return "public";
  }
  return "blocked";
}

export function isMetadataHostname(rawHost: string): boolean {
  const host = normalizeHostname(rawHost);
  if (!host) return true;
  if (METADATA_HOSTNAMES.has(host)) return true;
  if (host.endsWith(".metadata.google.internal") || host.endsWith(".metadata.goog")) return true;
  return false;
}

/** Track 6A-2: the person's live agent browser policy refuses this normalized host (agent access off, or blocked). */
export function agentPolicyBlocksHost(host: string): boolean {
  const policy = agentBrowserPolicy();
  if (!policy.agentAccess) return true;
  if (policy.blockedBrowserHosts.length === 0) return false;
  let canonical = host;
  if (NodeNet.isIP(host) === 6) {
    try {
      canonical = new URL(`http://[${host}]/`).hostname;
    } catch {
      return true;
    }
  }
  return isBlockedBrowserHost(canonical, policy.blockedBrowserHosts);
}

/** True only when the literal hostname explicitly names loopback (`localhost`, `*.localhost`, `127.x.x.x`, `::1`). */
export function isExplicitLoopbackHost(rawHost: string): boolean {
  const host = normalizeHostname(rawHost);
  if (host === "localhost" || host.endsWith(".localhost")) return true;
  const ipFamily = NodeNet.isIP(host);
  if (ipFamily === 0) return false;
  return classifyIpAddress(host, ipFamily) === "loopback";
}

/**
 * Checks whether an HTTP(S) hostname is allowed before network connection:
 * - Always refuses cloud metadata hostnames and blocked private/link-local IP literals.
 * - Allows explicit loopback literals/localhost only when `allowLoopback` is true.
 * - Domain names still undergo DNS-before-connect verification in the SOCKS5 policy proxy.
 */
export function isAllowedEgressHost(
  rawHost: string,
  options?: { readonly allowLoopback?: boolean },
): boolean {
  const allowLoopback = options?.allowLoopback ?? true;
  const host = normalizeHostname(rawHost);
  if (!host) return false;
  if (agentPolicyBlocksHost(host)) return false;
  if (isMetadataHostname(host)) return false;

  const ipFamily = NodeNet.isIP(host);
  if (ipFamily !== 0) {
    const cls = classifyIpAddress(host, ipFamily);
    if (cls === "blocked") return false;
    if (cls === "loopback") return allowLoopback;
    return true;
  }
  if ((host === "localhost" || host.endsWith(".localhost")) && !allowLoopback) {
    return false;
  }
  return true;
}

/**
 * Validates navigation URLs before dispatch:
 * allows `about:blank`, `data:`, and `http:`/`https:` whose host passes egress policy;
 * refuses `file:`, `javascript:`, `chrome:`, metadata hostnames, and blocked private/link-local IPs
 * (including hex/octal/decimal/IPv6-mapped encodings normalized by `new URL`).
 */
export function isAllowedNavigationUrl(
  raw: string,
  options?: { readonly allowLoopback?: boolean },
): boolean {
  if (raw.length === 0 || raw.length > MAX_URL_CHARS) return false;
  if (/[\x00-\x1f\x7f]/.test(raw)) return false;
  if (raw.toLowerCase() === "about:blank") return true;
  try {
    const parsed = new URL(raw);
    if (parsed.protocol === "data:") return true;
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return false;
    return isAllowedEgressHost(parsed.hostname, options);
  } catch {
    return false;
  }
}

/** Checks whether a subrequest (HTTP/HTTPS/WS/WSS) from `initiatorUrl` to `targetUrl` should be allowed. */
export function isAllowedSubrequest(
  targetUrl: string,
  initiatorUrl: string | undefined,
  options?: { readonly allowLoopback?: boolean },
): boolean {
  if (targetUrl.length === 0 || targetUrl.length > MAX_URL_CHARS) return false;
  if (/[\x00-\x1f\x7f]/.test(targetUrl)) return false;
  let parsedTarget: URL;
  try {
    parsedTarget = new URL(targetUrl);
  } catch {
    return false;
  }
  const isNetworkScheme =
    parsedTarget.protocol === "http:" ||
    parsedTarget.protocol === "https:" ||
    parsedTarget.protocol === "ws:" ||
    parsedTarget.protocol === "wss:";
  if (!isNetworkScheme) {
    // Allow non-network browser-internal schemes like data:/blob:/about: for subresources.
    return parsedTarget.protocol === "data:" || parsedTarget.protocol === "blob:" || parsedTarget.protocol === "about:";
  }
  const allowLoopback = options?.allowLoopback ?? true;
  if (!isAllowedEgressHost(parsedTarget.hostname, { allowLoopback })) {
    return false;
  }
  // Prevent external public pages, data: docs, and about:blank iframes from probing loopback services.
  if (isExplicitLoopbackHost(parsedTarget.hostname)) {
    if (!allowLoopback) return false;
    if (!initiatorUrl) return false;
    try {
      const parsedInitiator = new URL(initiatorUrl);
      if (parsedInitiator.protocol !== "http:" && parsedInitiator.protocol !== "https:") {
        return false;
      }
      return isExplicitLoopbackHost(parsedInitiator.hostname);
    } catch {
      return false;
    }
  }
  return true;
}

const defaultLookup: HostLookupFn = async (host) => {
  const results = await NodeDnsPromises.lookup(host, { all: true, verbatim: true });
  return results.map((entry) => ({ address: entry.address, family: entry.family }));
};

/**
 * Resolves `rawHost` once and validates every returned address against egress policy.
 * Rejects the entire answer if any IP is blocked, or if a non-loopback hostname resolves to loopback
 * (blocking DNS rebinding to localhost and cloud metadata/private IPs).
 */
export async function resolveAllowedAddresses(
  rawHost: string,
  options?: {
    readonly allowLoopback?: boolean;
    readonly lookup?: HostLookupFn;
  },
): Promise<ReadonlyArray<ResolvedAddress> | null> {
  const allowLoopback = options?.allowLoopback ?? true;
  const lookup = options?.lookup ?? defaultLookup;
  const host = normalizeHostname(rawHost);
  if (!host || isMetadataHostname(host)) return null;
  // Checked before any DNS lookup, for every SOCKS5 CONNECT (WebSockets and redirects included).
  if (agentPolicyBlocksHost(host)) return null;

  const own = ownNonLoopbackAddresses();
  const literalFamily = NodeNet.isIP(host);
  if (literalFamily !== 0) {
    const cls = classifyIpAddress(host, literalFamily, own);
    if (cls === "blocked") return null;
    if (cls === "loopback" && !allowLoopback) return null;
    return [{ address: host, family: literalFamily }];
  }

  let addresses: ReadonlyArray<ResolvedAddress>;
  try {
    addresses = await lookup(host);
  } catch {
    return null;
  }
  if (addresses.length === 0) return null;

  const explicitLoopback = isExplicitLoopbackHost(host);
  for (const entry of addresses) {
    const cls = classifyIpAddress(entry.address, entry.family, own);
    if (cls === "blocked") return null;
    if (cls === "loopback" && (!allowLoopback || !explicitLoopback)) return null;
  }
  return addresses;
}

// SOCKS5 (RFC 1928) reply: VER=5, REP=code, RSV=0, ATYP=1, BND.ADDR=0.0.0.0, BND.PORT=0
function socks5Reply(code: number): Buffer {
  return Buffer.from([5, code, 0, 1, 0, 0, 0, 0, 0, 0]);
}

function refuseSocks5(client: NodeNet.Socket, code: number): void {
  if (client.destroyed) return;
  client.end(socks5Reply(code), () => client.destroy());
}

interface ParsedSocks5Request {
  readonly command: number;
  readonly host: string;
  readonly port: number;
  readonly rest: Buffer;
}

function parseSocks5Request(data: Buffer): ParsedSocks5Request | "short" | null {
  if (data.length < 5) return "short";
  const ver = data[0];
  const cmd = data[1];
  const rsv = data[2];
  const atyp = data[3];
  if (ver !== 5 || cmd === undefined || rsv !== 0 || atyp === undefined) return null;

  let end = -1;
  if (atyp === 1) {
    end = 10;
  } else if (atyp === 3) {
    const domainLen = data[4];
    if (domainLen === undefined) return "short";
    end = 7 + domainLen;
  } else if (atyp === 4) {
    end = 22;
  } else {
    return null;
  }
  if (data.length < end) return "short";

  let host: string;
  if (atyp === 1) {
    host = [...data.subarray(4, 8)].join(".");
  } else if (atyp === 3) {
    const domainLen = data[4] ?? 0;
    host = data.subarray(5, 5 + domainLen).toString("latin1");
  } else {
    host = Array.from({ length: 8 }, (_, idx) => data.readUInt16BE(4 + idx * 2).toString(16)).join(":");
  }
  const port = data.readUInt16BE(end - 2);
  return { command: cmd, host, port, rest: data.subarray(end) };
}

export interface EgressPolicyProxyOptions {
  readonly allowLoopback?: boolean;
  readonly authorizeLoopback?: (host: string, port: number) => boolean;
  readonly lookup?: HostLookupFn;
}

export interface EgressPolicyProxy {
  readonly port: number;
  readonly proxyUrl: string;
  close(): Promise<void>;
}

/**
 * Starts a loopback SOCKS5 proxy enforcing egress policy with single-shot DNS resolution
 * and pinned IP connect (no DNS rebinding, covers direct/redirect/subrequest/WebSocket egress).
 */
export async function startEgressPolicyProxy(options?: EgressPolicyProxyOptions): Promise<EgressPolicyProxy> {
  const allowLoopback = options?.allowLoopback ?? true;
  const authorizeLoopback = options?.authorizeLoopback;
  const lookup = options?.lookup ?? defaultLookup;
  const sockets = new Set<NodeNet.Socket>();

  const track = (socket: NodeNet.Socket): NodeNet.Socket => {
    sockets.add(socket);
    socket.on("close", () => sockets.delete(socket));
    socket.on("error", () => socket.destroy());
    return socket;
  };

  const server = NodeNet.createServer((client) => {
    track(client);
    client.setTimeout(SOCKS_HANDSHAKE_TIMEOUT_MS, () => client.destroy());

    let data: Buffer = Buffer.alloc(0);
    let greeted = false;

    const onData = (chunk: Buffer): void => {
      if (data.length + chunk.length > MAX_EARLY_BYTES) {
        client.destroy();
        return;
      }
      data = Buffer.concat([data, chunk]);
      if (!greeted) {
        if (data.length < 2) return;
        const nmethods = data[1] ?? 0;
        if (data.length < 2 + nmethods) return;
        if (data[0] !== 5 || !data.subarray(2, 2 + nmethods).includes(0)) {
          client.end(Buffer.from([5, 0xff]), () => client.destroy());
          return;
        }
        data = data.subarray(2 + nmethods);
        greeted = true;
        client.write(Buffer.from([5, 0]));
      }

      const request = parseSocks5Request(data);
      if (request === "short") return;
      client.off("data", onData);
      if (request === null || request.command !== 1 || request.port === 0) {
        refuseSocks5(client, 7);
        return;
      }

      const early: Buffer[] = request.rest.length > 0 ? [request.rest] : [];
      let earlyBytes = request.rest.length;
      const holdEarly = (extra: Buffer): void => {
        earlyBytes += extra.length;
        if (earlyBytes > MAX_EARLY_BYTES) {
          client.destroy();
          return;
        }
        early.push(extra);
      };
      client.on("data", holdEarly);

      const allowLoopbackForRequest =
        allowLoopback && (authorizeLoopback ? authorizeLoopback(request.host, request.port) : true);
      void resolveAllowedAddresses(request.host, { allowLoopback: allowLoopbackForRequest, lookup })
        .then((addresses) => {
          if (client.destroyed) return;
          client.off("data", holdEarly);
          if (addresses === null || addresses.length === 0) {
            // RFC 1928 0x02 = connection not allowed by ruleset
            refuseSocks5(client, 2);
            return;
          }
          const firstAddr = addresses[0];
          if (!firstAddr) {
            refuseSocks5(client, 2);
            return;
          }
          client.pause();
          let connected = false;
          const upstream = NodeNet.connect({
            host: request.host,
            port: request.port,
            autoSelectFamily: true,
            lookup: (_hostname, lookupOpts, callback) => {
              if (lookupOpts.all) {
                callback(
                  null,
                  addresses.map((entry) => ({ address: entry.address, family: entry.family })),
                );
              } else {
                callback(null, firstAddr.address, firstAddr.family);
              }
            },
          });
          sockets.add(upstream);
          upstream.on("close", () => {
            sockets.delete(upstream);
            if (connected) client.destroy();
          });
          upstream.setTimeout(UPSTREAM_CONNECT_TIMEOUT_MS, () => {
            upstream.destroy();
            if (!connected && !client.destroyed) {
              refuseSocks5(client, 4);
            }
          });
          upstream.once("connect", () => {
            connected = true;
            upstream.setTimeout(0);
            client.setTimeout(0);
            if (client.destroyed) {
              upstream.destroy();
              return;
            }
            client.write(socks5Reply(0));
            for (const buf of early) {
              upstream.write(buf);
            }
            client.resume();
            upstream.pipe(client);
            client.pipe(upstream);
          });
          upstream.on("error", () => {
            upstream.destroy();
            if (!connected && !client.destroyed) {
              refuseSocks5(client, 4);
            } else if (connected) {
              client.destroy();
            }
          });
          client.on("close", () => upstream.destroy());
        })
        .catch(() => {
          client.off("data", holdEarly);
          refuseSocks5(client, 1);
        });
    };

    client.on("data", onData);
  });

  await new Promise<void>((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => {
      server.off("error", reject);
      resolve();
    });
  });

  const addr = server.address();
  const port = typeof addr === "object" && addr !== null ? addr.port : 0;
  if (port <= 0) {
    server.close();
    throw new Error("Egress policy proxy failed to bind loopback port");
  }

  let closed = false;
  return {
    port,
    proxyUrl: `socks5://127.0.0.1:${port}`,
    async close(): Promise<void> {
      if (closed) return;
      closed = true;
      for (const socket of sockets) {
        socket.destroy();
      }
      await new Promise<void>((resolve) => {
        server.close(() => resolve());
      });
    },
  };
}
