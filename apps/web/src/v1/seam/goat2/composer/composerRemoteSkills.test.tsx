// @vitest-environment jsdom
// A thread on another machine runs that machine's skills: its composer must not offer this machine's skill catalog
// (the names may not exist there), and the skill trigger says why (owner remote parity sweep, 2026-12-04).
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, expect, it } from "vitest";
import type { GlobalSkillEntry } from "@goat2/contracts-rs";
import { HostClient } from "../../../../host/client.ts";
import { blankCard, FakeHost } from "../../../../host/fakeHost.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../../host/outbox.ts";
import { __resetComposerTriggerCachesForTests, useComposerTriggerSources } from "./useComposerTriggerSources.ts";
import { targetNewThreadMachine } from "../newThreadDraft.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const skills: GlobalSkillEntry[] = [{ name: "goat:review", path: "/home/.goat/skills/review", scope: "goat", enabled: true, displayName: "Code Review", description: "Review pull request diffs" }];

async function skillMenu(threadId: string | null, disabledBuiltIns: string[] | undefined = [], remoteSkills?: Record<string, GlobalSkillEntry[]>, localDisabledGlobals?: string[]) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  // This host's own global skills come from its feed (rescan_global_skills), as in the app.
  const fake = new FakeHost({ epoch: "test", threads: {}, bots: [], projects: [], globalSkills: skills, ...(remoteSkills ? { remoteSkills } : {}) });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  const local = blankCard("local-card", "user", "Local", "2026-12-04T00:00:00Z", { botId: null, parent: null, model: "m", cwd: "/repo" });
  const remote = { ...local, id: "remote-card", title: "Remote", machine: { nodeId: "mbp-hub", name: "jun's MacBook Pro" } };
  let result!: ReturnType<typeof useComposerTriggerSources>;
  function Harness() {
    result = useComposerTriggerSources({
      trigger: { kind: "skill", query: "", rangeStart: 0, rangeEnd: 1 },
      cwd: "/repo", threadId, cardsOverride: { "local-card": local, "remote-card": remote }, sideChatAvailable: false, canFork: false,
      computerUseTargetsOverride: null, disabledBuiltInSkillsOverride: disabledBuiltIns, disabledGlobalSkillsOverride: localDisabledGlobals,
    });
    return null;
  }
  act(() => root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null }, children: createElement(Harness) })));
  // Let this host's skill feed answer and the menu settle.
  for (let i = 0; i < 5; i++) await act(async () => { await new Promise((resolve) => setTimeout(resolve, 20)); });
  const done = () => { act(() => root.unmount()); host.remove(); client.close(); };
  return { items: () => result.items, emptyMessage: () => result.emptyMessage, done };
}

beforeEach(() => { __resetComposerTriggerCachesForTests(); });

const names = (items: ReadonlyArray<unknown>) => items.map((item) => (item as { name?: string }).name);

it("a remote thread's skill trigger offers none of this machine's own skill files, only what every host has", async () => {
  const { items, emptyMessage, done } = await skillMenu("remote-card");
  try {
    expect(names(items())).not.toContain("goat:review");
    expect(names(items())).toContain("goat-discipline");
  } finally { done(); }
});

it("a remote thread's skill trigger says why when nothing is left to offer", async () => {
  const { items, emptyMessage, done } = await skillMenu("remote-card", ["goat-discipline", "goat-docs"]);
  try {
    expect(items()).toEqual([]);
    expect(emptyMessage()).toBe("Skills on jun's MacBook Pro isn't available yet · Local threads only for now");
  } finally { done(); }
});

it("a local thread's skill trigger still offers this machine's skills", async () => {
  const { items, emptyMessage, done } = await skillMenu("local-card");
  try {
    expect(names(items())).toContain("goat:review");
  } finally { done(); }
});


it("a new thread aimed at another machine offers none of this machine's skills either", async () => {
  targetNewThreadMachine({ nodeId: "mbp-hub", name: "jun's MacBook Pro" });
  const { items, emptyMessage, done } = await skillMenu(null);
  try {
    expect(names(items())).not.toContain("goat:review");
  } finally { done(); targetNewThreadMachine(null); }
});

it("with a host that reads them there, a remote thread's skill trigger offers that machine's skills, not this one's", async () => {
  const owners: GlobalSkillEntry[] = [{ name: "goat:deploy", path: "/Users/jun/.goat/skills/deploy", scope: "goat", enabled: true, displayName: "Deploy", description: "Deploy from the MacBook" }];
  const { items, done } = await skillMenu("remote-card", [], { "mbp-hub": owners });
  try {
    expect(names(items())).toContain("goat:deploy");
    expect(names(items())).not.toContain("goat:review");
  } finally { done(); }
});

it("a remote thread's owner skills are filtered by the owner's settings, not by this machine's", async () => {
  const owners: GlobalSkillEntry[] = [{ name: "goat:deploy", path: "/Users/jun/.goat/skills/deploy", scope: "goat", enabled: true, displayName: "Deploy", description: "Deploy from the MacBook" }];
  // This machine turned its own goat:deploy off; the MacBook (whose catalog already reflects its settings) did not.
  const { items, done } = await skillMenu("remote-card", undefined, { "mbp-hub": owners }, ["goat:deploy"]);
  try {
    expect(names(items())).toContain("goat:deploy");
  } finally { done(); }
});

it("F-5: a new thread aimed at a remote machine loads that machine's global skills when remoteSkills is on", async () => {
  targetNewThreadMachine({ nodeId: "mbp-hub", name: "jun's MacBook Pro" });
  const owners: GlobalSkillEntry[] = [{ name: "goat:deploy", path: "/Users/jun/.goat/skills/deploy", scope: "goat", enabled: true, displayName: "Deploy", description: "Deploy from the MacBook" }];
  const { items, done } = await skillMenu(null, [], { "mbp-hub": owners });
  try {
    expect(names(items())).toContain("goat:deploy");
    expect(names(items())).not.toContain("goat:review");
  } finally { done(); targetNewThreadMachine(null); }
});
