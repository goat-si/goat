import { afterEach, expect, it } from "vitest";
import { noteBrowserOwner, notePersonInput, reloadPersonHoldsForTests, usePersonHeldBrowserTabs } from "./personHold.ts";

const threadId = "t-hold";
const tabId = JSON.stringify(["goat2-local", threadId, null, "tab-1"]);
const owner = (value: string, sequence: number, target = tabId) => noteBrowserOwner({ type: "browser_tab_owner", subId: "s", threadId, tabId: target, generation: 1, owner: value, sequence });
const ready = () => noteBrowserOwner({ type: "browser_tab_owners_caught_up", subId: "s", threadId });
afterEach(reloadPersonHoldsForTests);

it("retains an in-flight human takeover across same-epoch replay", () => {
  owner("agent", 100);
  noteBrowserOwner({ type: "browser_tab_owners_caught_up", subId: "s", threadId, ownerEpoch: "host-1" } as never);
  notePersonInput(threadId, tabId, "human");
  notePersonInput(threadId, tabId, "none");
  noteBrowserOwner({ type: "browser_tab_owners_reset", threadId: null });
  owner("agent", 100);
  noteBrowserOwner({ type: "browser_tab_owners_caught_up", subId: "s", threadId, ownerEpoch: "host-1" } as never);
  expect(usePersonHeldBrowserTabs.getState().local[tabId]).toBeDefined();
  owner("person", 101);
  owner("agent", 102);
  expect(usePersonHeldBrowserTabs.getState().local[tabId]).toBeUndefined();
});

it("accepts ordered host ownership only after replay completes", () => {
  owner("agent", 1);
  expect(usePersonHeldBrowserTabs.getState().ready.has(threadId)).toBe(false);
  ready();
  expect(usePersonHeldBrowserTabs.getState().owners[tabId]?.owner).toBe("agent");
  owner("person", 3);
  owner("agent", 2);
  expect(usePersonHeldBrowserTabs.getState().owners[tabId]?.owner).toBe("person");
  noteBrowserOwner({ type: "browser_tab_owners_reset", threadId });
  expect(usePersonHeldBrowserTabs.getState().owners[tabId]).toBeUndefined();
  expect(usePersonHeldBrowserTabs.getState().ready.has(threadId)).toBe(false);
});

it("masks local input until a newer host agent record, even after idle", () => {
  owner("agent", 10); ready();
  notePersonInput(threadId, tabId, "human");
  owner("person", 11);
  notePersonInput(threadId, tabId, "none");
  owner("agent", 10);
  expect(usePersonHeldBrowserTabs.getState().local[tabId]).toBeDefined();
  owner("agent", 12);
  expect(usePersonHeldBrowserTabs.getState().local[tabId]).toBeUndefined();
});

it("keeps a local takeover through a replay with an older agent record", () => {
  owner("agent", 10); ready();
  notePersonInput(threadId, tabId, "human");
  notePersonInput(threadId, tabId, "none");
  noteBrowserOwner({ type: "browser_tab_owners_reset", threadId });
  owner("agent", 10); ready();
  expect(usePersonHeldBrowserTabs.getState().local[tabId]).toBeDefined();
});

it("keeps local input on host restart but accepts a newer claim from the restarted sequence", () => {
  owner("agent", 100); ready();
  notePersonInput(threadId, tabId, "human");
  owner("person", 101);
  notePersonInput(threadId, tabId, "none");
  noteBrowserOwner({ type: "browser_tab_owners_reset", threadId: null });
  expect(usePersonHeldBrowserTabs.getState().local[tabId]).toBeDefined();
  owner("agent", 1); ready();
  expect(usePersonHeldBrowserTabs.getState().local[tabId]).toBeUndefined();
});

it("does not release a restarted host's claim while local input is still recent", () => {
  owner("agent", 100); ready();
  notePersonInput(threadId, tabId, "human");
  noteBrowserOwner({ type: "browser_tab_owners_reset", threadId: null });
  owner("agent", 1); ready();
  expect(usePersonHeldBrowserTabs.getState().local[tabId]).toBeDefined();
  notePersonInput(threadId, tabId, "none");
  expect(usePersonHeldBrowserTabs.getState().local[tabId]).toBeUndefined();
});

it("resets only the affected thread's local sequence baseline", () => {
  owner("agent", 100); ready();
  notePersonInput(threadId, tabId, "human");
  owner("person", 101);
  notePersonInput(threadId, tabId, "none");
  noteBrowserOwner({ type: "browser_tab_owners_reset", threadId, sequenceReset: true });
  owner("agent", 1); ready();
  expect(usePersonHeldBrowserTabs.getState().local[tabId]).toBeUndefined();
});

it("does not release local input for a delayed agent record before the host reports the takeover", () => {
  owner("agent", 1); ready();
  notePersonInput(threadId, tabId, "human");
  notePersonInput(threadId, tabId, "none");
  owner("agent", 2);
  expect(usePersonHeldBrowserTabs.getState().local[tabId]).toBeDefined();
  owner("person", 3);
  owner("agent", 4);
  expect(usePersonHeldBrowserTabs.getState().local[tabId]).toBeUndefined();
});

it("tracks unknown and closed tabs separately", () => {
  const other = "other-tab";
  owner("agent", 1); owner("unknown", 2, other); ready();
  expect(usePersonHeldBrowserTabs.getState().owners[other]?.owner).toBe("unknown");
  noteBrowserOwner({ type: "browser_tab_owner", subId: "s", threadId, tabId: other, generation: 1, owner: "unknown", sequence: 3, closed: true });
  expect(usePersonHeldBrowserTabs.getState().owners[other]).toBeUndefined();
  expect(usePersonHeldBrowserTabs.getState().owners[tabId]?.owner).toBe("agent");
});
