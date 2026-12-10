// Single-hop action witness for headless tabs: one in-page read before an effecting op and one after it
// (adaptive settle: it answers on the first mutation or input event, at most ACTION_SETTLE_MS later), turned into
// _verification evidence. Hashes, counters and booleans only; no evidence stays an honest "unverifiable".
import { witnessActiveEvidence, witnessMutationEvidence, type PageActionWitness, type PageWitnessArgs } from "@goat2/secret-redaction";
import type { ScreenTabOutcome } from "./observation.ts";
import type { LiveTabHandle } from "./tabActions.ts";

const INPUT_OPS: ReadonlySet<string> = new Set(["click", "hover", "type_text", "press_key", "set_value", "select", "select_text", "drag", "upload"]);
const NAV_OPS: ReadonlySet<string> = new Set(["navigate", "history", "reload"]);
// Reads before an action install the witness early, so the action's own read can tell a quiet page from a busy one.
const PRIME_OPS: ReadonlySet<string> = new Set(["observe", "read_page", "screenshot", "wait_for", "verify_state", "status"]);
export const ACTION_SETTLE_MS = 50;
const WITNESS_READ_MS = 250;

async function readWitness(tab: LiveTabHandle, args: PageWitnessArgs): Promise<PageActionWitness | null> {
  const page = tab.page;
  // An open dialog blocks page scripts: the read would wait until the dialog closes.
  if (typeof page.actionWitness !== "function" || tab.pendingDialog !== null || page.isClosed()) return null;
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    return await Promise.race([
      page.actionWitness(args),
      new Promise<null>((resolve) => {
        timer = setTimeout(() => resolve(null), WITNESS_READ_MS + (args.settleMs ?? 0));
      }),
    ]);
  } catch {
    return null;
  } finally {
    clearTimeout(timer);
  }
}

export function attachEvidence(outcome: ScreenTabOutcome, evidence: ReadonlyArray<string>): ScreenTabOutcome {
  if (outcome.kind !== "ok" || evidence.length === 0) return outcome;
  const base = outcome.value !== null && typeof outcome.value === "object" && !Array.isArray(outcome.value) ? (outcome.value as Record<string, unknown>) : {};
  return { ...outcome, value: { ...base, _verification: { verdict: "confirmed", evidence: [...new Set(evidence)] } } };
}

/** Runs an effecting op between two witness reads and attaches what they prove (nothing for other ops). */
export async function withActionWitness(tab: LiveTabHandle, op: string, run: () => Promise<ScreenTabOutcome>): Promise<ScreenTabOutcome> {
  const input = INPUT_OPS.has(op);
  const nav = NAV_OPS.has(op);
  if (PRIME_OPS.has(op)) {
    const outcome = await run();
    if (outcome.kind === "ok") void readWitness(tab, {});
    return outcome;
  }
  if (!input && !nav) return run();
  const hadDialog = tab.pendingDialog !== null;
  const beforeUrl = tab.page.url();
  const before = hadDialog ? null : await readWitness(tab, { readActiveElement: input });
  const outcome = await run();
  if (outcome.kind !== "ok") return outcome;
  const evidence: string[] = [];
  if (!hadDialog && tab.pendingDialog !== null) evidence.push("observed:dialog_opened");
  if (op !== "type_text" && !tab.page.isClosed() && tab.page.url() !== beforeUrl) evidence.push("observed:url_changed");
  if (before !== null && tab.pendingDialog === null) {
    const after = await readWitness(tab, {
      sinceMutSeq: before.mutSeq,
      sinceEventSeq: before.eventSeq,
      settleMs: nav ? 0 : ACTION_SETTLE_MS,
      readActiveElement: input,
    });
    evidence.push(...witnessMutationEvidence(op, before, after));
    if (input) evidence.push(...witnessActiveEvidence(op, before, after));
  }
  return attachEvidence(outcome, evidence);
}
