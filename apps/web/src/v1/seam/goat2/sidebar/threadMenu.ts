// GOAT 2 seam (P5-T; owner 2026-11-30: port v1's sidebar thread context menu fully): the row menu is v1's
// buildThreadActionMenuItems (lifted verbatim, components/threadActionMenu.logic.ts) over a host card, drawn by v1's
// showContextMenuFallback (GOAT 2 has no native menu bridge). Items whose host command does not exist yet stay in
// v1's place, disabled, with GOAT 2's "comes with a later update" note (never hidden). Items v1 shows only behind a
// capability GOAT 2 does not have (bot follow, promote, find, branch, fork, SSH, guest share, turn into project,
// project filter) stay off, as v1 leaves them off for a server without them.
import type { ContextMenuItem, SnoozePresetSetting } from "@goat/contracts";
import type { TimestampFormat } from "@goat/contracts/settings";
import type { Goat2SidebarCard as ThreadCard } from "./cardShell.ts";
import { cardSnoozed } from "../../../../host/cardSnooze.ts";
import { canSnooze, pickSnoozePreset, resolveSnoozePresets, type SnoozePreset } from "@goat/client-runtime/state/thread-settled";
import { buildThreadActionMenuItems, type ThreadActionMenuId } from "../../../components/threadActionMenu.logic.ts";
import { openThreadFindForId } from "../timeline/openThreadFind.ts";
import { formatShortTimestamp } from "../../../timestampFormat.ts";
import { getClientSettings } from "../../hooks/useSettings.ts";
import { getSnoozeSettings } from "../generalSnoozePrefs.ts";

/** GOAT 2's note on a menu item whose host command comes later (settings/MachinesSettingsPage.tsx wording). */
export const LATER_UPDATE = "Comes with a later update";

/** v1 menu items with no GOAT 2 host command yet: mark unread (read state is the screens' own, no host frame).
 * Project settings opens Settings › Projects (W8-5b). Custom… snooze is live: v1's CustomSnoozeDialog (P5-U). */
const LATER: ReadonlySet<ThreadActionMenuId> = new Set(["mark-unread"]);

function laterDisabled(items: ReadonlyArray<ContextMenuItem<ThreadActionMenuId>>): ContextMenuItem<ThreadActionMenuId>[] {
  return items.map((item) => (LATER.has(item.id) ? { ...item, disabled: true, detail: LATER_UPDATE } : item));
}

/** A snoozed card: the one rule every screen uses (host/cardSnooze.ts, the host's rules.rs is_snoozed, v1
 * effectiveSnoozed), so a thread a newer question or a failure woke offers Snooze, not Wake. */
export function cardIsSnoozed(card: ThreadCard, now: Date): boolean {
  return cardSnoozed(card, now.getTime());
}

/** A settled card. The host writes settledOverride "settled" for a manual settle and for automatic settlement alike
 * (thread_actions/mod.rs settle(), called by the auto-settle sweep too), as v1 does (Sidebar.logic.ts:1066 reads only
 * settledOverride). */
export function cardIsSettled(card: ThreadCard): boolean {
  return card.settledOverride === "settled";
}

/** v1 canSnooze (threadSettled.ts:130) over the host card: an open request other than a question, or a queued run,
 * refuses the snooze (the host refuses both: thread_actions/mod.rs Snooze), so the menu does not offer it. */
export function cardCanSnooze(card: ThreadCard, now: Date): boolean {
  const kind = card.needsYou?.kind ?? null;
  return canSnooze(
    {
      hasPendingApprovals: kind !== null && kind !== "question",
      hasPendingUserInput: kind === "question",
      pendingSubagentRequest: null,
      runtime: card.status === "queued" ? { status: "queued" } : null,
    },
    { now: now.toISOString() },
  );
}

/** The row's menu for one card: v1's items with GOAT 2's capabilities; the snooze presets it offers come back too.
 * A search result cannot rename (v1 Sidebar.tsx:2496 canRename: !fromSearch; the editor lives on the list row). */
export function threadMenuItems(
  card: ThreadCard,
  now: Date,
  options: {
    readonly fromSearch?: boolean;
    readonly presets?: ReadonlyArray<SnoozePresetSetting>;
    readonly timestampFormat?: TimestampFormat;
  } = {},
): { readonly items: ReadonlyArray<ContextMenuItem<ThreadActionMenuId>>; readonly snoozePresets: ReadonlyArray<SnoozePreset> } {
  const presetSettings = options.presets ?? getSnoozeSettings().snoozePresets;
  const timestampFormat = options.timestampFormat ?? getClientSettings().timestampFormat;
  const formatTime = (date: Date) => formatShortTimestamp(date.toISOString(), timestampFormat);
  const snoozePresets = resolveSnoozePresets(now, { presets: presetSettings, formatTime });
  const running = card.status === "running";
  const items = buildThreadActionMenuItems({
    canOperate: true,
    canFind: true,
    canRename: options.fromSearch !== true,
    branch: null,
    projectFilter: null,
    isPinned: card.pinnedAt != null,
    isSettled: cardIsSettled(card),
    autoSettleEnabled: card.autoSettleDisabledAt == null,
    isSnoozed: cardIsSnoozed(card, now),
    canSnoozeNow: cardCanSnooze(card, now),
    // v1 Sidebar.tsx:2460: a request in progress shows "Regenerating…", disabled.
    isRegeneratingTitle: card.titleRegeneration != null,
    // v1 disables archive while a run is going (archive rejects attached providers).
    isRunning: running,
    // Shown so it is not hidden; disabled below until GOAT 2 has a host mark-unread.
    hasCompletedRun: true,
    supports: { settlement: true, autoSettleOptOut: true, snooze: true, pinning: true, titleRegeneration: true },
    snoozePresets,
  });
  return { items: laterDisabled(items), snoozePresets };
}

/** goat-thread link markdown for "Copy > Thread" (GOAT's thread link form). */
export function threadLinkMarkdown(card: ThreadCard): string {
  return "[" + card.title + "](goat-thread://v1/" + card.id + ")";
}

/** What a menu pick does: the host commands and the row's own actions. */
export interface ThreadMenuActions {
  readonly pin: () => void;
  readonly unpin: () => void;
  readonly settle: () => void;
  readonly unsettle: () => void;
  readonly snooze: (snoozedUntil: string) => void;
  /** v1 "Custom…" (Sidebar.tsx:2524-2534): v1's custom snooze dialog (requestCustomSnooze), then snooze when chosen. */
  readonly customSnooze: () => void;
  readonly unsnooze: () => void;
  readonly setAutoSettle: (enabled: boolean) => void;
  readonly rename: () => void;
  readonly regenerateTitle: () => void;
  readonly archive: () => void;
  readonly delete: () => void;
  readonly copy: (text: string, what: string) => void;
  readonly openProjectSettings: (projectId: string | null) => void;
}

/** v1 Sidebar.tsx:2530-2690 (handleThreadContextMenu after the pick): run the picked item. Disabled items never come
 * back from the menu; an id GOAT 2 does not serve does nothing. */
export function runThreadMenuPick(
  picked: string,
  card: ThreadCard,
  snoozePresets: ReadonlyArray<SnoozePreset>,
  now: Date,
  actions: ThreadMenuActions,
  options: {
    readonly presets?: ReadonlyArray<SnoozePresetSetting>;
    readonly timestampFormat?: TimestampFormat;
  } = {},
): void {
  if (picked.startsWith("snooze:")) {
    if (picked === "snooze:custom") return actions.customSnooze();
    const presetSettings = options.presets ?? getSnoozeSettings().snoozePresets;
    const timestampFormat = options.timestampFormat ?? getClientSettings().timestampFormat;
    const formatTime = (date: Date) => formatShortTimestamp(date.toISOString(), timestampFormat);
    const preset = pickSnoozePreset({
      shown: snoozePresets,
      id: picked.slice("snooze:".length),
      now,
      presets: presetSettings,
      formatTime,
    });
    if (preset) actions.snooze(preset.snoozedUntil);
    return;
  }
  switch (picked) {
    case "find":
      openThreadFindForId(card.id);
      window.dispatchEvent(new CustomEvent("goat2-open-find-thread", { detail: card.id }));
      return;
    case "pin": return actions.pin();
    case "unpin": return actions.unpin();
    case "settle": return actions.settle();
    case "unsettle": return actions.unsettle();
    case "unsnooze": return actions.unsnooze();
    case "auto-settle:enabled":
    case "auto-settle:disabled":
      return actions.setAutoSettle(picked === "auto-settle:enabled");
    case "rename": return actions.rename();
    case "regenerate-title": return actions.regenerateTitle();
    case "archive": return actions.archive();
    case "delete": return actions.delete();
    case "copy-path": return actions.copy(card.engine.cwd, "path");
    case "copy-thread": return actions.copy(threadLinkMarkdown(card), "thread link");
    case "copy-thread-id": return actions.copy(card.id, "thread ID");
    case "project-settings": return actions.openProjectSettings(card.projectId);
    default: return;
  }
}
