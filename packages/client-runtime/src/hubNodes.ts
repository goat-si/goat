import {
  AuthHubProxyScope,
  sessionGrantsScope,
  type AuthSessionState,
  type EnvironmentId,
  type HubNode,
  type HubNodeMachineClass,
  type HubNodeRoute,
  type HubNodesRemoveInput,
} from "@goat/contracts";

export function hubNodeStatusLabel(status: HubNode["status"]): string {
  return { online: "Online", offline: "Offline", unknown: "Not checked" }[status];
}

export function hubNodeLastSeenLabel(
  lastSeenAt: string | null,
  now: number,
  text?: { locale: string; now: () => string; ago: (age: string) => string },
): string | null {
  if (lastSeenAt === null) return null;
  const relative = relativeAge(lastSeenAt, now, text?.locale);
  if (relative === null) return null;
  if (relative === "now") return text?.now() ?? "last seen just now";
  return text?.ago(relative) ?? `last seen ${relative} ago`;
}

function relativeAge(since: string, now: number, locale?: string): string | null {
  const elapsed = Math.max(0, now - Date.parse(since));
  if (!Number.isFinite(elapsed)) return null;
  const minutes = Math.floor(elapsed / 60_000);
  if (locale && !/^en(?:-|$)/i.test(locale) && minutes > 0) {
    const unit = minutes < 60 ? "minute" : minutes < 1440 ? "hour" : "day";
    const count =
      minutes < 60
        ? minutes
        : minutes < 1440
          ? Math.floor(minutes / 60)
          : Math.floor(minutes / 1440);
    return new Intl.NumberFormat(locale, { style: "unit", unit, unitDisplay: "short" }).format(
      count,
    );
  }
  return minutes < 1
    ? "now"
    : minutes < 60
      ? `${minutes}m`
      : minutes < 1440
        ? `${Math.floor(minutes / 60)}h`
        : `${Math.floor(minutes / 1440)}d`;
}

const STATE_WORDS: Readonly<Record<string, string>> = {
  invited: "invited to Pen",
  admitted: "admitted to Pen",
  left_pen: "left Pen",
  unknown: "in an unknown state",
  pending_release: "waiting to be released",
  purged: "removed",
};
const CONFLICT_WORDS: Readonly<Record<string, string>> = {
  sshd_pin_shared: "another record has the same SSH host key",
  environment_shared: "another record reaches the same GOAT",
  install_shared: "another record names the same GOAT install",
  link_shared: "another record holds the same link",
  several_records: "several records match this device",
  other_route: "the hub reaches it by another route than its Pen alias",
  environment_changed: "it runs another GOAT than its record names",
  host_key_changed: "it presented another SSH host key",
};
const inWords = (words: Readonly<Record<string, string>>, value: string) =>
  words[value] ?? value.replaceAll("_", " ");

/**
 * A Hub device's disposable class as people read it on every client: Disposable or Conflict, and
 * Still in Pen while its key is a member, then who attached it and how long it has been in its
 * state. A kept machine (no class) shows nothing.
 */
export function hubNodeClassView(
  machineClass: HubNodeMachineClass | undefined,
  now: number,
  messages?: {
    readonly locale: string;
    readonly word: (word: string) => string;
    readonly attached: (person: boolean) => string;
    readonly newly: (state: string) => string;
    readonly since: (state: string, age: string) => string;
    readonly conflict: (reason: string) => string;
  },
):
  | {
      readonly badges: ReadonlyArray<{
        readonly label: string;
        readonly tone: "info" | "warning" | "secondary";
      }>;
      readonly detail: string;
    }
  | undefined {
  if (machineClass === undefined) return undefined;
  const word = messages?.word ?? ((value: string) => value);
  const age = relativeAge(machineClass.stateSince, now, messages?.locale);
  const state = word(inWords(STATE_WORDS, machineClass.state));
  const reason = machineClass.conflicts
    .map((code) => word(inWords(CONFLICT_WORDS, code)))
    .join("; ");
  const person = machineClass.provisioner.kind === "person";
  return {
    badges: [
      machineClass.class === "disposable"
        ? { label: word("Disposable"), tone: "info" }
        : { label: word("Conflict"), tone: "warning" },
      ...(machineClass.penMember
        ? [{ label: word("Still in Pen"), tone: "secondary" as const }]
        : []),
    ],
    detail: [
      messages?.attached(person) ?? "Attached by " + (person ? "a person" : "an agent thread"),
      age === null
        ? state
        : age === "now"
          ? (messages?.newly(state) ?? `${state} just now`)
          : (messages?.since(state, age) ?? `${state} for ${age}`),
      machineClass.class !== "disposable" && reason !== ""
        ? (messages?.conflict(reason) ?? `Conflict: ${reason}`)
        : null,
    ]
      .filter((part) => part !== null)
      .join(" · "),
  };
}

const disposableRefusal = (label: string) =>
  `${label} is a disposable machine: GOAT reaches it only through its own Pen route, so no other route may name it. Detach it in Settings → Hub on web or desktop first.`;

/**
 * Why a person may not add another route to a saved environment: the hub reaches it as a disposable
 * machine, only through its own Pen route (design section 6). Undefined for a kept machine.
 */
export function disposableRouteRefusal(
  nodes: ReadonlyArray<Pick<HubNode, "environmentId" | "label" | "machineClass">>,
  environmentId: EnvironmentId,
): string | undefined {
  const node = nodes.find(
    (entry) => entry.environmentId === environmentId && entry.machineClass !== undefined,
  );
  return node === undefined ? undefined : disposableRefusal(node.label);
}
export function hubNodeRouteLabel(route: HubNodeRoute): string {
  switch (route.target.kind) {
    case "ssh":
      return `SSH ${route.target.alias}`;
    case "linked":
      return `GOAT ${route.target.name}`;
    case "cloud":
      return `Cloud ${route.target.alias}`;
  }
}

export function canRemoveHubNode(node: Pick<HubNode, "routes">): boolean {
  return node.routes.some((route) => route.target.kind !== "cloud");
}

export function hubNodeRemovalInput(node: HubNode): HubNodesRemoveInput {
  // A cloud route is owned by Boat; mixed nodes must remove a specific other route.
  const route = node.routes.some((route) => route.target.kind === "cloud")
    ? node.routes.find((route) => route.target.kind !== "cloud")
    : undefined;
  return { nodeId: node.nodeId, ...(route ? { routeId: route.routeId } : {}) };
}

function hasUnknownRequestTag(error: unknown, tag: RegExp): boolean {
  const pending: unknown[] = [error];
  const visited = new Set<unknown>();
  while (pending.length > 0 && visited.size < 40) {
    const value = pending.pop();
    if (value === null || value === undefined || visited.has(value)) continue;
    visited.add(value);
    if (typeof value === "string") {
      if (tag.test(value)) return true;
    } else if (typeof value === "object") {
      for (const key of ["message", "reason", "cause", "defect", "error", "reasons"]) {
        if (key in value) pending.push(Reflect.get(value, key));
      }
      if (Array.isArray(value)) pending.push(...value);
    }
  }
  return false;
}

/** An older server answers a method it does not have as an unknown request tag. */
export function isUnknownRequestTagError(error: unknown, method: string): boolean {
  const escaped = method.replace(/[.*+?^${}()|[\]\\]/gu, "\\$&");
  return hasUnknownRequestTag(error, new RegExp(`^Unknown request tag: ${escaped}$`, "u"));
}

export function isHubNodesUnsupportedError(error: unknown): boolean {
  return hasUnknownRequestTag(error, /^Unknown request tag: hub\.nodes\.[a-z]+$/iu);
}

/** A hub whose GOAT predates disposable machines answers hub.machines.* as an unknown tag. */
export function isHubMachinesUnsupportedError(error: unknown): boolean {
  return hasUnknownRequestTag(error, /^Unknown request tag: hub\.machines\.[a-z]+$/iu);
}

/** Why a phone does not show a hub's devices as environments of their own, or "ready" when it does. */
export type HubDeviceAccess = "ready" | "hub-off" | "update-hub" | "no-access";

export function hubDeviceAccess(input: {
  readonly hubEnabled: boolean;
  readonly hubProxySupported: boolean;
  readonly session: AuthSessionState;
}): HubDeviceAccess {
  if (!input.hubProxySupported) return "update-hub";
  // A pairing that already has hub access keeps it while the hub is off.
  if (input.session.authenticated && sessionGrantsScope(input.session, AuthHubProxyScope))
    return "ready";
  if (!input.hubEnabled) return "hub-off";
  return "no-access";
}

/** What to tell the person, naming the hub; null when nothing needs explaining. */
export function hubDeviceAccessNotice(
  access: HubDeviceAccess,
  hub: string,
  copy: (
    access: Exclude<HubDeviceAccess, "ready">,
    hub: string,
  ) => { title: string; body: string } = hubAccessCopy,
): { readonly title: string; readonly body: string; readonly repairs: boolean } | null {
  return access === "ready" ? null : { ...copy(access, hub), repairs: access === "no-access" };
}

function hubAccessCopy(access: Exclude<HubDeviceAccess, "ready">, hub: string) {
  switch (access) {
    case "update-hub":
      return {
        title: "Update GOAT on the hub",
        body: `${hub} runs a GOAT that cannot open its devices for this phone. Update GOAT there, then pair again with hub access.`,
      };
    case "hub-off":
      return {
        title: `${hub} is not a hub`,
        body: `Its devices open on this phone only through a hub. On ${hub}, turn on Settings → Hub → This machine is the hub, then pair again with hub access.`,
      };
    case "no-access":
      return {
        title: "These devices do not open on this phone",
        body: `This phone's pairing reaches only ${hub}. On ${hub}, open Settings → Connections → Show phone QR with Also open hub devices on, then scan the new code. Without the desktop app, create a link under Authorized clients with Open hub devices.`,
      };
  }
}
