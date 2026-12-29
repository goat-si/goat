// The thread shortcuts on an open cloud session. A session is no thread of a host, so they change what this device keeps of its row.
import { requestThreadRename } from "../surfaces.ts";
import { topOfPinnedRunOrderKey } from "../sidebar/ThreadSidebarVirtualList.tsx";
import { cloudSessionKey, type CloudSessionRef } from "../ui-state/uiState.ts";
import { cloudRowStays } from "./cloudCards.ts";
import { markCloudSession, readCloudMarks } from "./cloudMarks.ts";
import type { CloudSessionRow } from "./cloudSessions.ts";

/** false: the shortcut is none of a cloud session's. */
export function runCloudShortcut(rows: ReadonlyArray<CloudSessionRow>, action: string, ref: CloudSessionRef, pinned: ReadonlyArray<string | null | undefined>): boolean {
  const session = rows.find((row) => row.session.id === ref.id && (row.machine?.nodeId ?? null) === (ref.machine?.nodeId ?? null))?.session;
  if (!session) return false;
  const key = cloudSessionKey(ref);
  const all = readCloudMarks();
  const marks = all[key];
  const now = new Date().toISOString();
  switch (action) {
    case "rename_thread": {
      const title = marks?.title || session.title || "";
      void requestThreadRename(title).then((next) => { if (next !== null && next !== title.trim()) markCloudSession(key, { title: next }); });
      return true;
    }
    case "toggle_pin_thread": {
      const keys = [...pinned, ...Object.values(all).filter((entry) => entry.pinnedAt).map((entry) => entry.pinOrderKey)];
      markCloudSession(key, marks?.pinnedAt ? { pinnedAt: null, pinOrderKey: null } : { pinnedAt: now, pinOrderKey: topOfPinnedRunOrderKey(keys) });
      return true;
    }
    case "toggle_settle_thread":
      if (cloudRowStays(session)) return false;
      markCloudSession(key, marks?.settledOverride === "settled" ? { settledOverride: "active", settledAt: null } : { settledOverride: "settled", settledAt: now, visitedAt: now, unread: false });
      return true;
    default:
      return false;
  }
}
