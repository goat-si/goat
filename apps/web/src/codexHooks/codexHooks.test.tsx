// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LogLine, ThreadCard } from "@goat2/contracts-rs";
import { ThreadComposerBannerStack } from "../composer/ThreadComposerBannerStack.tsx";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import { blankCard, FakeHost } from "../host/fakeHost.ts";
import type { FakeCodexHooksState } from "../host/fake-host/codexHooks.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { CodexHooksSection } from "../providers/CodexHooksSection.tsx";
import type { ServerProviderEntry } from "../providers/wire.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const AT = "2026-12-13T10:00:00.000Z";

let hostEl: HTMLDivElement;
let root: Root;

beforeEach(() => {
  if (typeof Range !== "undefined" && typeof Range.prototype.getBoundingClientRect !== "function") {
    Range.prototype.getBoundingClientRect = () =>
      ({
        x: 0,
        y: 0,
        width: 0,
        height: 0,
        top: 0,
        right: 0,
        bottom: 0,
        left: 0,
        toJSON: () => ({}),
      }) as DOMRect;
  }
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    } as unknown as typeof ResizeObserver;
  }
  hostEl = document.createElement("div");
  document.body.appendChild(hostEl);
  root = createRoot(hostEl);
});

afterEach(() => {
  act(() => {
    root.unmount();
  });
  hostEl.remove();
});

function makeCodexCard(patch: Partial<ThreadCard> = {}): ThreadCard {
  const base = blankCard("t-codex-hooks", "user", "Codex hook review thread", AT, {
    botId: null,
    parent: null,
    model: "gpt-6.1-terra",
    cwd: "/Users/demo/workspace/goat",
  });
  return {
    ...base,
    engine: {
      ...base.engine,
      providerInstanceId: "codex",
    },
    ...patch,
  };
}

function makeFakeClient() {
  const fake = new FakeHost(
    { epoch: "epoch-codex-hooks", threads: {}, bots: [] },
    { latency: 0, connect: "open", now: () => AT },
  );
  fake.enableCodexHooksScene();
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "codex-hooks" });
  return { fake, client };
}

async function flushMicrotasks(count = 12) {
  for (let i = 0; i < count; i += 1) {
    await act(async () => {
      await Promise.resolve();
    });
  }
}

async function waitForSelector<T extends Element = Element>(
  rootEl: ParentNode,
  selector: string,
): Promise<T> {
  return vi.waitFor(async () => {
    await flushMicrotasks(4);
    const el = rootEl.querySelector<T>(selector);
    if (!el) throw new Error(`Waiting for ${selector}`);
    return el;
  });
}

function fakeHooksState(fake: FakeHost): FakeCodexHooksState {
  return (fake as unknown as { codexHooksState: FakeCodexHooksState }).codexHooksState;
}

function codexHookLists(fake: FakeHost) {
  return fake.received.filter((f) => f.type === "codex_hooks" && f.request.op === "list");
}

function approvalNotice(seq: number): LogLine {
  return {
    v: 1,
    seq,
    at: AT,
    type: "item.completed",
    runId: "run-1",
    item: {
      id: `notice-${seq}`,
      type: "system_notice",
      message: "Codex hook (sessionStart) failed: plugin contents changed; hook approval required",
    },
  } as unknown as LogLine;
}

async function renderStack(fake: FakeHost, client: HostClient, card: ThreadCard, lines: LogLine[]) {
  await act(async () => {
    root.render(
      createElement(HostProvider, {
        value: { client, rawTransport: fake, now: () => new Date(AT), desktop: false, build: null },
        children: createElement(ThreadComposerBannerStack, {
          threadId: card.id,
          card,
          cards: { [card.id]: card },
          lines,
          runningItems: {},
          agents: [],
          isRunning: false,
          fenced: false,
          parentAwaitingUser: false,
          hasBlockingTopDrawer: false,
          composerHasContent: false,
          providerDriver: "codex",
          stoppingBackgroundWork: false,
          currentCheckoutBranch: null,
          restoringBranch: false,
          onOpenThread: vi.fn(),
          onStopBackgroundWork: vi.fn(async () => {}),
          onRestoreBranch: vi.fn(),
        }),
      }),
    );
  });
  await flushMicrotasks();
}

describe("Codex hooks approval flow (Web UI)", () => {
  it("shows banner on Codex thread and atomically approves all pending hooks on Trust all", async () => {
    const { fake, client } = makeFakeClient();
    const card = makeCodexCard();

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, rawTransport: fake, now: () => new Date(AT), desktop: false, build: null },
          children: createElement(ThreadComposerBannerStack, {
            threadId: card.id,
            card,
            cards: { [card.id]: card },
            lines: [],
            runningItems: {},
            agents: [],
            isRunning: false,
            fenced: false,
            parentAwaitingUser: false,
            hasBlockingTopDrawer: false,
            composerHasContent: false,
            providerDriver: "codex",
            stoppingBackgroundWork: false,
            currentCheckoutBranch: null,
            restoringBranch: false,
            onOpenThread: vi.fn(),
            onStopBackgroundWork: vi.fn(async () => {}),
            onRestoreBranch: vi.fn(),
          }),
        }),
      );
    });
    const trustAllBtn = await waitForSelector<HTMLButtonElement>(
      hostEl,
      "[data-codex-hooks-banner-trust-all]",
    );
    expect(trustAllBtn.textContent).toContain("Trust all (3)");
    expect(hostEl.textContent).toContain("2 from projects, 1 from config");

    await act(async () => {
      trustAllBtn.click();
    });
    await vi.waitFor(async () => {
      await flushMicrotasks(4);
      expect(hostEl.querySelector("[data-codex-hooks-banner-trust-all]")).toBeNull();
    });

    // Verify ONE atomic update frame pinning all 3 non-managed pending hooks' exact hashes.
    const updateFrames = fake.received.filter(
      (f): f is Extract<typeof f, { type: "codex_hooks" }> =>
        f.type === "codex_hooks" && f.request.op === "update",
    );
    expect(updateFrames).toHaveLength(1);
    const req = updateFrames[0]?.request;
    expect(req && req.op === "update" ? req.updates : []).toEqual([
      { hookId: "codex_hook_demo_project_pre_tool_use_01", trustedHash: "decl_proj_01/content_proj_01" },
      { hookId: "codex_hook_demo_project_stop_02", trustedHash: "decl_proj_02/content_proj_02" },
      { hookId: "codex_hook_demo_user_modified_03", trustedHash: "decl_user_03/content_user_03_v2" },
    ]);

    // Banner disappears once all pending hooks are trusted.
    expect(hostEl.querySelector("[data-codex-hooks-banner-trust-all]")).toBeNull();
  });

  it("lists a remote thread's hooks again after Codex refuses one for approval, and shows the changed hooks", async () => {
    const { fake, client } = makeFakeClient();
    const hooksState = fakeHooksState(fake);
    for (const entry of hooksState.entries) for (const hook of entry.hooks) if (!hook.isManaged) hook.trustStatus = "trusted";
    const card = makeCodexCard({ machine: { nodeId: "remote-node", name: "DESKTOP-WIN" } });
    await renderStack(fake, client, card, []);
    await flushMicrotasks();
    expect(hostEl.querySelector("[data-codex-hooks-banner-trust-all]")).toBeNull();
    const before = codexHookLists(fake).length;

    // The plugin changed while GOAT ran: Codex refuses its hooks and the thread shows the notice.
    const first = hooksState.entries[0]?.hooks[0];
    if (first) first.trustStatus = "modified";
    await renderStack(fake, client, card, [approvalNotice(1)]);
    await waitForSelector(hostEl, "[data-codex-hooks-banner-trust-all]");
    const lists = codexHookLists(fake);
    expect(lists).toHaveLength(before + 1);
    expect(lists.at(-1)).toMatchObject({ machine: card.machine, request: { op: "list", threadId: card.id, forceRefresh: true } });
  });

  it("shows a load failure with Retry when Codex refused hooks but listing them failed", async () => {
    const { fake, client } = makeFakeClient();
    // The hooks probe on that machine cannot start (a broken Codex launcher on PATH).
    const realCommand = client.command.bind(client);
    let failLists = true;
    vi.spyOn(client, "command").mockImplementation(async (cmd) => {
      if (failLists && cmd.type === "codex_hooks") {
        return { ok: false, error: { code: "unavailable", reason: "driver_unavailable", message: "Could not initialize Codex app-server.", retryable: true } } as Awaited<ReturnType<HostClient["command"]>>;
      }
      return realCommand(cmd);
    });
    const card = makeCodexCard();
    await renderStack(fake, client, card, [approvalNotice(1)]);
    const retry = await waitForSelector<HTMLButtonElement>(hostEl, "[data-codex-hooks-banner-retry]");
    expect(hostEl.textContent).toContain("Could not load Codex hooks.");
    expect(hostEl.textContent).toContain("Could not initialize Codex app-server.");
    failLists = false;
    await act(async () => retry.click());
    await waitForSelector(hostEl, "[data-codex-hooks-banner-trust-all]");
    expect(hostEl.querySelector("[data-codex-hooks-banner-retry]")).toBeNull();
  });

  it("hides banner for non-Codex or strict-MCP threads", async () => {
    const { fake, client } = makeFakeClient();
    const card = makeCodexCard();

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, rawTransport: fake, now: () => new Date(AT), desktop: false, build: null },
          children: createElement(ThreadComposerBannerStack, {
            threadId: card.id,
            card,
            cards: { [card.id]: card },
            lines: [],
            runningItems: {},
            agents: [],
            isRunning: false,
            fenced: false,
            parentAwaitingUser: false,
            hasBlockingTopDrawer: false,
            composerHasContent: false,
            providerDriver: "codex",
            hideCodexHooksBanner: true,
            stoppingBackgroundWork: false,
            currentCheckoutBranch: null,
            restoringBranch: false,
            onOpenThread: vi.fn(),
            onStopBackgroundWork: vi.fn(async () => {}),
            onRestoreBranch: vi.fn(),
          }),
        }),
      );
    });
    await flushMicrotasks();

    expect(hostEl.querySelector("[data-codex-hooks-banner-trust-all]")).toBeNull();
    const hookFrames = fake.received.filter((f) => f.type === "codex_hooks");
    expect(hookFrames).toHaveLength(0);
  });

  it("opens review modal, handles conflict refresh, and completes Allow all", async () => {
    const { fake, client } = makeFakeClient();
    const card = makeCodexCard();

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, rawTransport: fake, now: () => new Date(AT), desktop: false, build: null },
          children: createElement(ThreadComposerBannerStack, {
            threadId: card.id,
            card,
            cards: { [card.id]: card },
            lines: [],
            runningItems: {},
            agents: [],
            isRunning: false,
            fenced: false,
            parentAwaitingUser: false,
            hasBlockingTopDrawer: false,
            composerHasContent: false,
            providerDriver: "codex",
            stoppingBackgroundWork: false,
            currentCheckoutBranch: null,
            restoringBranch: false,
            onOpenThread: vi.fn(),
            onStopBackgroundWork: vi.fn(async () => {}),
            onRestoreBranch: vi.fn(),
          }),
        }),
      );
    });
    const reviewBtn = await waitForSelector<HTMLButtonElement>(
      hostEl,
      "[data-codex-hooks-banner-review]",
    );

    await act(async () => {
      reviewBtn.click();
    });

    const modal = await waitForSelector(document.body, "[data-codex-hook-review-modal]");
    expect(modal).not.toBeNull();
    const reviewRows = document.body.querySelectorAll("[data-codex-hook-review-row]");
    expect(reviewRows.length).toBe(3);
    // Security invariant: review rows show the full verbatim command even while Details is collapsed.
    expect(reviewRows[0]?.textContent).toContain("pnpm --filter @goat2/web lint:changed --staged");
    expect(reviewRows[1]?.textContent).toContain("scripts/notify-turn-complete.sh");
    expect(reviewRows[2]?.textContent).toContain("python3 ~/.codex/hooks/check_ticket_ref.py");

    // Accessibility regression: toggling a hook checkbox must preserve focus on that checkbox (never jump to Close).
    const firstRowCheckbox = reviewRows[0]?.querySelector<HTMLInputElement>("input[type='checkbox']");
    expect(firstRowCheckbox).not.toBeNull();
    act(() => {
      firstRowCheckbox!.focus();
      firstRowCheckbox!.click();
    });
    expect(document.activeElement).toBe(firstRowCheckbox);
    act(() => {
      firstRowCheckbox!.click();
    });
    expect(document.activeElement).toBe(firstRowCheckbox);

    // Force a TOCTOU conflict on the first attempt, verify alert appears and modal stays open.
    fake.setNextCodexHooksUpdateStatus("conflict");
    const allowAllBtn = await waitForSelector<HTMLButtonElement>(
      document.body,
      "[data-codex-hooks-allow-all]",
    );
    await act(async () => {
      allowAllBtn.click();
    });

    const alert = await waitForSelector(document.body, "[data-codex-hook-modal-alert]");
    expect(alert.textContent).toContain("Hooks changed on disk");

    // Second click approves the refreshed hashes and closes the modal.
    const allowAllRetry = await waitForSelector<HTMLButtonElement>(
      document.body,
      "[data-codex-hooks-allow-all]",
    );
    await act(async () => {
      allowAllRetry.click();
    });
    await vi.waitFor(async () => {
      await flushMicrotasks(4);
      expect(document.body.querySelector("[data-codex-hook-review-modal]")).toBeNull();
    });
  });

  it("renders Settings > Providers > CodexHooksSection with grouped hooks, Trust all, and enable toggle", async () => {
    const { fake, client } = makeFakeClient();
    const codexEntry: ServerProviderEntry = {
      instanceId: "codex",
      driver: "codex",
      enabled: true,
      probe: {
        installed: true,
        status: "ready",
        models: [],
        checkedAt: AT,
      },
      auth: { status: "authenticated" },
    } as unknown as ServerProviderEntry;

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, rawTransport: fake, now: () => new Date(AT), desktop: false, build: null },
          children: createElement(CodexHooksSection, { e: codexEntry }),
        }),
      );
    });
    await waitForSelector(hostEl, "[data-codex-hooks-group='projects']");
    expect(hostEl.querySelector("[data-codex-hooks-group='config']")).not.toBeNull();
    expect(hostEl.querySelector("[data-codex-hooks-group='plugins']")).not.toBeNull();

    // Managed hook toggle must stay disabled.
    const managedRow = hostEl.querySelector("[data-codex-hook-item='codex_hook_demo_managed_05']");
    const managedSwitch = managedRow?.querySelector<HTMLButtonElement>("button[role='switch']");
    expect(managedSwitch?.disabled).toBe(true);

    // Untrusted hook toggle must stay disabled until approved, and its full command stays visible without expanding Details.
    const untrustedRow = hostEl.querySelector("[data-codex-hook-item='codex_hook_demo_project_pre_tool_use_01']");
    const untrustedSwitch = untrustedRow?.querySelector<HTMLButtonElement>("button[role='switch']");
    expect(untrustedSwitch?.disabled).toBe(true);
    expect(untrustedRow?.textContent).toContain("pnpm --filter @goat2/web lint:changed --staged");

    // All-trusted plugin hooks start collapsed behind the From Plugins summary disclosure.
    const pluginsToggle = hostEl.querySelector<HTMLButtonElement>("[data-codex-hooks-plugins-toggle]");
    expect(pluginsToggle).not.toBeNull();
    expect(pluginsToggle?.getAttribute("aria-expanded")).toBe("false");
    expect(hostEl.querySelector("[data-codex-hook-item='codex_hook_demo_plugin_trusted_04']")).toBeNull();

    // Expanding reveals the unified compact list; toggling a hook keeps the list open and shows "applies from the next turn".
    await act(async () => {
      pluginsToggle?.click();
    });
    expect(pluginsToggle?.getAttribute("aria-expanded")).toBe("true");
    const pluginRow = hostEl.querySelector("[data-codex-hook-item='codex_hook_demo_plugin_trusted_04']");
    expect(pluginRow).not.toBeNull();
    const pluginSwitch = pluginRow?.querySelector<HTMLButtonElement>("button[role='switch']");
    expect(pluginSwitch?.disabled).toBe(false);
    await act(async () => {
      pluginSwitch?.click();
    });
    await vi.waitFor(async () => {
      await flushMicrotasks(4);
      expect(pluginRow?.textContent).toContain("applies from the next turn");
    });

    // Collapsing again hides the plugin hook rows cleanly.
    await act(async () => {
      pluginsToggle?.click();
    });
    expect(pluginsToggle?.getAttribute("aria-expanded")).toBe("false");
    expect(hostEl.querySelector("[data-codex-hook-item='codex_hook_demo_plugin_trusted_04']")).toBeNull();

    // Click Trust all in Settings -> approves all 3 pending hooks in one batch.
    const settingsTrustAll = await waitForSelector<HTMLButtonElement>(
      hostEl,
      "button[data-provider-action='codex-hooks-trust-all']",
    );
    expect(settingsTrustAll.textContent).toContain("Trust all (3)");
    await act(async () => {
      settingsTrustAll.click();
    });
    await vi.waitFor(async () => {
      await flushMicrotasks(4);
      expect(hostEl.querySelector("button[data-provider-action='codex-hooks-trust-all']")).toBeNull();
    });
  });

  it("never collapses untrusted plugin hooks or errored hook entries behind From Plugins summary", async () => {
    const { fake, client } = makeFakeClient();
    const hooksState = fakeHooksState(fake);
    hooksState.entries = [
      {
        cwd: "/repo",
        hooks: [
          {
            hookId: "plugin_untrusted_01",
            eventName: "sessionStart",
            handlerType: "command",
            command: "node /Users/demo/.codex/plugins/bridge/dist/hooks/session-start.mjs --strict",
            async: false,
            timeoutSec: 30,
            sourcePath: "/Users/demo/.codex/plugins/bridge/hooks.json",
            source: "plugin",
            pluginId: "bridge",
            displayOrder: 0,
            enabled: false,
            isManaged: false,
            currentHash: "u1/c1",
            trustStatus: "untrusted",
          },
          {
            hookId: "plugin_trusted_02",
            eventName: "stop",
            handlerType: "command",
            command: "node /Users/demo/.codex/plugins/handoff/dist/hooks/stop.mjs",
            async: false,
            timeoutSec: 15,
            sourcePath: "/Users/demo/.codex/plugins/handoff/hooks.json",
            source: "plugin",
            pluginId: "handoff",
            displayOrder: 1,
            enabled: true,
            isManaged: false,
            currentHash: "t2/c2",
            trustStatus: "trusted",
          },
        ],
        warnings: [],
        errors: [{ path: "/Users/demo/.codex/plugins/handoff/hooks.json", message: "script missing" }],
      },
    ];
    const codexEntry: ServerProviderEntry = {
      instanceId: "codex",
      driver: "codex",
      enabled: true,
      probe: { installed: true, status: "ready", models: [], checkedAt: AT },
      auth: { status: "authenticated" },
    } as unknown as ServerProviderEntry;

    await act(async () => {
      root.render(
        createElement(HostProvider, {
          value: { client, rawTransport: fake, now: () => new Date(AT), desktop: false, build: null },
          children: createElement(CodexHooksSection, { e: codexEntry }),
        }),
      );
    });
    const untrustedPlugin = await waitForSelector(hostEl, "[data-codex-hook-item='plugin_untrusted_01']");
    // Even though disabled and from a plugin, untrusted hook stays surfaced with verbatim command.
    expect(untrustedPlugin.textContent).toContain(
      "node /Users/demo/.codex/plugins/bridge/dist/hooks/session-start.mjs --strict",
    );
    // Errored plugin hook also stays surfaced instead of collapsing.
    expect(hostEl.querySelector("[data-codex-hook-item='plugin_trusted_02']")).not.toBeNull();
    expect(hostEl.textContent).toContain("script missing");
  });
});
