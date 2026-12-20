// @vitest-environment jsdom
// Decision Inbox for the Codex engine's hook trust notice (engine/hook_trust.rs): a local item names its kind, a
// remote one arrives shortened to its title; both load the thread's hooks and approve them through codex_hooks update,
// never through a generic Approve on the notice.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { loadDeferredSurfaces } from "../surfaces.ts";
import { blankCard, FakeHost, item as turnItem } from "../host/fakeHost.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { threadKey } from "../host/threadIdentity.ts";
import type { ThreadCard } from "../host/wire.ts";
import type { ClientFrame } from "@goat2/contracts-rs";
import { InboxScreen } from "../inbox/InboxScreen.tsx";
import { installGoat2InboxPort, setGoat2InboxSource, type Goat2InboxResolve } from "../inbox/source.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const FIXED_NOW = () => new Date("2026-12-16T06:00:00Z");
const AT = "2026-12-16T05:50:00Z";
const SUMMARY =
  "Codex hooks need approval: 3 hooks from plugin codexclaw@codexclaw changed (sessionStart, stop, userPromptSubmit). Codex skips them until you approve. Approve them in GOAT on a computer: the thread's hook banner, the Inbox or Settings > Providers > Codex.";
const MACHINE = { nodeId: "node-desktop-win", name: "DESKTOP-WIN" };

type Source = NonNullable<Parameters<typeof setGoat2InboxSource>[0]>;

let uninstallPort: (() => void) | null = null;

beforeAll(loadDeferredSurfaces);

afterEach(() => {
  uninstallPort?.();
  uninstallPort = null;
  setGoat2InboxSource(null);
  document.body.innerHTML = "";
});

function codexCard(id: string, machine?: { nodeId: string; name: string }): ThreadCard {
  const base = blankCard(id, "thread", "Windows hooks thread", AT, { botId: null, parent: null, model: "gpt-6.1-terra", cwd: "C:\\work" });
  return {
    ...base,
    engine: { ...base.engine, providerInstanceId: "codex" },
    status: "needs_you",
    openAsks: 1,
    needsYou: { kind: "approval", summary: SUMMARY } as ThreadCard["needsYou"],
    ...(machine ? { machine } : {}),
  };
}

function hostItem(threadId: string, extra: Record<string, unknown>) {
  return {
    source: "pending_request" as const,
    kind: "approval" as const,
    counted: true,
    from: { threadId, threadTitle: "Windows hooks thread" },
    title: SUMMARY,
    context: "",
    options: [],
    recommended: null,
    expiresAt: null,
    status: "open" as const,
    answer: null,
    answeredBy: null,
    createdAt: AT,
    updatedAt: AT,
    humanRequired: true,
    routedTo: "person" as const,
    ...extra,
  };
}

/** The thread's live requests as the Inbox bridge or the detail's thread watch holds them. */
function liveThread(threadId: string, requestId: string, requestKind: string) {
  const itemId = `approval:${requestId}`;
  return {
    open: [{ type: "request.opened", requestId, runId: null, itemId, kind: "approval", summary: SUMMARY, at: AT }],
    items: {
      [requestId]: {
        ...turnItem(threadId, "", itemId, AT, {
          type: "approval_request",
          requestId,
          requestKind,
          prompt: SUMMARY,
          options: [{ decision: "decline", label: "Not now" }],
        }),
        status: "waiting",
      },
    },
    caughtUp: true,
  };
}

async function waitForOpen(fake: FakeHost): Promise<void> {
  if (fake.state === "open") return;
  await new Promise<void>((resolve) => {
    const off = fake.onState((state) => {
      if (state === "open") {
        off();
        resolve();
      }
    });
  });
}

async function setup(source: Source) {
  setGoat2InboxSource(source);
  const fake = new FakeHost(demoWorld(), { latency: 0, connect: "open", now: () => AT });
  fake.enableCodexHooksScene();
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const render = (children: ReturnType<typeof createElement> | null) =>
    act(() => root.render(createElement(HostProvider, { value: { client, desktop: false, build: null, now: FIXED_NOW }, children })));
  // The Inbox opens on a connected host (as in the app): wait for the transport to open, then show it.
  render(null);
  await act(async () => {
    await waitForOpen(fake);
  });
  await settle();
  render(createElement(InboxScreen, { onOpenThread: () => {} }));
  return { fake, client, container, root };
}

async function settle(rounds = 20) {
  for (let i = 0; i < rounds; i += 1) {
    await act(async () => {
      await Promise.resolve();
    });
  }
}

type CodexHooksFrame = Extract<ClientFrame, { readonly type: "codex_hooks" }>;

function codexHookFrames(fake: FakeHost, op: "list" | "update"): CodexHooksFrame[] {
  return fake.received.filter((f): f is CodexHooksFrame => f.type === "codex_hooks" && f.request.op === op);
}

async function waitForCodexHookFrame(fake: FakeHost, op: "list" | "update", minCount = 1): Promise<CodexHooksFrame> {
  return vi.waitFor(async () => {
    await settle(4);
    const frames = codexHookFrames(fake, op);
    const last = frames.at(-1);
    if (frames.length < minCount || !last) {
      throw new Error(`Waiting for codex_hooks ${op} frame (${frames.length}/${minCount})`);
    }
    return last;
  });
}

describe("Codex hook approvals in the Decision Inbox", () => {
  it("shows a local notice's hooks, approves them with pinned hashes, and answers Not now", async () => {
    const resolved: Goat2InboxResolve[] = [];
    uninstallPort = installGoat2InboxPort({ resolve: async (body) => (resolved.push(body), { ok: true }) });
    const card = codexCard("t-hooks");
    const item = hostItem("t-hooks", {
      id: "pending:t-hooks:codex:1:hooks:1",
      dock: { threadId: "t-hooks", requestId: "codex:1:hooks:1" },
      pending: {
        threadId: "t-hooks",
        requestId: "codex:1:hooks:1",
        questions: [],
        approval: { kind: "codex-hooks", prompt: SUMMARY },
      },
    });
    const { fake, client, container, root } = await setup({
      connected: true,
      waiting: [],
      cards: { [card.id]: card },
      threads: {},
      inbox: { loaded: true, items: [item], unavailable: null },
    } as unknown as Source);
    try {
      const listFrame = await waitForCodexHookFrame(fake, "list");
      await settle();
      const panel = container.querySelector("[data-codex-hooks-inbox]");
      expect(panel).not.toBeNull();
      expect(panel?.textContent).toContain("Codex hooks need approval");
      expect(container.querySelector("[data-inbox-item]")?.textContent).toContain("Codex hooks");
      // No generic Approve / Always allow on the notice: trust goes through codex_hooks update only.
      expect(container.querySelector("[data-inbox-approval-action]")).toBeNull();
      expect(listFrame).toMatchObject({ request: { op: "list", threadId: "t-hooks" } });
      const rows = container.querySelectorAll("[data-codex-hooks-inbox-hook]");
      expect(rows.length).toBe(3);

      await act(async () => {
        (container.querySelector("[data-codex-hooks-inbox-approve-all]") as HTMLButtonElement).click();
      });
      const update = await waitForCodexHookFrame(fake, "update");
      await settle();
      expect(update).toMatchObject({ request: { op: "update", threadId: "t-hooks" } });
      expect("machine" in update ? update.machine : undefined).toBeUndefined();
      const updates = update.request.op === "update" ? update.request.updates : [];
      expect(updates.map((u) => u.hookId).sort()).toEqual(
        ["codex_hook_demo_project_pre_tool_use_01", "codex_hook_demo_project_stop_02", "codex_hook_demo_user_modified_03"].sort(),
      );
      expect(updates.find((u) => u.hookId === "codex_hook_demo_user_modified_03")?.trustedHash).toBe(
        "decl_user_03/content_user_03_v2",
      );
      expect(container.querySelector("[data-codex-hooks-inbox-clear]")).not.toBeNull();

      await act(async () => {
        (container.querySelector("[data-codex-hooks-inbox-not-now]") as HTMLButtonElement).click();
      });
      expect(resolved).toEqual([{ threadId: "t-hooks", requestId: "codex:1:hooks:1", outcome: "decline" }]);
    } finally {
      act(() => root.unmount());
      client.close();
    }
  });

  it("confirms another machine's shortened notice from the thread's live requests, approves there, and leaves when the feed drops it", async () => {
    const resolved: Goat2InboxResolve[] = [];
    uninstallPort = installGoat2InboxPort({ resolve: async (body) => (resolved.push(body), { ok: true }) });
    const card = codexCard("t-remote", MACHINE);
    const key = threadKey(card.id, MACHINE);
    const item = hostItem("t-remote", {
      id: "pending:t-remote:remote-node-desktop-win-approval",
      machine: MACHINE,
      truncated: true,
    });
    const { fake, client, container, root } = await setup({
      connected: true,
      waiting: [],
      cards: { [key]: card },
      threads: { [key]: liveThread("t-remote", "codex:7:hooks:2", "codex-hooks") },
      inbox: { loaded: true, items: [item], unavailable: null },
    } as unknown as Source);
    try {
      const listFrame = await waitForCodexHookFrame(fake, "list");
      await settle();
      expect(container.querySelector("[data-codex-hooks-inbox]")).not.toBeNull();
      expect(container.querySelector("[data-inbox-approval-action]")).toBeNull();
      // Not now answers the notice's real request (from the live thread), not the feed's shortened id.
      await act(async () => {
        (container.querySelector("[data-codex-hooks-inbox-not-now]") as HTMLButtonElement).click();
      });
      expect(resolved).toEqual([{ threadId: key, requestId: "codex:7:hooks:2", outcome: "decline" }]);
      expect(listFrame).toMatchObject({
        machine: MACHINE,
        request: { op: "list", threadId: "t-remote", instanceId: "codex" },
      });
      await act(async () => {
        (container.querySelector("[data-codex-hooks-inbox-approve-all]") as HTMLButtonElement).click();
      });
      const updateFrame = await waitForCodexHookFrame(fake, "update");
      await settle();
      expect(updateFrame).toMatchObject({
        machine: MACHINE,
        request: { op: "update", threadId: "t-remote" },
      });

      // The engine closes the notice once nothing waits; the host feed drops it and the Inbox follows.
      act(() =>
        setGoat2InboxSource({
          connected: true,
          waiting: [],
          cards: {},
          threads: {},
          inbox: { loaded: true, items: [], unavailable: null },
        } as unknown as Source),
      );
      await settle(4);
      expect(container.querySelector("[data-codex-hooks-inbox]")).toBeNull();
      expect(container.querySelectorAll("[data-inbox-item]")).toHaveLength(0);
    } finally {
      act(() => root.unmount());
      client.close();
    }
  });
  it("keeps the plain approval card when a hook notice and another approval are both open (ambiguous)", async () => {
    const resolved: Goat2InboxResolve[] = [];
    uninstallPort = installGoat2InboxPort({ resolve: async (body) => (resolved.push(body), { ok: true }) });
    const card = codexCard("t-both", MACHINE);
    const key = threadKey(card.id, MACHINE);
    const shortened = hostItem("t-both", { id: "pending:t-both:remote-node-desktop-win-approval", machine: MACHINE, truncated: true });
    const hooks = liveThread("t-both", "codex:7:hooks:3", "codex-hooks");
    const command = liveThread("t-both", "codex:7:42", "command");
    const { client, container, root } = await setup({
      connected: true,
      waiting: [],
      cards: { [key]: card },
      threads: {
        [key]: {
          open: [...hooks.open, ...command.open],
          items: { ...hooks.items, ...command.items },
          caughtUp: true,
        },
      },
      inbox: { loaded: true, items: [shortened], unavailable: null },
    } as unknown as Source);
    try {
      await settle();
      expect(container.querySelector("[data-codex-hooks-inbox]")).toBeNull();
      expect(container.querySelector("[data-codex-hooks-inbox-not-now]")).toBeNull();
      expect(resolved).toEqual([]);
    } finally {
      act(() => root.unmount());
      client.close();
    }
  });

  it("keeps the plain approval card for a look-alike title that the thread's requests do not confirm", async () => {
    const card = codexCard("t-spoof", MACHINE);
    const key = threadKey(card.id, MACHINE);
    const shortened = hostItem("t-spoof", { id: "pending:t-spoof:remote-node-desktop-win-approval", machine: MACHINE, truncated: true });
    // Unconfirmed: the thread's live requests hold a command approval, not a hook notice.
    const { client, container, root } = await setup({
      connected: true,
      waiting: [],
      cards: { [key]: card },
      threads: { [key]: liveThread("t-spoof", "codex:7:41", "command") },
      inbox: { loaded: true, items: [shortened], unavailable: null },
    } as unknown as Source);
    try {
      await settle();
      expect(container.querySelector("[data-codex-hooks-inbox]")).toBeNull();
      expect(container.querySelector("[data-inbox-approval-card]")).not.toBeNull();
    } finally {
      act(() => root.unmount());
      client.close();
    }
  });
});
