// The menu of a cloud session's row: a thread's own steps that fit a session, then those of the session. Check now wakes nothing.
import type { ContextMenuItem } from "@goat2/contracts";
import { showContextMenuFallback } from "../contextMenuFallback.ts";
import { openExternalUrl } from "../surfaces.shell.ts";
import { shortcutActionToast } from "../surfaces.ts";
import "../i18n/groups/cloudAgents.ts";
import { webT } from "../i18n/index.ts";
import type { HostClient } from "../host/client.ts";
import { threadKey } from "../host/threadIdentity.ts";
import type { Goat2SidebarCard } from "../sidebar/cardShell.ts";
import type { ThreadSidebarListProps } from "../sidebar/ThreadSidebarList.tsx";
import { topOfPinnedRunOrderKey } from "../sidebar/ThreadSidebarVirtualList.tsx";
import { cloudRefOfRow } from "../ui-state/rowPlace.ts";
import { cloudSessionKey } from "../ui-state/uiState.ts";
import { controlCloudSession, readCloudSession, type CloudAnswer } from "./cloudAgentClient.ts";
import { pageUrl } from "./cloudGate.ts";
import { cloudRowStays } from "./cloudCards.ts";
import { canCheck, cloudSteps } from "./cloudLifecycle.ts";
import { readCloudMarks } from "./cloudMarks.ts";
import { loadCloudAccounts, readCloudAccounts } from "./cloudOverviews.ts";
import { cloudProviderMeta, knownCloudProvider } from "./cloudProviders.ts";
import { keepCloudSession, readCloudSessions } from "./cloudSessions.ts";
import { capabilitiesOf } from "./cloudTargets.ts";
import { confirmWithDialogFallback } from "../confirmDialog.ts";
import type { CloudAgentSessionState } from "@goat2/contracts-rs";

type RowCallbacks = Pick<ThreadSidebarListProps, "onOpenThread" | "onPin" | "onUnpin" | "onMarkThreadsRead" | "onMarkUnread" | "onSettle" | "onUnsettle" | "onArchive">;
interface RowMenu extends RowCallbacks {
  /** The rows of the list, to place a newly pinned one on top. */
  readonly shells: ReadonlyArray<{ readonly pinnedAt?: unknown; readonly pinOrderKey?: string | null | undefined }>;
  readonly onRenameStart: () => void;
}

/** true: this row is a cloud session, and its menu is up. */
export function openCloudMenu(client: HostClient, card: Goat2SidebarCard, position: { readonly x: number; readonly y: number }, row: RowMenu): boolean {
  const ref = cloudRefOfRow(card.id);
  if (!ref) return false;
  void show(client, ref, card, position, row);
  return true;
}

async function show(client: HostClient, ref: NonNullable<ReturnType<typeof cloudRefOfRow>>, card: Goat2SidebarCard, position: { readonly x: number; readonly y: number }, menu: RowMenu): Promise<void> {
  const key = threadKey(card.id, card.machine);
  const row = readCloudSessions(client).find((entry) => entry.session.id === ref.id && (entry.machine?.nodeId ?? null) === (ref.machine?.nodeId ?? null));
  if (!row) return;
  const { session, machine } = row;
  const providerId = knownCloudProvider(session.providerId);
  const target = providerId ? { providerId, providerInstanceId: session.providerInstanceId, machine } : null;
  if (target && !capabilitiesOf(readCloudAccounts(client), target)) await loadCloudAccounts(client, machine);
  const can = target ? capabilitiesOf(readCloudAccounts(client), target) : null;
  const page = pageUrl(session.url);
  const away = readCloudMarks()[cloudSessionKey(ref)]?.archivedAt != null;
  const items: ContextMenuItem[] = [
    { id: "open", label: webT("cloudAgents.session.open") },
    card.pinnedAt != null ? { id: "unpin", label: webT("sidebar.row.unpin") } : { id: "pin", label: webT("sidebar.row.pin") },
    { id: "rename", label: webT("cloudAgents.menu.rename") },
    card.unread ? { id: "read", label: webT("cloudAgents.menu.markRead") } : { id: "unread", label: webT("cloudAgents.menu.markUnread") },
    // What works or asks stays in the list, so it offers neither.
    ...(away ? [{ id: "unsettle", label: webT("cloudAgents.menu.showAgain") }] : cloudRowStays(session) ? [] : [
      card.settledOverride === "settled" ? { id: "unsettle", label: webT("sidebar.row.reopen") } : { id: "settle", label: webT("sidebar.row.markDone") },
      { id: "archive", label: webT("cloudAgents.menu.putAway") },
    ]),
    ...(canCheck(session, can) ? [{ id: "check", label: webT("cloudAgents.session.check"), separatorBefore: true }] : []),
    ...(page ? [{ id: "page", label: webT("cloudAgents.session.page", { provider: cloudProviderMeta(session.providerId).label }) }] : []),
    ...(cloudSteps(session, can).steps.includes("stop") ? [{ id: "stop", label: webT("cloudAgents.step.stop"), destructive: true, separatorBefore: true }] : []),
  ];
  const settle = (answer: CloudAnswer<CloudAgentSessionState>) => {
    if (answer.ok) keepCloudSession(client, machine, answer.value);
    else shortcutActionToast("error", answer.message);
  };
  switch (await showContextMenuFallback(items, position)) {
    case "open": return menu.onOpenThread(key);
    case "pin": return menu.onPin(key, topOfPinnedRunOrderKey(menu.shells.filter((shell) => shell.pinnedAt != null).map((shell) => shell.pinOrderKey)));
    case "unpin": return menu.onUnpin(key);
    case "rename": return menu.onRenameStart();
    case "read": return void menu.onMarkThreadsRead([key]);
    case "unread": return menu.onMarkUnread?.(key);
    case "settle": return menu.onSettle(key);
    case "unsettle": return menu.onUnsettle(key);
    case "archive": return menu.onArchive(key);
    case "check": return settle(await readCloudSession(client, session.id, machine, true));
    case "page": return void openExternalUrl(page ?? "");
    case "stop":
      if (await confirmWithDialogFallback(webT("cloudAgents.step.stopAsk"), { variant: "destructive" })) settle(await controlCloudSession(client, session.id, { kind: "stop" }, machine));
  }
}
