/**
 * Vault items on other machines that fit a pending secret request. Names and places only: a reply that carries anything
 * else is dropped, so a value can never be shown by accident.
 */
import type { MachineRef } from "@goat2/contracts-rs";

export interface RemoteVaultItem {
  readonly itemId: string;
  readonly label: string;
  readonly canonicalOrigin: string;
  readonly host: MachineRef;
}

export const MAX_REMOTE_VAULT_ITEMS = 16;

const ITEM_FIELDS: ReadonlySet<string> = new Set([
  "itemId",
  "label",
  "canonicalOrigin",
  "kind",
  "hostId",
  "hostName",
  "updatedAt",
  "allowCrossMachineAutoTransfer",
]);

function text(value: unknown): string | null {
  return typeof value === "string" && value.trim() !== "" ? value : null;
}

function readItem(value: unknown, siteOrigin: string): RemoteVaultItem | null {
  if (typeof value !== "object" || value === null) return null;
  const item = value as Readonly<Record<string, unknown>>;
  if (Object.keys(item).some((key) => !ITEM_FIELDS.has(key))) return null;
  const [itemId, label, hostId, hostName] = [item.itemId, item.label, item.hostId, item.hostName].map(text);
  if (!itemId || !label || !hostId || !hostName) return null;
  if (item.kind !== "secret" || item.canonicalOrigin !== siteOrigin) return null;
  return { itemId, label, canonicalOrigin: siteOrigin, host: { nodeId: hostId, name: hostName } };
}

/** The items of a remote_vault reply that are for exactly the site on the card. */
export function readRemoteVaultItems(commandValue: unknown, siteOrigin: string): ReadonlyArray<RemoteVaultItem> {
  if (typeof commandValue !== "object" || commandValue === null) return [];
  const reply = (commandValue as { readonly remoteVault?: unknown }).remoteVault;
  if (typeof reply !== "object" || reply === null) return [];
  const { items } = reply as { readonly items?: unknown };
  if (!Array.isArray(items)) return [];
  return items.flatMap((item) => readItem(item, siteOrigin) ?? []).slice(0, MAX_REMOTE_VAULT_ITEMS);
}

/** What a person can do with an item that is on another machine. */
export interface RemoteVaultRequest {
  readonly kind: string;
  readonly delivery?: string | undefined;
  readonly siteOrigin: string | null;
}

/** A code changes every time, a card is never in the Vault, and a file or a request without a site has nothing to match. */
export function mayUseRemoteVault(request: RemoteVaultRequest): boolean {
  return (request.kind === "secret" || request.kind === "login") && !request.delivery && request.siteOrigin !== null;
}

/** A Vault item is one value without a user name, so it would fill only half of a login. */
export function maySendRemoteVaultItem(request: RemoteVaultRequest): boolean {
  return mayUseRemoteVault(request) && request.kind === "secret";
}

export type RemoteVaultFailure = "approve_there" | "item_changed" | "request_closed" | "outdated" | "unknown" | "failed";

/** Why the host did not do it, from the reason code of its error. */
export function remoteVaultFailure(reason: string | undefined): RemoteVaultFailure {
  switch (reason) {
    case "approve_on_vault_host":
      return "approve_there";
    case "vault_item_changed":
    case "vault_item_unusable":
      return "item_changed";
    case "secret_request_changed":
    case "secret_request_not_open":
    case "secret_request_closed":
    case "already_answered":
      return "request_closed";
    case "remote_outdated":
      return "outdated";
    // Without a reason the connection was lost before the host answered.
    case undefined:
    case "unknown_outcome":
      return "unknown";
    default:
      return "failed";
  }
}
