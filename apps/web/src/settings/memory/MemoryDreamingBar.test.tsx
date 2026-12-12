// @vitest-environment jsdom
import { act, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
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
import { MemoryDreamProviderConsent } from "./MemoryDreamProviderConsent.tsx";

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
  return [
    {
      instanceId: "codex",
      driver: "codex",
      label: "Codex",
      enabled: true,
      isDefault: true,
      probe: {
        installed: true,
        status: "ready",
        auth: { status: "authenticated" },
        models: [
          { slug: "gpt-6-luna", name: "GPT-6 Luna", isCustom: false, supportsTextGeneration: true },
          { slug: "gpt-6.1-terra", name: "GPT-6.1 Terra", isCustom: false, supportsTextGeneration: true },
        ],
        checkedAt: "2026-12-12T00:00:00Z",
      },
      capabilities: {
        supportsPlanMode: false,
        supportsSteer: true,
        supportsLiveModelSwitch: false,
        supportsLiveRuntimeModeSwitch: false,
        supportsImageAttachments: true,
        supportsNativeSubagents: false,
        supportsResume: true,
        supportsTextGeneration: true,
        supportsSessionRename: false,
        emitsTurnStarted: false,
      },
    } as unknown as ServerProviderEntry,
    {
      instanceId: "claudeAgent",
      driver: "claudeAgent",
      label: "Claude Code",
      enabled: true,
      isDefault: true,
      probe: {
        installed: true,
        status: "ready",
        auth: { status: "authenticated" },
        models: [
          { slug: "claude-haiku-5-5", name: "Claude Haiku 5.5", isCustom: false, supportsTextGeneration: true },
          { slug: "claude-opus-5-5", name: "Claude Opus 5.5", isCustom: false, supportsTextGeneration: true },
        ],
        checkedAt: "2026-12-12T00:00:00Z",
      },
      capabilities: {
        supportsPlanMode: true,
        supportsSteer: true,
        supportsLiveModelSwitch: true,
        supportsLiveRuntimeModeSwitch: true,
        supportsImageAttachments: true,
        supportsNativeSubagents: true,
        supportsResume: true,
        supportsTextGeneration: true,
        supportsSessionRename: false,
        emitsTurnStarted: false,
      },
    } as unknown as ServerProviderEntry,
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
    ...overrides,
  };
}

function render(element: ReactElement): { readonly container: HTMLDivElement; readonly root: Root } {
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
  return { container, root };
}

describe("MemoryDreamingBar", () => {
  it.each([
    ["no_authorized_memory_egress_provider", { mode: "auto" }],
    ["pinned_provider_egress_not_authorized", { mode: "pinned", selection: { instanceId: "claudeAgent", model: "claude-haiku-5-5" } }],
  ] satisfies ReadonlyArray<readonly [string, MemoryDreamModelConfig]>)("explains missing provider consent (%s)", (dreamFallbackReason, dreamModel) => {
    const { container } = render(
      <MemoryDreamingBar
        detail={{ ...makeDetail(), dreamModel, dreamResolvedMode: "deterministic", dreamResolvedModel: null, dreamFallbackReason }}
        disabled={false}
        dreaming={false}
        dreamNotice={null}
        onUpdateDreamModel={vi.fn()}
        onDreamNow={vi.fn()}
        onCancelDream={vi.fn()}
      />,
    );
    expect(container.querySelector("[data-memory-dream-bar-status]")?.textContent)
      .toContain("Authorize a provider in Configure to use agentic dreaming");
  });

  it("renders Agentic badge, resolved Auto model, last-run telemetry, and GOAT ModelChip", () => {
    const onUpdateDreamModel = vi.fn<(next: MemoryDreamModelConfig) => void>();
    const onDreamNow = vi.fn();
    const { container } = render(
      <MemoryDreamingBar
        detail={makeDetail()}
        disabled={false}
        dreaming={false}
        dreamNotice={null}
        onUpdateDreamModel={onUpdateDreamModel}
        onDreamNow={onDreamNow}
        onCancelDream={vi.fn()}
      />,
    );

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
    const onUpdateDreamModel = vi.fn<(next: MemoryDreamModelConfig) => void>();
    const { container } = render(
      <MemoryDreamingBar
        detail={makeDetail()}
        disabled={false}
        dreaming={false}
        dreamNotice={null}
        onUpdateDreamModel={onUpdateDreamModel}
        onDreamNow={vi.fn()}
        onCancelDream={vi.fn()}
      />,
    );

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
    const onUpdateDreamModel = vi.fn<(next: MemoryDreamModelConfig) => void>();
    const { container } = render(
      <MemoryDreamingBar
        detail={makeDetail({
          dreamModel: { mode: "pinned", selection: { instanceId: "claudeAgent", model: "claude-opus-5-5" } },
          dreamResolvedModel: null,
          dreamResolvedMode: "deterministic",
          dreamFallbackReason: "pinned_provider_not_ready_or_unauthenticated",
          dreamLastRunTier: null,
          dreamLastRunModel: null,
          dreamLastRunSummary: null,
        })}
        disabled={false}
        dreaming={false}
        dreamNotice={null}
        onUpdateDreamModel={onUpdateDreamModel}
        onDreamNow={vi.fn()}
        onCancelDream={vi.fn()}
      />,
    );

    expect(container.querySelector("[data-memory-dream-mode-badge]")?.textContent).toContain("Deterministic");
    expect(container.querySelector("[data-memory-dream-bar-status]")?.textContent).toContain("Selected provider offline");

    const autoBtn = container.querySelector<HTMLButtonElement>('[data-memory-dream-mode-option="auto"]');
    act(() => autoBtn?.click());
    expect(onUpdateDreamModel).toHaveBeenCalledWith({ mode: "auto" });

    // Also verify real Rust sandbox-missing & timeout reason codes localize cleanly (never raw snake_case).
    const { container: c2 } = render(
      <MemoryDreamingBar
        detail={makeDetail({
          dreamModel: { mode: "auto" },
          dreamResolvedModel: null,
          dreamResolvedMode: "deterministic",
          dreamFallbackReason: "no_agentic_sandbox_provider",
        })}
        disabled={false}
        dreaming={false}
        dreamNotice={null}
        onUpdateDreamModel={vi.fn()}
        onDreamNow={vi.fn()}
        onCancelDream={vi.fn()}
      />,
    );
    expect(c2.querySelector("[data-memory-dream-bar-status]")?.textContent).toContain(
      "No sandboxed provider ready",
    );
  });
});

describe("MemoryDreamProviderConsent", () => {
  it.each([
    { name: "Claude", id: "claudeAgent", auth: { status: "authenticated" } },
    { name: "Codex", id: "codex", auth: { status: "unknown", endpoint: "http://127.0.0.1:10100" } },
  ] satisfies ReadonlyArray<{ name: string; id: string; auth: ServerProviderEntry["probe"]["auth"] }>)(
    "grants and revokes $name access only on explicit action",
    async ({ name, id, auth }) => {
      const fake = new FakeHost(demoWorld(), { runStepMs: 60_000, now: () => DEMO_NOW.toISOString() });
      const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "demo" });
      cleanups.push(() => client.close());
      const updateSettings = vi.spyOn(client, "updateSettings");
      const port = makePort(makeProviderEntries().map((entry) =>
        entry.instanceId === id ? { ...entry, probe: { ...entry.probe, auth } } : entry,
      ));
      const { container } = render(
        <HostProvider value={{ client, rawTransport: fake, now: () => DEMO_NOW, desktop: false, build: null }}>
          <ProvidersProvider port={port}>
            <MemoryDreamProviderConsent disabled={false} />
          </ProvidersProvider>
        </HostProvider>,
      );
      const providerSwitch = () =>
        container.querySelector<HTMLButtonElement>(`button[role="switch"][aria-label*="${name}"]`);
      await act(async () => { await vi.waitFor(() => expect(client.getSnapshot().connection).toBe("open")); });
      expect(providerSwitch()?.getAttribute("aria-checked")).toBe("false");
      expect(updateSettings).not.toHaveBeenCalled();

      await act(async () => { providerSwitch()?.click(); });
      expect(updateSettings).toHaveBeenNthCalledWith(1, { memoryDreamAuthorizedProviders: [id] });
      expect(providerSwitch()?.getAttribute("aria-checked")).toBe("true");

      await act(async () => { providerSwitch()?.click(); });
      expect(updateSettings).toHaveBeenNthCalledWith(2, { memoryDreamAuthorizedProviders: [] });
      expect(updateSettings).toHaveBeenCalledTimes(2);
      expect(providerSwitch()?.getAttribute("aria-checked")).toBe("false");
    },
  );
});
