// The sidebar's code for cloud sessions, in one chunk (cloudSidebarCode.ts loads it).
import { webT } from "../i18n/index.ts";
import "../i18n/groups/cloudAgents.ts";
import type { Goat2SidebarProvider } from "../sidebar/ThreadSidebarVirtualList.tsx";
import { pushSidebarUndo } from "../surfaces.ts";
import { markCloudSession } from "./cloudMarks.ts";
import { cloudInstanceId } from "./cloudCards.ts";
import { cloudProviderMeta } from "./cloudProviders.ts";
export { createCloudCards } from "./cloudCards.ts";
export { cloudCallbacks } from "./cloudCallbacks.ts";
export { openCloudMenu } from "./cloudMenu.ts";
export { runCloudShortcut } from "./cloudShortcuts.ts";
export { readCloudMarks, subscribeCloudMarks } from "./cloudMarks.ts";
export { readCloudSessions, subscribeCloudSessions } from "./cloudSessions.ts";

export const cloudWord = () => webT("cloudAgents.sidebar.title");
export const cardText = { untitled: (provider: string) => webT("cloudAgents.session.untitled", { provider }) };

/** The rows' icons and names. */
const cloudProviderEntries: ReadonlyArray<Goat2SidebarProvider> = ["claudeCloud", "codexCloud", "devinCloud", "grokCloud", "antigravityCloud"].map((id) => {
  const { driver, label } = cloudProviderMeta(id);
  return { instanceId: cloudInstanceId(id), driver, displayName: label, enabled: true, plainMark: true };
});

const merged = new WeakMap<ReadonlyArray<Goat2SidebarProvider>, ReadonlyArray<Goat2SidebarProvider>>();
/** The same list for the same providers, so the rows do not draw again. */
export function withCloudProviders(providers: ReadonlyArray<Goat2SidebarProvider> | null): ReadonlyArray<Goat2SidebarProvider> {
  if (!providers) return cloudProviderEntries;
  const all = merged.get(providers) ?? [...providers, ...cloudProviderEntries];
  merged.set(providers, all);
  return all;
}

export function putAway(key: string): void {
  markCloudSession(key, { archivedAt: new Date().toISOString() });
  pushSidebarUndo({ kind: "archive", summary: webT("cloudAgents.menu.isPutAway"), onUndo: async () => { markCloudSession(key, { archivedAt: null }); } });
}
