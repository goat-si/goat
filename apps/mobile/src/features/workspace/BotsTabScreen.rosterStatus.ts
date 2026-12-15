import { scopeThreadRef } from "@goat2/client-runtime/environment";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import { isThreadWorking } from "@goat2/client-runtime/state/thread-inbox";
import type { ScopedThreadRef } from "@goat2/contracts";
import { Atom } from "effect/reactivity";

import type { SafeGTFn } from "../../i18n/safeGT";
import { boundedAtomFamily } from "../../lib/boundedAtomFamily";
import { environmentThreadShells } from "../../state/threads";
import { useAtomValueWhileVisible } from "../../state/use-visible-atom-value";

export function rosterSessionKey(ref: ScopedThreadRef): string {
  return `${String(ref.environmentId)}:${String(ref.threadId)}`;
}

/**
 * An opaque token for the roster's structure generation: the native view gets this, never the key, so no computer,
 * owner or error text crosses into native props. Two FNV-1a passes give 64 bits; equal keys give equal tokens.
 */
export function rosterEpochToken(key: string): string {
  let a = 0x811c9dc5;
  let b = 0x01000193 ^ key.length;
  for (let index = 0; index < key.length; index += 1) {
    const code = key.charCodeAt(index);
    a = Math.imul(a ^ code, 0x01000193) >>> 0;
    b = Math.imul(b ^ code ^ (a >>> 7), 0x01000193) >>> 0;
  }
  return a.toString(16).padStart(8, "0") + b.toString(16).padStart(8, "0");
}

function isThreadWaitingForUser(thread: EnvironmentThreadShell): boolean {
  return (
    thread.hasPendingApprovals ||
    thread.hasPendingUserInput ||
    thread.runtime?.status === "waiting" ||
    thread.source?.status === "waiting" ||
    (thread.source?.pendingRuntimeRequest ?? null) !== null
  );
}

function resolveWorkingStartedAtMs(thread: EnvironmentThreadShell): number | null {
  const fromRuntime = thread.runtime?.activityStartedAt;
  if (typeof fromRuntime === "string") {
    const parsed = Date.parse(fromRuntime);
    if (Number.isFinite(parsed)) return parsed;
  }
  const fromSource = thread.source?.activityRunStartedAt;
  if (fromSource != null) {
    if (typeof fromSource === "string") {
      const parsed = Date.parse(fromSource);
      if (Number.isFinite(parsed)) return parsed;
    } else if (typeof fromSource === "object" && "epochMillis" in fromSource) {
      const ms = Number((fromSource as { readonly epochMillis: number }).epochMillis);
      if (Number.isFinite(ms)) return ms;
    }
  }
  if (thread.latestRun && thread.latestRun.completedAt === null) {
    const fromRun = thread.latestRun.startedAt ?? thread.latestRun.requestedAt;
    if (typeof fromRun === "string") {
      const parsed = Date.parse(fromRun);
      if (Number.isFinite(parsed)) return parsed;
    }
  }
  return null;
}

function formatWorkingSubtitle(
  thread: EnvironmentThreadShell,
  computer: string,
  nowMs: number,
  gt: SafeGTFn,
): string {
  const startedMs = resolveWorkingStartedAtMs(thread);
  const elapsed = startedMs === null ? 0 : Math.floor((nowMs - startedMs) / 60_000);
  if (!Number.isFinite(elapsed) || elapsed < 1) return gt("Working · {computer}", { computer });
  if (elapsed < 60) return gt("Working {minutes}m · {computer}", { minutes: elapsed, computer });
  const hours = Math.floor(elapsed / 60);
  const minutes = elapsed % 60;
  return minutes === 0
    ? gt("Working {hours}h · {computer}", { hours, computer })
    : gt("Working {hours}h {minutes}m · {computer}", { hours, minutes, computer });
}

export interface BotStatusLine {
  readonly needsYou: boolean;
  readonly working: boolean;
  readonly subtitle: string;
}

/**
 * What a bot's face and row say: from its own conversation and the asks it owns, never from a person's
 * coding threads. Both the React Native rows and the native roster use it.
 */
export function botStatusLine(input: {
  readonly shell: EnvironmentThreadShell | null;
  readonly ownedAsks: number;
  readonly isMain: boolean;
  readonly purpose: string | null;
  readonly machineLabelFor: (thread: EnvironmentThreadShell) => string;
  readonly nowMs: number;
  readonly gt: SafeGTFn;
  /** goatBotPlainLine: one plain line, the answer's markdown marks gone. */
  readonly plainLine: (markdown: string) => string;
}): BotStatusLine {
  const gt: SafeGTFn = input.gt;
  const shell = input.shell;
  const session = shell !== null && shell.archivedAt === null && shell.deletedAt === null ? shell : null;
  const sessionWaiting = session !== null && isThreadWaitingForUser(session);
  const needsYou = sessionWaiting || input.ownedAsks > 0;
  const working = !needsYou && session !== null && isThreadWorking(session);
  const subtitle = (() => {
    if (session !== null && sessionWaiting) {
      return gt("Needs you · {computer}", { computer: input.machineLabelFor(session) });
    }
    if (input.ownedAsks > 0) {
      return gt("{count, plural, one {# item needs you} other {# items need you}}", { count: input.ownedAsks });
    }
    if (session !== null) {
      if (working) return formatWorkingSubtitle(session, input.machineLabelFor(session), input.nowMs, gt);
      const excerpt = input.plainLine(session.source?.latestAnswerExcerpt ?? "");
      if (excerpt) return excerpt;
    }
    if (input.isMain) return gt("Main assistant");
    return input.purpose?.trim() || gt("Member bot");
  })();
  return { needsYou, working, subtitle };
}

const NO_SHELLS: ReadonlyArray<EnvironmentThreadShell | null> = [];
const EMPTY_SHELLS = Atom.make(NO_SHELLS).pipe(Atom.keepAlive);

/** Every roster conversation's quiet shell, as one value: the native roster reads all rows in one commit. */
const rosterShellsAtom = boundedAtomFamily(8, (key: string) => {
  const refs = (JSON.parse(key) as ReadonlyArray<readonly [string, string] | null>).map((ref) =>
    ref === null ? null : scopeThreadRef(ref[0] as ScopedThreadRef["environmentId"], ref[1] as ScopedThreadRef["threadId"]),
  );
  return Atom.make((get) => refs.map((ref) => (ref === null ? null : get(environmentThreadShells.quietThreadShellAtom(ref)))));
});

/**
 * The quiet shells of these conversations (null where a bot has none), subscribed only while visible and
 * not background-paused, like each React Native row's useBotRowShell.
 */
export function useRosterShells(
  refs: ReadonlyArray<ScopedThreadRef | null>,
  visible: boolean,
): ReadonlyArray<EnvironmentThreadShell | null> {
  const key = JSON.stringify(refs.map((ref) => (ref === null ? null : [String(ref.environmentId), String(ref.threadId)])));
  return useAtomValueWhileVisible(refs.length === 0 ? EMPTY_SHELLS : rosterShellsAtom(key), visible);
}
