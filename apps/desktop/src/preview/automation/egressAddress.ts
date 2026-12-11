// Address and hostname classification for the agent egress guard (egressGuard.ts): loopback,
// blocked private/metadata ranges, the private LAN ranges a person's own page may reach, and
// metadata hostnames. Pure functions over IP literals and hostnames; no DNS.
import * as NodeNet from "node:net";

const METADATA_HOSTNAMES: ReadonlySet<string> = new Set([
  "metadata.google.internal",
  "metadata.goog",
  "metadata",
  "instance-data",
  "instance-data.ec2.internal",
]);

export const LOOPBACK_IPV4 = new NodeNet.BlockList();
LOOPBACK_IPV4.addSubnet("127.0.0.0", 8, "ipv4");

// Private LAN ranges a person's own page may reach from its workers once no agent tab is active:
// RFC 1918 and IPv6 ULA. Link-local, CGNAT and the metadata endpoints stay outside.
const PRIVATE_LAN_IPV4 = new NodeNet.BlockList();
for (const [network, prefix] of [
  ["10.0.0.0", 8],
  ["172.16.0.0", 12],
  ["192.168.0.0", 16],
] as const) {
  PRIVATE_LAN_IPV4.addSubnet(network, prefix, "ipv4");
}
const PRIVATE_LAN_IPV6 = new NodeNet.BlockList();
PRIVATE_LAN_IPV6.addSubnet("fc00::", 7, "ipv6");
/** IMDS addresses inside the LAN ranges (AWS IPv6 IMDS). */
const LAN_METADATA_IPV6_GROUPS: ReadonlyArray<ReadonlyArray<number>> = [[0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254]];
/** Hostname suffixes that only resolve on the local network. */
const LAN_HOSTNAME_SUFFIXES: ReadonlyArray<string> = [".local", ".lan", ".home.arpa", ".localdomain"];

export const IPV4_MAPPED_V6 = new NodeNet.BlockList();
IPV4_MAPPED_V6.addSubnet("::ffff:0:0", 96, "ipv6");

export function stripBracketsAndZone(raw: string): string {
  let host = raw.trim();
  if (host.startsWith("[") && host.endsWith("]")) host = host.slice(1, -1);
  const zoneIdx = host.indexOf("%");
  if (zoneIdx !== -1) host = host.slice(0, zoneIdx);
  return host;
}

export function normalizeHost(raw: string): string {
  return stripBracketsAndZone(raw).toLowerCase().replace(/\.+$/, "");
}

export function parseIpv6Groups(address: string): number[] | null {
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
  const left = parts[0] ? parts[0].split(":") : [];
  const right = parts[1] ? parts[1].split(":") : [];
  const total = left.length + right.length;
  if (parts.length === 1 && total !== 8) return null;
  if (parts.length === 2 && total > 7) return null;
  const zeros = parts.length === 2 ? new Array<number>(8 - total).fill(0) : [];
  const groups: number[] = [];
  for (const part of left) {
    if (!/^[0-9a-f]{1,4}$/i.test(part)) return null;
    groups.push(Number.parseInt(part, 16));
  }
  groups.push(...zeros);
  for (const part of right) {
    if (!/^[0-9a-f]{1,4}$/i.test(part)) return null;
    groups.push(Number.parseInt(part, 16));
  }
  return groups.length === 8 ? groups : null;
}

export function embeddedIpv4FromGroups(high: number, low: number): string {
  return `${(high >> 8) & 0xff}.${high & 0xff}.${(low >> 8) & 0xff}.${low & 0xff}`;
}

/** True for RFC 1918 / IPv6 ULA addresses (and their IPv4-mapped forms), never for IMDS. */
export function isPrivateLanAddress(raw: string): boolean {
  const bare = stripBracketsAndZone(raw);
  const version = NodeNet.isIP(bare);
  if (version === 4) return PRIVATE_LAN_IPV4.check(bare, "ipv4");
  if (version !== 6) return false;
  const groups = parseIpv6Groups(bare);
  if (!groups) return false;
  if (IPV4_MAPPED_V6.check(bare, "ipv6")) {
    return isPrivateLanAddress(embeddedIpv4FromGroups(groups[6] ?? 0, groups[7] ?? 0));
  }
  if (LAN_METADATA_IPV6_GROUPS.some((imds) => imds.every((g, i) => groups[i] === g))) return false;
  return PRIVATE_LAN_IPV6.check(bare, "ipv6");
}

export function isLanHostname(host: string): boolean {
  if (NodeNet.isIP(host) !== 0 || host.length === 0) return false;
  if (!host.includes(".")) return true;
  return LAN_HOSTNAME_SUFFIXES.some((suffix) => host.endsWith(suffix) && host.length > suffix.length);
}

export function isLoopbackHostname(host: string): boolean {
  return host === "localhost" || host.endsWith(".localhost");
}

export function isExplicitLoopbackLiteral(host: string): boolean {
  const version = NodeNet.isIP(host);
  if (version === 4) return LOOPBACK_IPV4.check(host, "ipv4");
  if (version === 6) {
    const groups = parseIpv6Groups(host);
    return (
      groups !== null &&
      groups[0] === 0 && groups[1] === 0 && groups[2] === 0 && groups[3] === 0 &&
      groups[4] === 0 && groups[5] === 0 && groups[6] === 0 && groups[7] === 1
    );
  }
  return false;
}

export function isBlockedHostname(host: string): boolean {
  if (!host) return true;
  if (METADATA_HOSTNAMES.has(host)) return true;
  if (host.endsWith(".metadata.google.internal") || host.endsWith(".metadata.goog")) return true;
  if (host.endsWith(".internal") && (host.includes("metadata") || host.includes("instance-data"))) {
    return true;
  }
  return false;
}
