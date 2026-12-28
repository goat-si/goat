// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import type { CloudAgentSessionState } from "@goat2/contracts-rs";
import { insertDroppedThreadContext } from "../composer/insertDroppedThreadContext.ts";
import { canNestThread } from "../sidebar/threadParent.ts";
import { readCloudMarks } from "./cloudMarks.ts";
import type { CloudSessionRow } from "./cloudSessions.ts";
import { runCloudShortcut } from "./cloudShortcuts.ts";

const rows = (lifecycle: string): CloudSessionRow[] => [{ machine: null, session: { id: "s", providerId: "devinCloud", providerInstanceId: "a", lifecycle, title: "Fix it", createdAt: "", updatedAt: "" } as CloudAgentSessionState }];
const ref = { id: "s", machine: null };
const KEY = "cloud:local:s";
afterEach(() => window.localStorage.clear());

describe("a cloud session is no thread of a host", () => {
  it("nests under no thread, and no thread nests under it", () => {
    const thread = { id: "t1", archivedAt: null, parent: null } as Parameters<typeof canNestThread>[0];
    const cloud = { ...thread, id: KEY };
    expect(canNestThread({ ...thread, id: "t2" }, thread, () => undefined)).toBe(true);
    expect(canNestThread(thread, cloud, () => undefined)).toBe(false);
    expect(canNestThread(cloud, thread, () => undefined)).toBe(false);
  });

  it("becomes no thread chip in a composer", () => {
    const insertChips = vi.fn();
    const client = { getSnapshot: () => ({ state: { cards: {} } }) } as unknown as Parameters<typeof insertDroppedThreadContext>[0];
    const editor = { current: { insertChips } } as unknown as Parameters<typeof insertDroppedThreadContext>[2];
    insertDroppedThreadContext(client, null, editor, [{ threadId: KEY }] as Parameters<typeof insertDroppedThreadContext>[3]);
    expect(insertChips).not.toHaveBeenCalled();
    insertDroppedThreadContext(client, null, editor, [{ threadId: KEY }, { threadId: "t1" }] as Parameters<typeof insertDroppedThreadContext>[3]);
    expect(insertChips.mock.calls[0]?.[0]).toHaveLength(1);
  });
});

describe("the thread shortcuts on an open session", () => {
  it("pin it and mark it done on this device", () => {
    expect(runCloudShortcut(rows("sleeping"), "toggle_pin_thread", ref, [])).toBe(true);
    expect(readCloudMarks()[KEY]?.pinnedAt).toBeTruthy();
    runCloudShortcut(rows("sleeping"), "toggle_pin_thread", ref, []);
    expect(readCloudMarks()[KEY]?.pinnedAt).toBeNull();
    runCloudShortcut(rows("sleeping"), "toggle_settle_thread", ref, []);
    expect(readCloudMarks()[KEY]?.settledOverride).toBe("settled");
  });

  it("leave one that works in the list, and take no other shortcut", () => {
    expect(runCloudShortcut(rows("running"), "toggle_settle_thread", ref, [])).toBe(false);
    expect(runCloudShortcut(rows("sleeping"), "copy_thread_reference", ref, [])).toBe(false);
    expect(runCloudShortcut([], "toggle_pin_thread", ref, [])).toBe(false);
    expect(readCloudMarks()).toEqual({});
  });
});
