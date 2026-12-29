// @vitest-environment jsdom
import { act, type ReactElement } from "react";
import { createRoot } from "react-dom/client";
import { beforeAll, afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ModelPicker as DeferredModelPicker } from "../../providers/deferredModelPicker.ts";
import { HostClient } from "../../host/client.ts";
import { DEMO_NOW, demoWorld } from "../../host/demoWorld.ts";
import { FakeHost } from "../../host/fakeHost.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import type { MemoryDreamModelConfig, MemoryStatusDetail } from "../../host/memory.ts";
import { memoryStorage } from "../../host/outbox.ts";
import { setWebLocaleForTest } from "../../i18n/index.ts";
import { ProvidersProvider } from "../../providers/context.tsx";
import type { HostProviderPort } from "../../providers/hostProviderPort.ts";
import type { ServerProviderEntry } from "../../providers/wire.ts";
import { MemoryDreamingBar } from "./MemoryDreamingBar.tsx";
import {
  isProviderAuthorizedForDream,
  MemoryDreamProviderConsent,
  toggleProviderDreamConsent,
} from "./MemoryDreamProviderConsent.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];
const origScrollIntoView = HTMLElement.prototype.scrollIntoView;

beforeEach(() => {
  HTMLElement.prototype.scrollIntoView = vi.fn();
});

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
  HTMLElement.prototype.scrollIntoView = origScrollIntoView;
  vi.restoreAllMocks();
});

function makeProviderEntries(): ServerProviderEntry[] {
  const provider = (
    instanceId: "codex" | "claudeAgent",
    label: string,
    models: [string, string][],
  ): ServerProviderEntry => {
    const claude = instanceId === "claudeAgent";
    return {
      instanceId,
      driver: instanceId,
      label,
      enabled: true,
      isDefault: true,
      probe: {
        installed: true,
        status: "ready",
        auth: { status: "authenticated" },
        models: models.map(([slug, name]) => ({ slug, name, isCustom: false, supportsTextGeneration: true })),
        checkedAt: "2026-12-12T00:00:00Z",
      },
      capabilities: {
        supportsPlanMode: claude,
        supportsSteer: true,
        supportsLiveModelSwitch: claude,
        supportsLiveRuntimeModeSwitch: claude,
        supportsImageAttachments: true,
        supportsNativeSubagents: claude,
        supportsResume: true,
        supportsTextGeneration: true,
        supportsSessionRename: false,
        emitsTurnStarted: false,
      },
    } as unknown as ServerProviderEntry;
  };
  return [
    provider("codex", "Codex", [
      ["gpt-6-luna", "GPT-6 Luna"],
      ["gpt-6.1-terra", "GPT-6.1 Terra"],
    ]),
    provider("claudeAgent", "Claude Code", [
      ["claude-haiku-5-5", "Claude Haiku 5.5"],
      ["claude-opus-5-5", "Claude Opus 5.5"],
    ]),
  ];
}

function makePort(entries: ServerProviderEntry[]): HostProviderPort {
  return {
    subscribe: (listener: (list: ReadonlyArray<ServerProviderEntry>) => void) => {
      listener(entries);
      return () => {};
    },
    onRefused: () => () => {},
    watchState: () => () => {},
    call: vi.fn().mockResolvedValue(undefined) as unknown as HostProviderPort["call"],
  } as unknown as HostProviderPort;
}

function makeDetail(overrides: Partial<MemoryStatusDetail> = {}): MemoryStatusDetail {
  return {
    hasV2Fields: true,
    memoryRootPath: "/Users/demo/.goat2/memory",
    semantic: {
      enabled: true,
      state: "ready_warm",
      modelId: "hotchpotch/bekko-embedding-v1-a8m",
      indexedChunks: 20,
      staleFiles: 0,
      ramBytes: 64_000_000,
    },
    episodicRetention: "90d",
    dreamEnabled: true,
    dreamRequireL1Approval: true,
    dreamLeaderDevice: "home-mac",
    dreamPendingSessions: 4,
    dreamLastRunAt: "2026-12-12T07:00:00.000Z",
    dreamStage: null,
    hasGitDir: false,
    dreamModel: { mode: "auto" },
    dreamResolvedModel: "codex/gpt-6-luna",
    dreamResolvedMode: "agentic",
    dreamFallbackReason: null,
    dreamLastRunTier: "agentic",
    dreamLastRunModel: "codex/gpt-6-luna",
    dreamLastRunSummary: "3 turns · 1.4s",
    dreamRecentOutcomes: [],
    ...overrides,
  };
}

function render(element: ReactElement) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(<ProvidersProvider port={makePort(makeProviderEntries())}>{element}</ProvidersProvider>);
  });
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return container;
}

function renderBar(detail: Partial<MemoryStatusDetail> = {}, feedback: { dreamError?: string } = {}) {
  const actions = {
    onUpdateDreamModel: vi.fn<(next: MemoryDreamModelConfig) => void>(),
    onDreamNow: vi.fn(),
    onCancelDream: vi.fn(),
  };
  const props = { detail: makeDetail(detail), disabled: false, dreaming: false, dreamNotice: null, ...feedback };
  const container = render(<MemoryDreamingBar {...props} {...actions} />);
  return { container, ...actions };
}

const deterministic = { dreamResolvedMode: "deterministic", dreamResolvedModel: null } as const;

beforeAll(() => DeferredModelPicker.preload()); // The picker panel is its own chunk: loaded first, as the idle preload does.
describe("MemoryDreamingBar", () => {
  it.each([
    ["no_authorized_memory_egress_provider", { mode: "auto" }],
    ["pinned_provider_egress_not_authorized", { mode: "pinned", selection: { instanceId: "claudeAgent", model: "claude-haiku-5-5" } }],
  ] satisfies ReadonlyArray<readonly [string, MemoryDreamModelConfig]>)("explains missing provider consent (%s)", (dreamFallbackReason, dreamModel) => {
    const { container } = renderBar({ ...deterministic, dreamModel, dreamFallbackReason });
    expect(container.querySelector("[data-memory-dream-bar-status]")?.textContent)
      .toContain("Authorize a provider in Configure to use agentic dreaming");
  });

  it("renders Agentic badge, resolved Auto model, last-run telemetry, and GOAT ModelChip", () => {
    const { container, onUpdateDreamModel, onDreamNow } = renderBar();

    expect(container.querySelector("[data-memory-dream-mode-badge]")?.textContent).toContain("Agentic");
    const statusText = container.querySelector("[data-memory-dream-bar-status]")?.textContent ?? "";
    expect(statusText).toContain("Auto · codex/gpt-6-luna");
    expect(statusText).toContain("Last run: Agentic (codex/gpt-6-luna)");
    expect(statusText).toContain("3 turns · 1.4s");

    // GOAT's real ModelChip renders the live Auto-resolved model.
    const pickerWrap = container.querySelector("[data-memory-dream-model-picker]");
    expect(pickerWrap?.textContent).toContain("6 Luna");

    // Clicking Local switches cleanly to deterministic_only.
    const localBtn = container.querySelector<HTMLButtonElement>('[data-memory-dream-mode-option="deterministic_only"]');
    expect(localBtn).not.toBeNull();
    act(() => localBtn?.click());
    expect(onUpdateDreamModel).toHaveBeenCalledWith({ mode: "deterministic_only" });

    // Clicking Dream now triggers onDreamNow.
    const runBtn = container.querySelector<HTMLButtonElement>("[data-memory-dream-bar-run]");
    act(() => runBtn?.click());
    expect(onDreamNow).toHaveBeenCalledTimes(1);
  });

  it("opens GOAT ModelChip popover and persists a pinned model selection", () => {
    const { container, onUpdateDreamModel } = renderBar();

    const chipBtn = container.querySelector<HTMLButtonElement>("[data-memory-dream-model-picker] button");
    expect(chipBtn).not.toBeNull();
    act(() => chipBtn?.click());

    const terraOption = Array.from(document.querySelectorAll<HTMLButtonElement>("button")).find((btn) =>
      btn.textContent?.includes("GPT-6.1 Terra"),
    );
    expect(terraOption).toBeDefined();
    act(() => terraOption?.click());

    expect(onUpdateDreamModel).toHaveBeenCalledWith({
      mode: "pinned",
      selection: { instanceId: "codex", model: "gpt-6.1-terra" },
    });
  });

  it("displays honest localized Deterministic fallback for real Rust reason codes and allows switching back to Auto from pinned", () => {
    const { container, onUpdateDreamModel } = renderBar({
      dreamModel: { mode: "pinned", selection: { instanceId: "claudeAgent", model: "claude-opus-5-5" } },
      ...deterministic,
      dreamFallbackReason: "pinned_provider_not_ready_or_unauthenticated",
      dreamLastRunTier: null,
      dreamLastRunModel: null,
      dreamLastRunSummary: null,
    });

    expect(container.querySelector("[data-memory-dream-mode-badge]")?.textContent).toContain("Fallback");
    expect(container.querySelector("[data-memory-dream-bar]")?.getAttribute("data-memory-dream-badge-state")).toBe("fallback");
    expect(container.querySelector("[data-memory-dream-bar-status]")?.textContent).toContain("Selected provider offline");

    const autoBtn = container.querySelector<HTMLButtonElement>('[data-memory-dream-mode-option="auto"]');
    act(() => autoBtn?.click());
    expect(onUpdateDreamModel).toHaveBeenCalledWith({ mode: "auto" });

    // Also verify real Rust sandbox-missing & timeout reason codes localize cleanly (never raw snake_case).
    const { container: c2 } = renderBar({
      dreamModel: { mode: "auto" },
      ...deterministic,
      dreamFallbackReason: "no_agentic_sandbox_provider",
    });
    expect(c2.querySelector("[data-memory-dream-bar-status]")?.textContent).toContain(
      "No sandboxed provider ready",
    );

    // Deterministic-only mode shows grey Deterministic badge (not Fallback).
    const { container: c3 } = renderBar({
      dreamModel: { mode: "deterministic_only" },
      ...deterministic,
      dreamFallbackReason: "deterministic_only_configured",
    });
    expect(c3.querySelector("[data-memory-dream-mode-badge]")?.textContent).toContain("Deterministic");
    expect(c3.querySelector("[data-memory-dream-bar]")?.getAttribute("data-memory-dream-badge-state")).toBe("deterministic");
  });

  it("shows honest Fallback badge and localized reason when last run fell back even if next run resolves Agentic", () => {
    const { container } = renderBar({
      dreamModel: { mode: "pinned", selection: { instanceId: "antigravity", model: "claude-sonnet-5-5" } },
      dreamResolvedModel: "antigravity/claude-sonnet-5-5",
      dreamResolvedMode: "agentic",
      dreamLastRunTier: "deterministic",
      dreamLastRunModel: null,
      dreamFallbackReason: "policy_violation:semantic_output_schema_mismatch",
    });

    expect(container.querySelector("[data-memory-dream-bar]")?.getAttribute("data-memory-dream-badge-state")).toBe("fallback");
    expect(container.querySelector("[data-memory-dream-mode-badge]")?.textContent).toContain("Fallback");
    expect(container.querySelector("[data-memory-dream-fallback-reason]")?.textContent).toContain(
      "Blocked by safety gate (output format mismatch)",
    );
  });

  it("shows honest Failed badge and inline dreamError when last run failed", () => {
    const { container } = renderBar(
      { dreamLastRunTier: "failed", dreamFallbackReason: "agentic_session_error" },
      { dreamError: "Dreaming failed: provider exited" },
    );

    expect(container.querySelector("[data-memory-dream-bar]")?.getAttribute("data-memory-dream-badge-state")).toBe("failed");
    expect(container.querySelector("[data-memory-dream-mode-badge]")?.textContent).toContain("Failed");
    expect(container.querySelector("[data-memory-dream-bar-error]")?.textContent).toContain(
      "Dreaming failed: provider exited",
    );
  });

  it("shows active stage spinner, localized stage progress, disabled Dream now, and Cancel while dreamStage is active", () => {
    const { container, onCancelDream } = renderBar({ dreamStage: "consolidate" });

    expect(container.querySelector("[data-memory-dream-bar]")?.getAttribute("data-memory-dream-badge-state")).toBe("running");
    expect(container.querySelector(".memory-dream-spinner")).not.toBeNull();
    expect(container.querySelector("[data-memory-dream-stage]")?.textContent).toContain(
      "Consolidating with codex/gpt-6-luna",
    );
    const dreamBtn = container.querySelector<HTMLButtonElement>("[data-memory-dream-bar-run]");
    expect(dreamBtn?.disabled).toBe(true);
    const cancelBtn = container.querySelector<HTMLButtonElement>("[data-memory-dream-bar-cancel]");
    expect(cancelBtn).not.toBeNull();
    act(() => cancelBtn?.click());
    expect(onCancelDream).toHaveBeenCalledTimes(1);
  });
});

describe("MemoryDreamProviderConsent", () => {
  it("handles opt-out, wildcard !*, and legacy allowlist rules cleanly", () => {
    expect(isProviderAuthorizedForDream([], "codex")).toBe(true);
    expect(toggleProviderDreamConsent([], "codex", false)).toEqual(["!codex"]);
    expect(isProviderAuthorizedForDream(["!codex"], "codex")).toBe(false);
    expect(isProviderAuthorizedForDream(["!codex"], "claudeAgent")).toBe(true);
    expect(toggleProviderDreamConsent(["!codex"], "codex", true)).toEqual([]);

    // Legacy positive-only allowlist keeps unlisted providers OFF and writes !* when modifying
    expect(isProviderAuthorizedForDream(["codex"], "codex")).toBe(true);
    expect(isProviderAuthorizedForDream(["codex"], "claudeAgent")).toBe(false);
    expect(toggleProviderDreamConsent(["codex"], "claudeAgent", true)).toEqual(["!*", "codex", "claudeAgent"]);
    expect(toggleProviderDreamConsent(["codex"], "codex", false)).toEqual(["!*"]);

    // Wildcard !* opt-out-all requires explicit re-grant
    expect(isProviderAuthorizedForDream(["!*"], "codex")).toBe(false);
    expect(toggleProviderDreamConsent(["!*"], "codex", true)).toEqual(["!*", "codex"]);
    expect(isProviderAuthorizedForDream(["!*", "codex"], "codex")).toBe(true);
    expect(toggleProviderDreamConsent(["!*", "codex"], "codex", false)).toEqual(["!*"]);
  });

  it.each([
    { name: "Claude", id: "claudeAgent", auth: { status: "authenticated" } },
    { name: "Codex", id: "codex", auth: { status: "unknown", endpoint: "http://127.0.0.1:10100" } },
  ] satisfies ReadonlyArray<{ name: string; id: string; auth: ServerProviderEntry["probe"]["auth"] }>)(
    "defaults $name ON when connected and lets the user opt out and back in explicitly",
    async ({ name, id, auth }) => {
      const fake = new FakeHost(demoWorld(), { runStepMs: 60_000, now: () => DEMO_NOW.toISOString() });
      const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "demo" });
      cleanups.push(() => client.close());
      const updateSettings = vi.spyOn(client, "updateSettings");
      const port = makePort(makeProviderEntries().map((entry) =>
        entry.instanceId === id ? { ...entry, probe: { ...entry.probe, auth } } : entry,
      ));
      const container = render(
        <HostProvider value={{ client, rawTransport: fake, now: () => DEMO_NOW, desktop: false, build: null }}>
          <ProvidersProvider port={port}>
            <MemoryDreamProviderConsent disabled={false} />
          </ProvidersProvider>
        </HostProvider>,
      );
      const providerSwitch = () =>
        container.querySelector<HTMLButtonElement>(`button[role="switch"][aria-label*="${name}"]`);
      await act(async () => { await vi.waitFor(() => expect(client.getSnapshot().connection).toBe("open")); });
      expect(providerSwitch()?.getAttribute("aria-checked")).toBe("true");
      expect(updateSettings).not.toHaveBeenCalled();

      // Opt out
      await act(async () => { providerSwitch()?.click(); });
      expect(updateSettings).toHaveBeenNthCalledWith(1, { memoryDreamAuthorizedProviders: [`!${id}`] });
      expect(providerSwitch()?.getAttribute("aria-checked")).toBe("false");
      // Raw !token must never render verbatim as a provider row label
      expect(container.textContent).not.toContain(`!${id}`);

      // Opt back in
      await act(async () => { providerSwitch()?.click(); });
      expect(updateSettings).toHaveBeenNthCalledWith(2, { memoryDreamAuthorizedProviders: [] });
      expect(updateSettings).toHaveBeenCalledTimes(2);
      expect(providerSwitch()?.getAttribute("aria-checked")).toBe("true");
    },
  );
});
