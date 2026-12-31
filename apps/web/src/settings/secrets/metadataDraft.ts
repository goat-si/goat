// What the edit form of a Vault item sends: only what the person changed, so that a kind or rule this window does not know
// stays as it is.
import type { SecretMetadataPatch, VaultAgentAccessPolicyKnown } from "@goat2/contracts-rs";
import type { SecretEntry } from "./types.ts";

export const AGENT_RULES = ["auto_use", "ask_every_time", "always_ask_once", "never_share"] as const satisfies readonly VaultAgentAccessPolicyKnown[];

/** The host takes no more than this for one API key. */
export const MAX_ALLOWED_HOSTS = 20;

export interface MetadataDraft {
  readonly name: string;
  readonly description: string;
  /** Only a plain value and an API key can become each other. */
  readonly isApiKey: boolean;
  /** The current rule, or "" while nobody has chosen one. */
  readonly agentAccess: string;
  readonly hosts: string;
}

/** Logins, cards and sign-in codes are never used by their name, and the host does not replace their value in one piece. */
export function isSingleValue({ itemKind }: SecretEntry): boolean {
  return itemKind !== "login" && itemKind !== "payment_card" && itemKind !== "totp_only";
}

export function canChangeKind({ itemKind }: SecretEntry): boolean {
  return itemKind === undefined || itemKind === "secret" || itemKind === "api_key";
}

/** The host refuses to let an agent pay without asking. It also asks for every request under "always_ask_once", so that rule is
 * offered only where it is set already. */
export function rulesFor({ itemKind, agentAccess }: SecretEntry): readonly VaultAgentAccessPolicyKnown[] {
  return AGENT_RULES.filter((rule) => rule === agentAccess || (rule !== "always_ask_once" && !(rule === "auto_use" && itemKind === "payment_card")));
}

export function draftOf(entry: SecretEntry): MetadataDraft {
  return {
    name: entry.name,
    description: entry.description ?? "",
    isApiKey: entry.itemKind === "api_key",
    agentAccess: entry.agentAccess ?? "",
    hosts: (entry.allowedHosts ?? []).join("\n"),
  };
}

export function hostsIn(text: string): readonly string[] {
  const hosts = text.split(/[\s,]+/).map((host) => host.toLowerCase().replace(/\.$/, ""));
  return [...new Set(hosts.filter(Boolean))];
}

/** A plain host name. The host also refuses addresses and names under which anybody can register. */
export function isHostName(host: string): boolean {
  return host.includes(".") && !/[:/@?#\\*%]/.test(host);
}

export function metadataPatch(entry: SecretEntry, draft: MetadataDraft): SecretMetadataPatch {
  const before = draftOf(entry);
  const name = draft.name.trim();
  const description = draft.description.trim();
  const rule = AGENT_RULES.find((known) => known === draft.agentAccess);
  // A plain value has no other sites, and the host refuses the change of kind while there are some.
  const hosts = draft.isApiKey ? hostsIn(draft.hosts) : [];
  const hasHosts = draft.isApiKey || before.isApiKey;
  return {
    ...(name !== before.name ? { name } : {}),
    ...(description !== before.description ? { description } : {}),
    ...(draft.isApiKey !== before.isApiKey ? { itemKind: draft.isApiKey ? "api_key" as const : "secret" as const } : {}),
    ...(rule && rule !== before.agentAccess ? { agentAccess: rule } : {}),
    ...(hasHosts && hosts.join() !== hostsIn(before.hosts).join() ? { allowedHosts: [...hosts] } : {}),
  };
}
