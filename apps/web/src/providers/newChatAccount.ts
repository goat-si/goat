// Which account a new chat starts on when nobody picks one. The chat names its account, so the host's rules for work that
// names none (account_health.rs choose) do not protect it: this file applies them, and is stricter about money. The first
// frame loads it.
import { accountGroupKey, accountRemaining, accountsOf, chosenDefault, heldBack, isPaused, modelLimited, usesApiKey, type AccountView } from "./accounts.ts";
import { isStartableProviderEntry } from "./defaultSelection.ts";
import { isProbeChecking } from "./view.ts";
import type { ServerProviderEntry } from "./wire.ts";

type Entries = ReadonlyArray<ServerProviderEntry>;
interface Pick { readonly instanceId: string; readonly model: string }

const LIMITS: ReadonlySet<string> = new Set(["rate_limited", "quota_exhausted", "credits_protected"]);

/** "open": takes the model now. "limited": it will again, and until then the chat shows its limit. "credits": it goes on with
 * paid credits. "shut": no chat can run on it. Time 0 counts every reported limit, also one that has just ended. */
function roomFor(e: ServerProviderEntry, model: string, view: AccountView): "open" | "limited" | "credits" | "shut" {
  if (isPaused(e, view) || !isStartableProviderEntry(e)) return "shut";
  const { status, closedReason = "" } = e.accountHealth ?? {};
  if (status === "credits_active" || closedReason === "credits_protected") return "credits";
  if (status === "closed" && !LIMITS.has(closedReason)) return "shut";
  if (!heldBack(e, 0) && accountRemaining(e, 0) !== 0 && !modelLimited(e, model, 0)) return "open";
  return e.usage?.credits?.hasCredits || e.usage?.credits?.unlimited ? "credits" : "limited";
}

const signedInWithPlan = (e: ServerProviderEntry) => e.probe.auth.status === "authenticated" && !usesApiKey(e);

/** The account is on and is, or was until the provider or a pause closed it, signed in without an API key. */
const holdsPlan = (e: ServerProviderEntry) =>
  e.enabled && !usesApiKey(e) && (e.probe.auth.status === "authenticated" || !["", "signed_out"].includes(e.accountHealth?.closedReason ?? ""));

/** The model and account of a new chat, or of a new bot on another machine, when nobody picked or saved one. The first
 * provider that can take work decides, the one of the "remembered" account before the others, and a limit never moves the
 * chat to another provider. Null asks the person: nothing is left but accounts that would cost money or cannot run. */
export function unaskedSelection(entries: Entries, view: AccountView, remembered: string | null = null): Pick | null {
  const last = entries.find((e) => e.instanceId === remembered);
  const lastOnPlan = last !== undefined && !usesApiKey(last) && last.probe.auth.status !== "unknown";
  const plan = lastOnPlan || entries.some(holdsPlan);
  const checking = entries.some((e) => e.enabled && isProbeChecking(e.probe));
  const switching = view.accounts?.policy?.automaticAccountSwitching !== false;
  const usable = (e: ServerProviderEntry) => isStartableProviderEntry(e) && e.probe.models.length > 0;
  const groups = new Map<string, { readonly accounts: ServerProviderEntry[]; readonly rank: number }>();
  for (const e of entries) {
    const key = accountGroupKey(e);
    if (groups.has(key)) continue;
    const accounts = accountsOf(entries, e, view).filter((x) => x.enabled);
    const rank = last && accountGroupKey(last) === key ? 0 : accounts.some((x) => usable(x) && x.probe.status === "ready") ? 1 : 2;
    groups.set(key, { accounts, rank });
  }
  let passedPlan = false;
  for (const { accounts } of [...groups.values()].sort((a, b) => a.rank - b.rank)) {
    let atLimit: Pick | null | undefined;
    // An account whose last check left a warning is used only when no other one is ready.
    let withWarning: Pick | undefined;
    for (const e of accounts) {
      // The default a person chose may bill per use, but only for its own provider, never in place of another one's plan.
      const chosen = chosenDefault(e.driver, view) === e.instanceId && !passedPlan;
      if (!signedInWithPlan(e) && !chosen && (plan || (checking && usesApiKey(e)))) {
        // With switching off the host waits for an account that is being checked too.
        if (!switching && !usesApiKey(e) && e.probe.auth.status === "unknown" && usable(e)) return null;
        continue;
      }
      const free = e.probe.models.find((m) => roomFor(e, m.slug, view) === "open");
      if (free && e.probe.status === "ready") return { instanceId: e.instanceId, model: free.slug };
      if (free) { withWarning ??= { instanceId: e.instanceId, model: free.slug }; continue; }
      const model = e.probe.models[0]?.slug;
      const room = model === undefined ? "shut" : roomFor(e, model, view);
      if (model === undefined || room === "shut") continue;
      if (atLimit === undefined) atLimit = room === "limited" ? { instanceId: e.instanceId, model } : null;
      if (!switching) break;
    }
    if (withWarning) return withWarning;
    if (atLimit !== undefined) return atLimit;
    passedPlan ||= accounts.some(holdsPlan) || (lastOnPlan && last !== undefined && accounts.includes(last));
  }
  return null;
}

/** A new chat's remembered model on the provider's default account, since the account may have been picked for one thread.
 * It moves only to an account with room that is signed in with a plan or that the person made the default. */
export function onDefaultAccount<S extends Pick>(selection: S, entries: Entries | null, view: AccountView): S {
  const entry = entries?.find((e) => e.instanceId === selection.instanceId);
  if (!entries || !entry || view.unknown) return selection;
  const first = accountsOf(entries, entry, view)[0];
  if (!first || first === entry || roomFor(first, selection.model, view) !== "open") return selection;
  if (!signedInWithPlan(first) && chosenDefault(first.driver, view) !== first.instanceId) return selection;
  return first.probe.models.some((m) => m.slug === selection.model || m.aliases?.includes(selection.model) === true) ? { ...selection, instanceId: first.instanceId } : selection;
}

/** Whether an account an open thread runs on was taken for that thread only, so new chats must not start there: it bills
 * per use beside an account with a plan, or spends credits beside the default. Also while it cannot be looked up. */
export function takenForThread(entries: Entries | null, instanceId: string, view: AccountView): boolean {
  const e = entries?.find((x) => x.instanceId === instanceId);
  if (!entries || !e) return true;
  const accounts = accountsOf(entries, e, view);
  if (accounts[0] === e || chosenDefault(e.driver, view) === instanceId) return false;
  return usesApiKey(e) ? accounts.some(holdsPlan) : e.accountHealth?.status === "credits_active" || e.accountHealth?.closedReason === "credits_protected";
}
