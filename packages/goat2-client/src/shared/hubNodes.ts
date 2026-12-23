// The machines a hub reaches (hub nodes), as people read them on every client. The node shapes are
// the fields these helpers read from packages/contracts/src/hubNodes.ts; ids stay generic so a
// caller with branded ids gets them back. Pure: no imports.

export type HubNodeStatus = "online" | "offline" | "unknown";

/** Where a route goes: a registered SSH host, a linked GOAT, or a Boat machine the hub owns. */
export type HubNodeRouteTarget =
  | { readonly kind: "ssh"; readonly alias: string }
  | { readonly kind: "linked"; readonly name: string }
  | { readonly kind: "cloud"; readonly alias: string };

export interface HubNodeRoute<R extends string = string> {
  readonly routeId: R;
  readonly target: HubNodeRouteTarget;
}

/** A node's disposable class when a disposable record matches it (HubNodeMachineClass). */
export interface HubNodeMachineClass {
  readonly class: string;
  readonly state: string;
  readonly stateSince: string;
  readonly provisioner: { readonly kind: string };
  readonly penMember: boolean;
  readonly conflicts: ReadonlyArray<string>;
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
