// The state of GOAT's tools in Aside, as Settings > Providers > Aside shows it.
/** The host ends an unused key then. */
export const KEY_MS = 600_000;

/** A key Aside can sign in to GOAT with. The times are ISO dates. */
export interface AsideKey {
  readonly id: string;
  /** The Aside account it was made for, such as u1. */
  readonly account: string | null;
  readonly isOwn: boolean;
  readonly createdAt: string;
  readonly expiresAt: string | null;
  readonly lastUsedAt: string | null;
}

/** Whether Aside has this GOAT's MCP server. "state" is null while GOAT does not know. */
export interface AsideGoatTools {
  readonly state: "connected" | "missing" | "off" | "no_tools" | "other_goat" | "wrong_address" | "wrong_account" | "key_refused" | "key_ends_soon" | "key_used" | null;
  readonly address: string | null;
  readonly canShow: boolean;
  /** The name of the Aside account this is about. */
  readonly account: string | null;
  readonly keys: readonly AsideKey[];
  /** The key made by the last press, until Aside has the entry or the person cancels. */
  readonly made: { readonly id: string; readonly header: string; readonly at: number; readonly account: string | null } | null;
  readonly step: "making" | "closed" | "failed" | "done" | "used" | null;
}

export const GOAT_TOOLS_UNKNOWN: AsideGoatTools = { state: null, address: null, canShow: false, account: null, keys: [], made: null, step: null };

/** When the unused key of this account ends that the page cannot show any more, as the person left the page meanwhile. */
export function waitingAsideKey({ state, made, keys }: AsideGoatTools): { readonly id: string; readonly endsAt: Date } | null {
  const key = made || state === "connected" ? undefined : keys.find(({ isOwn, lastUsedAt }) => isOwn && !lastUsedAt);
  return key ? { id: key.id, endsAt: new Date(Date.parse(key.createdAt) + KEY_MS) } : null;
}
