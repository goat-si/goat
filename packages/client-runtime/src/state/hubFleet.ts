import type {
  HostPressureLevel,
  HostStatusEntry,
  HubParityResult,
  OpenCodexHubRelayWarning,
  OpenCodexInventorySnapshot,
} from "@goat/contracts";
import { homeLocalFallback, openCodexPairVerdict } from "@goat/shared/opencodexCompat";

import {
  hubLinkFacts,
  hubLinkWarningLabel,
  type HubLinkText,
  type HubLinkView,
} from "./hubLinkTraffic.ts";

/**
 * The goatclaw hub as Fleet and Settings → Hub show it: the OpenCodex Home among the hosts a
 * client reads, and every device that is linked to it or reachable from it. One projection, so a
 * device reads the same in both places and on mobile.
 */

export type HubTransport = "remote-link" | "hub-client" | "standalone";
export type HubLinkState = OpenCodexInventorySnapshot["link"]["links"][number]["state"];
export type HubLinkDirection = NonNullable<
  OpenCodexInventorySnapshot["link"]["links"][number]["direction"]
>;
export type HubVersionVerdict = "compatible" | "degraded" | "incompatible";

export interface HubDevice extends HubLinkView {
  readonly alias: string;
  readonly transport: HubTransport;
  /** Whether the device's own host status answered; `not-connected` when GOAT here has no connection to it. */
  readonly reachability: HostStatusEntry["reachability"] | "not-connected";
  /** The Home's tunnel for this link; null for devices that are not Remote Link Children. */
  readonly tunnel: HubLinkState | null;
  /** Who opens the link's SSH; only a hub-initiated link has routes the Home can change. */
  readonly linkDirection: HubLinkDirection | null;
  readonly parity: HubParityResult | null;
  /** The running service's version, else the one `ocx --version` printed. */
  readonly version: string | null;
  /** The device's ocx outlasted the inventory's bound, so its OpenCodex is unknown. */
  readonly slow?: true;
  /** Null while the device's OpenCodex has not been read. */
  readonly versionVerdict: HubVersionVerdict | null;
  /** Whether OpenCodex lets this device use its own providers (OCX-11); unknown before OCX-11. */
  readonly fallback: "on" | "off" | "unknown";
  readonly pressure: HostPressureLevel | null;
}

export interface HubSnapshot {
  readonly homeName: string | null;
  readonly homeVersion: string | null;
  readonly homeHealthy: boolean;
  /** Key of the source that reported the Home, so callers can mark its row. */
  readonly homeKey: string;
  readonly devices: ReadonlyArray<HubDevice>;
}

export interface HubSource {
  readonly key: string;
  /** How the client names this machine; matched with the Home's link alias. */
  readonly label: string;
  readonly entry: HostStatusEntry | null | undefined;
}

export const HUB_TRANSPORT_LABEL: Record<HubTransport, string> = {
  "remote-link": "Remote Link Child",
  "hub-client": "Hub client",
  standalone: "Standalone",
};

const opencodexOf = (entry: HostStatusEntry | null | undefined) =>
  entry?.reachability === "ok" ? entry.metrics?.opencodex : undefined;

/** Null when no host this client reads is an OpenCodex Home. */
export function hubSnapshot(sources: ReadonlyArray<HubSource>): HubSnapshot | null {
  const home = sources.find((source) => opencodexOf(source.entry)?.link.role === "home");
  const inventory = opencodexOf(home?.entry);
  if (home === undefined || inventory === undefined) return null;
  const byAlias = new Map<string, HubSource>();
  for (const source of sources) {
    if (source === home) continue;
    for (const alias of [source.entry?.host, source.label]) {
      if (alias && !byAlias.has(alias)) byAlias.set(alias, source);
    }
  }
  type LinkRow = (typeof inventory.link.links)[number];
  const device = (alias: string, source: HubSource | undefined, link: LinkRow | null) => {
    const tunnel = link?.state ?? null;
    const remote = opencodexOf(source?.entry);
    const transport: HubTransport =
      tunnel !== null
        ? "remote-link"
        : remote?.hubClient?.state === "connected"
          ? "hub-client"
          : "standalone";
    const permission = remote === undefined ? undefined : homeLocalFallback(remote);
    return {
      alias,
      transport,
      reachability: source?.entry?.reachability ?? "not-connected",
      tunnel,
      linkDirection: link?.direction ?? null,
      parity: source?.entry?.parity ?? null,
      version: remote?.runtime.version ?? remote?.binaries[0]?.version ?? null,
      ...(remote?.slow ? { slow: true as const } : {}),
      versionVerdict:
        remote === undefined || !remote.installed || transport === "standalone"
          ? null
          : openCodexPairVerdict(inventory.runtime, remote.runtime, [
              transport === "remote-link" ? "remoteLink" : "hubClient",
            ]),
      fallback: permission === undefined ? "unknown" : permission ? "on" : "off",
      pressure: source?.entry?.pressure?.level ?? null,
      traffic: link?.traffic ?? null,
      route: link?.route ?? null,
      linkTransport: link?.transport ?? null,
    } satisfies HubDevice;
  };
  const linked = inventory.link.links.map((link) =>
    device(link.alias, byAlias.get(link.alias), link),
  );
  const seen = new Set<HubSource>(linked.flatMap((entry) => byAlias.get(entry.alias) ?? []));
  // Only machines that answered: a device that cannot be read cannot be joined either.
  const others = sources.flatMap((source) =>
    source === home || seen.has(source) || source.entry?.reachability !== "ok"
      ? []
      : [device(source.entry.host ?? source.label, source, null)],
  );
  return {
    homeName: inventory.link.homeName ?? null,
    homeVersion: inventory.runtime.version ?? null,
    homeHealthy: inventory.runtime.healthy,
    homeKey: home.key,
    devices: [...linked, ...others],
  };
}

export interface HubRelayWarningSource {
  readonly key: string;
  readonly label: string;
  readonly warning: OpenCodexHubRelayWarning;
}

/**
 * Each machine's own relay warning: its Children together passed its threshold in 24 hours. A
 * Home whose last link went reads standalone and keeps it for that day, whichever machine is Home.
 */
export function hubRelayWarnings(
  sources: ReadonlyArray<HubSource>,
): ReadonlyArray<HubRelayWarningSource> {
  return sources.flatMap((source) => {
    const warning = opencodexOf(source.entry)?.link.relayWarning;
    return warning === undefined ? [] : [{ key: source.key, label: source.label, warning }];
  });
}

/** "degraded (P5, P6)", "not verified", or "unproven". */
export interface HubDeviceText {
  readonly word: (word: string) => string;
  readonly parity: (status: string) => string;
  readonly tunnel: (status: string) => string;
  readonly version: (version: string, status: string) => string;
  readonly fallback: (status: string) => string;
  readonly pressure: (status: string) => string;
  readonly link?: HubLinkText;
}

const ENGLISH_DEVICE_TEXT: HubDeviceText = {
  word: (word) => word,
  parity: (status) => `parity ${status}`,
  tunnel: (status) => `tunnel ${status}`,
  version: (version, status) => `OpenCodex ${version}, ${status}`,
  fallback: (status) => `OpenCodex fallback ${status}`,
  pressure: (status) => `pressure ${status}`,
};

function hubParityLabel(parity: HubParityResult | null, text: HubDeviceText): string {
  if (parity === null) return text.word("not verified");
  const verdict = text.word(parity.verdict);
  return parity.failingCheckIds.length === 0
    ? verdict
    : `${verdict} (${parity.failingCheckIds.join(", ")})`;
}

function hubVersionLabel(device: HubDevice, text: HubDeviceText): string {
  if (device.version === null)
    return text.word(device.slow ? "OpenCodex slow to answer" : "OpenCodex not read");
  return device.versionVerdict === null
    ? `OpenCodex ${device.version}`
    : text.version(device.version, text.word(device.versionVerdict));
}

const REACHABILITY_LABEL = {
  unreachable: "not answering",
  unsupported: "update GOAT there",
  "not-connected": "no GOAT connection",
} as const;

/** What a device's row says after its alias and transport. */
export function hubDeviceFacts(
  device: HubDevice,
  text = ENGLISH_DEVICE_TEXT,
): ReadonlyArray<string> {
  return [
    device.reachability === "ok" ? null : text.word(REACHABILITY_LABEL[device.reachability]),
    text.parity(hubParityLabel(device.parity, text)),
    device.tunnel === null ? null : text.tunnel(text.word(device.tunnel)),
    hubVersionLabel(device, text),
    text.fallback(text.word(device.fallback)),
    device.pressure === null ? null : text.pressure(text.word(device.pressure)),
    hubLinkWarningLabel(device.traffic, text.link),
    ...hubLinkFacts(device, device.tunnel === "connected", text.link),
  ].filter((part) => part !== null);
}

/** Broken, incompatible or a failed tunnel first, then degraded or a tunnel coming up. */
export function hubDeviceSeverity(device: HubDevice): "destructive" | "warning" | null {
  if (
    device.parity?.verdict === "broken" ||
    device.versionVerdict === "incompatible" ||
    device.tunnel === "failed"
  )
    return "destructive";
  if (
    device.parity?.verdict === "degraded" ||
    (device.tunnel !== null && device.tunnel !== "connected") ||
    device.traffic?.warning !== undefined
  )
    return "warning";
  return null;
}
