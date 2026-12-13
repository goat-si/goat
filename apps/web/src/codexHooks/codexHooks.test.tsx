// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { ThreadComposerBannerStack } from "../composer/ThreadComposerBannerStack.tsx";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import { blankCard, FakeHost } from "../host/fakeHost.ts";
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
    expect(document.body.querySelectorAll("[data-codex-hook-review-row]").length).toBe(3);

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

    // Untrusted hook toggle must stay disabled until approved.
    const untrustedRow = hostEl.querySelector("[data-codex-hook-item='codex_hook_demo_project_pre_tool_use_01']");
    const untrustedSwitch = untrustedRow?.querySelector<HTMLButtonElement>("button[role='switch']");
    expect(untrustedSwitch?.disabled).toBe(true);

    // Trusted plugin hook toggle works and shows "Applies from next turn" when turned off.
    const pluginRow = hostEl.querySelector("[data-codex-hook-item='codex_hook_demo_plugin_trusted_04']");
    const pluginSwitch = pluginRow?.querySelector<HTMLButtonElement>("button[role='switch']");
    expect(pluginSwitch?.disabled).toBe(false);
    await act(async () => {
      pluginSwitch?.click();
    });
    await vi.waitFor(async () => {
      await flushMicrotasks(4);
      expect(pluginRow?.textContent).toContain("applies from the next turn");
    });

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
});
