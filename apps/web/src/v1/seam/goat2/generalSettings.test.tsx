// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { RegistryContext } from "@effect/atom-react";
import { DEFAULT_CLIENT_SETTINGS, DEFAULT_SNOOZE_PRESETS } from "@goat/contracts";
import type { HostSettings } from "@goat2/contracts-rs";
import { HostClient } from "../../../host/client.ts";
import { demoWorld } from "../../../host/demoWorld.ts";
import { FakeHost } from "../../../host/fakeHost.ts";
import { HostProvider } from "../../../host/HostProvider.tsx";
import { setWebLocaleForTest } from "../../../i18n/index.ts";
import { demoProviderEntries } from "../../../host/fakeProviders.ts";
import { memoryStorage } from "../../../host/outbox.ts";
import { ProvidersProvider } from "../../../providers/context.tsx";
import { __resetFavoritesCacheForTests, favoriteKey } from "../../../providers/favorites.ts";
import type { HostProviderPort } from "../../../providers/hostProviderPort.ts";
import { ModelChip } from "../../../providers/ModelChip.tsx";
import type { ConnectionState, Transport } from "../../../host/transport.ts";
import type { ClientFrame, CommandResult, HostFrame } from "../../../host/wire.ts";
import { toastManager } from "../../components/ui/toast";
import { appAtomRegistry } from "../../rpc/atomRegistry";
import { __setClientSettingsForTests, getClientSettings } from "../hooks/useSettings";
import {
  DEFAULT_HOST_SETTINGS,
  DEFAULT_TEXT_GENERATION_MODEL_SELECTION,
  THREAD_TITLE_INSTRUCTIONS_MAX_UTF16,
  modelSelectionsEqual,
  normalizeTextGenerationSelection,
  saveHostGeneralSettings,
  useHostGeneralSettings,
  validateThreadTitleInstructions,
  type HostGeneralSettingsState,
} from "./generalSettingsHost";
import {
  DEFAULT_GENERAL_SNOOZE_SETTINGS,
  connectSnoozeSettings,
  __setHostSnoozeSettingsForTests,
  getSnoozeSettingsStore,
  narrowHostSnoozePresets,
  __resetSnoozeSettingsCacheForTests,
  __liveSnoozeHostForTests,
  formatSnoozePresetLabel,
  getSnoozeSettings,
  nextSnoozePresetCandidate,
  snoozePresetsChanged,
  sortSnoozeRows,
  splitMinutes,
  updateSnoozeSettings,
  withSnoozeWhen,
} from "./generalSnoozePrefs";
import { __resetNewThreadDraftForTests, chooseNewThreadEnvMode, readNewThreadDraft, setNewWorktreesStartFromOrigin } from "./newThreadDraft";
import { GeneralSettingsScreen } from "./GeneralSettingsScreen";
import { V1I18n } from "./i18n";
import { setGoat2Location } from "../npm/tanstack-react-router";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
let disposeClientSettings: Disposable | null = null;

beforeEach(() => {
  localStorage.clear();
  __resetFavoritesCacheForTests();
  __resetSnoozeSettingsCacheForTests();
    __liveSnoozeHostForTests();
  disposeClientSettings = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS });
  setGoat2Location({ pathname: "/settings/general", hash: "", search: {}, state: {} });
  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      writable: true,
      value: () => ({
        matches: false,
        media: "",
        onchange: null,
        addListener: () => {},
        removeListener: () => {},
        addEventListener: () => {},
        removeEventListener: () => {},
        dispatchEvent: () => false,
      }),
    });
  }
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
  }
});

afterEach(() => {
  vi.restoreAllMocks();
  cleanup?.();
  cleanup = null;
  setWebLocaleForTest(null);
  disposeClientSettings?.[Symbol.dispose]();
  disposeClientSettings = null;
  localStorage.clear();
  __resetFavoritesCacheForTests();
  __resetSnoozeSettingsCacheForTests();
    __liveSnoozeHostForTests();
  document.body.innerHTML = "";
});

async function flushMacrotasks(ms = 15) {
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, ms));
  });
}

async function createConnectedHost() {
  const fake = new FakeHost(demoWorld(), { connect: "open", now: () => "2026-11-30T09:00:00.000Z" });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "general-settings" });
  await new Promise((resolve) => setTimeout(resolve, 10));
  return { fake, client };
}

/** Deterministic controllable transport for testing exact loading, disconnect, refusal, and overlapping-save timing. */
class ManualTransport implements Transport {
  state: ConnectionState;
  readonly sent: ClientFrame[] = [];
  private stateCbs = new Set<(s: ConnectionState) => void>();
  private frameCbs = new Set<(f: HostFrame) => void>();

  constructor(initial: ConnectionState = "open") {
    this.state = initial;
  }
  send(frame: ClientFrame) {
    this.sent.push(frame);
  }
  onState(cb: (s: ConnectionState) => void) {
    this.stateCbs.add(cb);
    return () => {
      this.stateCbs.delete(cb);
    };
  }
  onFrame(cb: (f: HostFrame) => void) {
    this.frameCbs.add(cb);
    return () => {
      this.frameCbs.delete(cb);
    };
  }
  close() {
    this.setState("closed");
  }
  setState(next: ConnectionState) {
    this.state = next;
    for (const cb of [...this.stateCbs]) cb(next);
  }
  emit(frame: HostFrame) {
    for (const cb of [...this.frameCbs]) cb(frame);
  }
  lastSettingsSubId(): string | undefined {
    return [...this.sent]
      .reverse()
      .find((f): f is Extract<ClientFrame, { type: "subscribe_settings" }> => f.type === "subscribe_settings")
      ?.subId;
  }
}

function mountScreen(client: HostClient | null) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const inner = createElement(
    V1I18n,
    null,
    createElement(
      RegistryContext.Provider,
      { value: appAtomRegistry },
      createElement(GeneralSettingsScreen),
    ),
  );
  const tree = client
    ? createElement(HostProvider, {
        value: { client, now: () => new Date("2026-11-30T09:00:00.000Z"), desktop: true, build: null },
        children: inner,
      })
    : inner;
  act(() => root.render(tree));
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  return container;
}

function mountHostHook(client: HostClient | null) {
  let latest!: HostGeneralSettingsState;
  function Probe() {
    latest = useHostGeneralSettings();
    return null;
  }
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const node = createElement(Probe);
  const tree = client
    ? createElement(HostProvider, {
        value: { client, now: () => new Date("2026-11-30T09:00:00.000Z"), desktop: true, build: null },
        children: node,
      })
    : node;
  act(() => root.render(tree));
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  return { get: () => latest };
}

describe("generalSettingsHost pure helpers and wire integration", () => {
  it("trims and enforces the 4096 UTF-16 unit limit for threadTitleInstructions", () => {
    expect(validateThreadTitleInstructions("  Lead with subsystem  ")).toEqual({
      ok: true,
      value: "Lead with subsystem",
    });
    expect(
      validateThreadTitleInstructions(" ".repeat(10) + "a".repeat(THREAD_TITLE_INSTRUCTIONS_MAX_UTF16) + "  "),
    ).toEqual({
      ok: true,
      value: "a".repeat(THREAD_TITLE_INSTRUCTIONS_MAX_UTF16),
    });
    expect(validateThreadTitleInstructions("a".repeat(THREAD_TITLE_INSTRUCTIONS_MAX_UTF16 + 1)).ok).toBe(false);
    // Surrogate pairs count as 2 UTF-16 units each (matching Rust encode_utf16().count()).
    expect(validateThreadTitleInstructions("😀".repeat(2048)).ok).toBe(true);
    expect(validateThreadTitleInstructions("😀".repeat(2049)).ok).toBe(false);
  });

  it("compares and normalizes textGenerationModelSelection accurately", () => {
    expect(
      modelSelectionsEqual(DEFAULT_TEXT_GENERATION_MODEL_SELECTION, {
        instanceId: "codex",
        model: "gpt-6-luna",
        options: [{ id: "reasoningEffort", value: "low" }],
      }),
    ).toBe(true);
    expect(
      modelSelectionsEqual(
        { instanceId: "claudeAgent", model: "claude-haiku-4-5" },
        { instanceId: "claudeAgent", model: "claude-haiku-4-5", options: null },
      ),
    ).toBe(true);
    expect(
      modelSelectionsEqual(
        {
          instanceId: "codex",
          model: "gpt-6-luna",
          options: [
            { id: "a", value: "1" },
            { id: "b", value: "2" },
          ],
        },
        {
          instanceId: "codex",
          model: "gpt-6-luna",
          options: [
            { id: "b", value: "2" },
            { id: "a", value: "1" },
          ],
        },
      ),
    ).toBe(true);
    expect(
      normalizeTextGenerationSelection({ instanceId: "codex", model: "gpt-6-luna" }),
    ).toEqual(DEFAULT_TEXT_GENERATION_MODEL_SELECTION);
    expect(
      normalizeTextGenerationSelection({ instanceId: "claudeAgent", model: "claude-haiku-4-5" }),
    ).toEqual({ instanceId: "claudeAgent", model: "claude-haiku-4-5" });
  });

  it("persists all 3 HostSettings fields via update_settings over FakeHost and rejects over-limit instructions locally", async () => {
    const { fake, client } = await createConnectedHost();
    const seen: Array<HostSettings | null> = [];
    const stop = client.watchSettings((s) => seen.push(s));

    const r1 = await saveHostGeneralSettings(client, { newWorktreesStartFromOrigin: false });
    expect(r1).toEqual({ ok: true });
    expect(seen.at(-1)?.newWorktreesStartFromOrigin).toBe(false);

    const r2 = await saveHostGeneralSettings(client, {
      textGenerationModelSelection: { instanceId: "claudeAgent", model: "claude-haiku-4-5" },
    });
    expect(r2).toEqual({ ok: true });
    expect(seen.at(-1)?.textGenerationModelSelection).toEqual({
      instanceId: "claudeAgent",
      model: "claude-haiku-4-5",
    });

    const r3 = await saveHostGeneralSettings(client, {
      threadTitleInstructions: "  Keep it crisp.  ",
    });
    expect(r3).toEqual({ ok: true });
    expect(seen.at(-1)?.threadTitleInstructions).toBe("Keep it crisp.");

    const beforeInvalidCount = fake.received.filter((f) => f.type === "update_settings").length;
    const r4 = await saveHostGeneralSettings(client, {
      threadTitleInstructions: "x".repeat(THREAD_TITLE_INSTRUCTIONS_MAX_UTF16 + 1),
    });
    expect(r4.ok).toBe(false);
    expect(fake.received.filter((f) => f.type === "update_settings").length).toBe(beforeInvalidCount);

    stop();
    client.close();
  });

  it("reports an error when the host is disconnected", async () => {
    const { client } = await createConnectedHost();
    client.close();
    const outcome = await saveHostGeneralSettings(client, { newWorktreesStartFromOrigin: false });
    expect(outcome.ok).toBe(false);
  });

  it("P1-1: tracks loading (including with an existing watcher), live, disconnect, and post-live refusal cleanly", async () => {
    const transport = new ManualTransport("open");
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });

    // Simulate notificationPrefs already subscribed before GeneralSettingsScreen mounts:
    // watchSettings will call our hook's callback synchronously with null while connection === "open".
    const stopOtherWatcher = client.watchSettings(() => {});
    const subId1 = transport.lastSettingsSubId()!;
    expect(subId1).toBeTruthy();

    const hook = mountHostHook(client);
    // Must stay "loading" (NOT falsely flash "unavailable") until the first settings frame arrives.
    expect(hook.get().status).toBe("loading");

    // First settings frame arrives -> flips to "live".
    act(() => {
      transport.emit({
        type: "settings",
        subId: subId1,
        settings: { ...DEFAULT_HOST_SETTINGS, newWorktreesStartFromOrigin: false },
      });
    });
    expect(hook.get().status).toBe("live");
    expect(hook.get().settings.newWorktreesStartFromOrigin).toBe(false);

    // Connection drops -> HostClient notifies subscribers on the next animation frame -> flips to "unavailable".
    act(() => {
      transport.setState("closed");
    });
    await flushMacrotasks(30);
    expect(hook.get().status).toBe("unavailable");

    // Connection reopens -> resubscribes; host explicitly refuses subscribe_settings -> stays "unavailable" even after previously being live!
    act(() => {
      transport.setState("open");
    });
    await flushMacrotasks(30);
    const subId2 = transport.lastSettingsSubId()!;
    expect(subId2).not.toBe(subId1);
    act(() => {
      transport.emit({
        type: "error",
        subId: subId2,
        code: "not_available",
        message: "settings feed unavailable",
      });
    });
    expect(hook.get().status).toBe("unavailable");

    stopOtherWatcher();
    client.close();
  });

  it("P1-1 edge 1: cold connecting -> open with immediate pre-rAF refusal stays unavailable (never trapped in loading)", async () => {
    const transport = new ManualTransport("connecting");
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const hook = mountHostHook(client);
    expect(hook.get().status).toBe("loading");

    // Socket opens and host refuses synchronously (<1ms), BEFORE rAF delivers client.subscribe notifications.
    act(() => {
      transport.setState("open");
      const subId = transport.lastSettingsSubId()!;
      expect(subId).toBeTruthy();
      transport.emit({
        type: "error",
        subId,
        code: "not_available",
        message: "settings disabled",
      });
    });
    expect(hook.get().status).toBe("unavailable");

    // After rAF fires client.subscribe(syncStatus), status MUST remain "unavailable" (never reset to "loading").
    await flushMacrotasks(30);
    expect(hook.get().status).toBe("unavailable");

    client.close();
  });

  it("P1-1 edge 2: reconnect closed -> open with immediate pre-rAF refusal stays unavailable", async () => {
    const transport = new ManualTransport("open");
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const hook = mountHostHook(client);

    act(() => {
      transport.emit({
        type: "settings",
        subId: transport.lastSettingsSubId()!,
        settings: DEFAULT_HOST_SETTINGS,
      });
    });
    expect(hook.get().status).toBe("live");

    act(() => {
      transport.setState("closed");
    });
    await flushMacrotasks(30);
    expect(hook.get().status).toBe("unavailable");

    // Reopen and immediately refuse BEFORE rAF runs.
    act(() => {
      transport.setState("open");
      const subId = transport.lastSettingsSubId()!;
      transport.emit({
        type: "error",
        subId,
        code: "not_available",
        message: "refused after reconnect",
      });
    });
    expect(hook.get().status).toBe("unavailable");

    await flushMacrotasks(30);
    expect(hook.get().status).toBe("unavailable");

    client.close();
  });

  it("P1-1 edge 3: reconnect live -> closed -> open transitions through loading (disabled) until fresh settings frame arrives", async () => {
    const transport = new ManualTransport("open");
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const container = mountScreen(client);

    act(() => {
      transport.emit({
        type: "settings",
        subId: transport.lastSettingsSubId()!,
        settings: DEFAULT_HOST_SETTINGS,
      });
    });
    expect(
      container.querySelector<HTMLTextAreaElement>('textarea[aria-label="Thread title instructions"]')?.disabled,
    ).toBe(false);

    // Disconnect -> unavailable & disabled
    act(() => {
      transport.setState("closed");
    });
    await flushMacrotasks(30);
    expect(
      container.querySelector<HTMLTextAreaElement>('textarea[aria-label="Thread title instructions"]')?.disabled,
    ).toBe(true);
    expect(container.textContent).toContain("Host settings are not available on this connection.");

    // Reopen without emitting fresh settings yet -> MUST be "loading" (controls still disabled, NOT stale "live"!)
    act(() => {
      transport.setState("open");
    });
    await flushMacrotasks(30);
    expect(
      container.querySelector<HTMLTextAreaElement>('textarea[aria-label="Thread title instructions"]')?.disabled,
    ).toBe(true);
    expect(container.textContent).toContain("Loading host settings…");

    // Fresh settings frame arrives -> becomes live & enabled
    act(() => {
      transport.emit({
        type: "settings",
        subId: transport.lastSettingsSubId()!,
        settings: { ...DEFAULT_HOST_SETTINGS, threadTitleInstructions: "Fresh rule" },
      });
    });
    const textarea = container.querySelector<HTMLTextAreaElement>(
      'textarea[aria-label="Thread title instructions"]',
    )!;
    expect(textarea.disabled).toBe(false);
    expect(textarea.value).toBe("Fresh rule");

    client.close();
  }, 15_000);

  it("P1-1 edge 4: cached lastSettings mounts live when open, but unavailable -> loading -> live when mounted closed", async () => {
    const transport = new ManualTransport("open");
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    // Keep another watcher subscribed (like notificationPrefs) so client.lastSettings stays populated across mounts.
    const stopOther = client.watchSettings(() => {});
    act(() => {
      transport.emit({
        type: "settings",
        subId: transport.lastSettingsSubId()!,
        settings: { ...DEFAULT_HOST_SETTINGS, newWorktreesStartFromOrigin: false },
      });
    });

    // 1. Mount while connection === "open" with cached lastSettings -> immediately "live".
    const openHook = mountHostHook(client);
    expect(openHook.get().status).toBe("live");
    expect(openHook.get().settings.newWorktreesStartFromOrigin).toBe(false);
    cleanup?.();
    cleanup = null;

    // 2. Disconnect, then mount while connection === "closed" (client still holds cached lastSettings).
    act(() => {
      transport.setState("closed");
    });
    await flushMacrotasks(30);

    const closedHook = mountHostHook(client);
    expect(closedHook.get().status).toBe("unavailable");

    // Reopen -> MUST transition to "loading" (NOT jump straight to "live" using the stale cached replay).
    act(() => {
      transport.setState("open");
    });
    await flushMacrotasks(30);
    expect(closedHook.get().status).toBe("loading");

    // Fresh settings frame arrives -> transitions to "live" with fresh value.
    act(() => {
      transport.emit({
        type: "settings",
        subId: transport.lastSettingsSubId()!,
        settings: { ...DEFAULT_HOST_SETTINGS, newWorktreesStartFromOrigin: true },
      });
    });
    expect(closedHook.get().status).toBe("live");
    expect(closedHook.get().settings.newWorktreesStartFromOrigin).toBe(true);

    stopOther();
    client.close();
  });

  it("P1-1 + P3: overlapping saves keep latest request authoritative and fresh host frames clear stale errors", async () => {
    const transport = new ManualTransport("open");
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const hook = mountHostHook(client);
    const subId = transport.lastSettingsSubId()!;

    act(() => {
      transport.emit({ type: "settings", subId, settings: DEFAULT_HOST_SETTINGS });
    });
    expect(hook.get().status).toBe("live");

    // Start save #1 (will resolve slowly with older value) and save #2 (supersedes #1).
    let p1!: Promise<unknown>;
    let p2!: Promise<unknown>;
    act(() => {
      p1 = hook.get().save("threadTitleInstructions", { threadTitleInstructions: "First" });
      p2 = hook.get().save("threadTitleInstructions", { threadTitleInstructions: "Second" });
    });
    const updateFrames = transport.sent.filter(
      (f): f is Extract<ClientFrame, { type: "update_settings" }> => f.type === "update_settings",
    );
    expect(updateFrames).toHaveLength(2);
    const [req1, req2] = updateFrames;

    // Resolve #1 FIRST: because #2 is still in flight, saving MUST remain true and "First" must NOT overwrite!
    await act(async () => {
      transport.emit({ type: "command_result", reqId: req1!.reqId, ok: true, value: {} } as CommandResult);
      await p1;
    });
    expect(hook.get().saving.threadTitleInstructions).toBe(true);
    expect(hook.get().settings.threadTitleInstructions).toBe("");

    // Resolve #2 with an error -> saving becomes false and error is set.
    await act(async () => {
      transport.emit({
        type: "command_result",
        reqId: req2!.reqId,
        ok: false,
        error: { code: "internal", reason: "internal", message: "save failed", retryable: true },
      } as CommandResult);
      await p2;
    });
    expect(hook.get().saving.threadTitleInstructions).toBe(false);
    expect(hook.get().errors.threadTitleInstructions).toBe("save failed");

    // A fresh host settings frame clears stale errors (P3).
    act(() => {
      transport.emit({
        type: "settings",
        subId,
        settings: { ...DEFAULT_HOST_SETTINGS, threadTitleInstructions: "From host" },
      });
    });
    expect(hook.get().errors.threadTitleInstructions).toBeUndefined();
    expect(hook.get().settings.threadTitleInstructions).toBe("From host");

    client.close();
  });
});

describe("generalSnoozePrefs persistence and preset helpers", () => {
  it("lets older settings frames reach the new-thread draft when snooze fields are absent", () => {
    __resetNewThreadDraftForTests();
    const transport = new ManualTransport("open");
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const stopSnooze = connectSnoozeSettings(client);
    const stopDraft = client.watchSettings((settings) => setNewWorktreesStartFromOrigin(settings?.newWorktreesStartFromOrigin));
    const subId = transport.lastSettingsSubId()!;
    const emit = (value?: boolean) => transport.emit({ type: "settings", subId, settings: { goatBotAlerts: "needs_you", ...(value === undefined ? {} : { newWorktreesStartFromOrigin: value }) } as HostSettings });
    try {
      emit(false);
      expect(getSnoozeSettings()).toEqual(DEFAULT_GENERAL_SNOOZE_SETTINGS);
      chooseNewThreadEnvMode("worktree");
      expect(readNewThreadDraft().workspace.startFromOrigin).toBe(false);
      emit(true);
      expect(readNewThreadDraft().workspace.startFromOrigin).toBe(false);
      chooseNewThreadEnvMode("local");
      emit(undefined);
      chooseNewThreadEnvMode("worktree");
      expect(readNewThreadDraft().workspace.startFromOrigin).toBe(true);
      chooseNewThreadEnvMode("local");
      transport.emit({ type: "settings", subId, settings: { ...DEFAULT_HOST_SETTINGS, newWorktreesStartFromOrigin: false, snoozePresets: [{ kind: "after", minutes: 30 }], snoozeLimitedThreads: true, autoResumeLimitedThreads: true } });
      expect(getSnoozeSettings()).toEqual({ snoozePresets: [{ kind: "after", minutes: 30 }], snoozeLimitedThreads: true, autoResumeLimitedThreads: true });
      chooseNewThreadEnvMode("worktree");
      expect(readNewThreadDraft().workspace.startFromOrigin).toBe(false);
    } finally {
      stopDraft(); stopSnooze(); client.close(); __resetNewThreadDraftForTests();
    }
  });
  it("saves only the changed fields on the host, shows them at once, and rejects invalid preset lists", async () => {
    const command = vi.fn(async () => ({ ok: true }) as never);
    __liveSnoozeHostForTests(command);
    expect(getSnoozeSettings()).toEqual(DEFAULT_GENERAL_SNOOZE_SETTINGS);
    const nextPresets = [{ kind: "after" as const, minutes: 45 }];
    expect(updateSnoozeSettings({ snoozePresets: nextPresets, autoResumeLimitedThreads: true })).toBe(true);
    expect(command).toHaveBeenCalledWith({ type: "update_settings", snoozePresets: nextPresets, autoResumeLimitedThreads: true });
    expect(getSnoozeSettings()).toEqual({ snoozePresets: nextPresets, autoResumeLimitedThreads: true, snoozeLimitedThreads: false });
    // Rejects invalid minutes (0) without sending.
    expect(updateSnoozeSettings({ snoozePresets: [{ kind: "after", minutes: 0 }] })).toBe(false);
    expect(command).toHaveBeenCalledTimes(1);
    expect(getSnoozeSettings().snoozePresets).toEqual(nextPresets);
  });

  it("a refused save puts the host's value back and reports the host's message; nothing is sent while the host is not live", async () => {
    const refused = vi.fn();
    __liveSnoozeHostForTests(async () => ({ ok: false, error: { code: "invalid_request", message: "denied" } }) as never);
    const before = getSnoozeSettings();
    expect(updateSnoozeSettings({ snoozeLimitedThreads: true }, refused)).toBe(true);
    expect(getSnoozeSettings().snoozeLimitedThreads).toBe(true);
    await Promise.resolve();
    await Promise.resolve();
    expect(getSnoozeSettings()).toEqual(before);
    expect(refused).toHaveBeenCalledWith("denied");
    __resetSnoozeSettingsCacheForTests();
    expect(getSnoozeSettingsStore().status).toBe("loading");
    expect(updateSnoozeSettings({ snoozeLimitedThreads: true })).toBe(false);
  });

  it("narrows host presets to v1's days and counts presets with a day this build does not know", () => {
    const host = [
      { kind: "after" as const, minutes: 30 },
      { kind: "at" as const, day: "monday", time: "09:00" },
      { kind: "at" as const, day: "weekend", time: "10:00" },
    ];
    expect(narrowHostSnoozePresets(host)).toEqual({
      known: [{ kind: "after", minutes: 30 }, { kind: "at", day: "monday", time: "09:00" }],
      unknownCount: 1,
    });
    __setHostSnoozeSettingsForTests({ ...DEFAULT_HOST_SETTINGS, snoozePresets: host, snoozeLimitedThreads: true });
    expect(getSnoozeSettingsStore()).toMatchObject({ status: "live", unknownPresetCount: 1 });
    expect(getSnoozeSettings().snoozeLimitedThreads).toBe(true);
    expect(getSnoozeSettings().snoozePresets).toHaveLength(2);
  });

  it("sorts presets by soonest wake time, picks next unused candidate, and splits duration units", () => {
    expect(snoozePresetsChanged(DEFAULT_SNOOZE_PRESETS)).toBe(false);
    expect(snoozePresetsChanged([{ kind: "after", minutes: 30 }])).toBe(true);

    const candidate = nextSnoozePresetCandidate(DEFAULT_SNOOZE_PRESETS);
    expect(candidate).toEqual({ kind: "after", minutes: 30 });

    expect(splitMinutes(45)).toEqual({ amount: 45, unit: "minutes" });
    expect(splitMinutes(180)).toEqual({ amount: 3, unit: "hours" });
    expect(splitMinutes(24 * 60 * 2)).toEqual({ amount: 2, unit: "days" });

    expect(withSnoozeWhen({ kind: "after", minutes: 60 }, "tomorrow", { minutes: 60, time: "09:00" })).toEqual({
      kind: "at",
      day: "tomorrow",
      time: "09:00",
    });
    expect(withSnoozeWhen({ kind: "at", day: "tomorrow", time: "09:00" }, "after", { minutes: 45, time: "09:00" })).toEqual({
      kind: "after",
      minutes: 45,
    });

    const now = new Date("2026-11-30T09:00:00.000Z");
    const sorted = sortSnoozeRows(
      [
        { kind: "after", minutes: 180 },
        { kind: "after", minutes: 30 },
      ],
      [10, 20],
      now,
    );
    expect(sorted.presets.map((p) => (p.kind === "after" ? p.minutes : 0))).toEqual([30, 180]);
    expect(sorted.keys).toEqual([20, 10]);

    const fmt = formatSnoozePresetLabel("en");
    expect(fmt({ kind: "after", minutes: 60 }, 0, "")).toMatch(/1 hour/i);
    expect(fmt({ kind: "at", day: "tomorrow", time: "09:00" }, 1, "Tomorrow")).toBe("Tomorrow");
  });
});

describe("GeneralSettingsScreen component integration", () => {
  it("shows why keep awake is unavailable and enables it when supported", async () => {
    const fake = new FakeHost(demoWorld(), { connect: "open", now: () => "2026-11-30T09:00:00.000Z" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "general-settings" });
    const container = mountScreen(client);
    expect(container.textContent).not.toContain("This machine can't keep itself awake.");
    await flushMacrotasks();
    expect(container.querySelector('[aria-label="Keep awake while agents work"]')?.getAttribute("aria-disabled")).toBe("true");
    expect(container.textContent).toContain("This machine can't keep itself awake.");
    await act(async () => client.close());
    expect(container.textContent).not.toContain("This machine can't keep itself awake.");
  });
  it("enables keep awake when supported", async () => {
    const { fake, client } = await createConnectedHost();
    const container = mountScreen(client);
    await flushMacrotasks();
    await act(async () => fake.setKeepAwakeSupported(true));
    const toggle = container.querySelector<HTMLElement>('[role="switch"][aria-label="Keep awake while agents work"]');
    expect(toggle?.getAttribute("aria-disabled")).not.toBe("true");
    expect(toggle?.getAttribute("aria-checked")).toBe("true");
    await act(async () => toggle!.click());
    await flushMacrotasks();
    expect(fake.received).toContainEqual(expect.objectContaining({ type: "update_settings", keepAwakeWhileAgentsWork: false }));
    expect(toggle?.getAttribute("aria-checked")).toBe("false");
    client.close();
  });
  it("renders all sections and honest local-only disclosures for unwired client preferences", async () => {
    const { client } = await createConnectedHost();
    const container = mountScreen(client);
    await flushMacrotasks();
    const headings = [...container.querySelectorAll("h2")].map((el) => el.textContent?.trim());
    expect(headings).toEqual([
      "General",
      "Composer",
      "Snooze",
      "Usage limits",
      "Projects and worktrees",
      "Text generation",
      "Confirmations",
    ]);
    expect(container.textContent).toContain("Tool calls in chat");
    // Composer preferences are wired live and dead single-row collapse toggle is removed (DECISIONS 3ac19063e90).
    expect(container.textContent).not.toContain("awaiting composer runtime wiring");
    expect(container.querySelector('[aria-label="Collapse composer on scroll"]')).toBeNull();
    expect(container.textContent).not.toContain("Collapse composer on scroll");
    // Schema/storage field stays intact for backwards compatibility with saved settings.
    expect(typeof getClientSettings().composerCollapseOnScroll).toBe("boolean");
    // Snooze and usage-limit settings are the host's now (C5-32): no local-only notice.
    expect(container.textContent).not.toContain("Saved locally on this device. Applied live");
    expect(container.textContent).not.toContain("not yet wired to the host runtime");
    // Confirmations notice stays user-facing without internal wiring metacopy.
    expect(container.textContent).not.toContain("awaiting sidebar and desktop shell wiring");
    expect(container.textContent).not.toContain("awaiting desktop shell wiring");
    expect(container.textContent).toContain(
      "Saved locally on this device. Quit shortcut behavior applies in the desktop app.",
    );
    client.close();
  }, 15_000);

  it("localizes GeneralSettingsScreen headings, controls, and notices in Korean", async () => {
    setWebLocaleForTest("ko");
    const { client } = await createConnectedHost();
    const container = mountScreen(client);
    await flushMacrotasks();

    const headings = [...container.querySelectorAll("h2")].map((el) => el.textContent?.trim());
    expect(headings).toEqual([
      "일반",
      "입력창",
      "다시 알림",
      "사용량 한도",
      "프로젝트 및 워크트리",
      "텍스트 생성",
      "확인 창",
    ]);
    expect(container.textContent).toContain("시간 표시 형식");
    expect(container.textContent).toContain(
      "이 머신에서 실행 중인 작업이 있으면 유휴 절전 모드로 들어가지 않아요. 노트북 덮개를 닫으면 잠자기 모드로 들어갈 수 있어요.",
    );
    expect(container.textContent).toContain("슬래시 메뉴에 스킬 표시");
    expect(container.textContent).toContain("항목 추가");
    expect(container.textContent).toContain("이 기기에 저장돼요. 종료 단축키 동작은 데스크톱 앱에서 적용돼요.");
    expect(container.querySelector('textarea[aria-label="스레드 제목 지침"]')).not.toBeNull();
    expect(container.textContent).toContain("커밋과 Pull Request 작성");
    expect(container.textContent).toContain("Pull Request 템플릿 따르기");
    client.close();
  }, 15_000);

  it("wires live HostSettings toggles and threadTitleInstructions blur/reset to update_settings", async () => {
    const { fake, client } = await createConnectedHost();
    const container = mountScreen(client);
    await flushMacrotasks();

    // 1. Toggle newWorktreesStartFromOrigin off -> sends update_settings { newWorktreesStartFromOrigin: false }
    const originSwitch = container.querySelector<HTMLElement>(
      '[role="switch"][aria-label="Start new worktrees from remote by default"]',
    );
    expect(originSwitch).not.toBeNull();
    expect(originSwitch?.getAttribute("aria-checked")).toBe("true");

    await act(async () => {
      originSwitch!.click();
    });
    await flushMacrotasks();

    const originFrames = fake.received.filter(
      (f): f is Extract<typeof f, { type: "update_settings" }> =>
        f.type === "update_settings" && f.newWorktreesStartFromOrigin !== undefined,
    );
    expect(originFrames.map((f) => f.newWorktreesStartFromOrigin)).toEqual([false]);
    expect(originSwitch?.getAttribute("aria-checked")).toBe("false");

    // Reset button appears and restores true
    const resetOrigin = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Reset new worktrees start from remote to default"]',
    );
    expect(resetOrigin).not.toBeNull();
    await act(async () => {
      resetOrigin!.click();
    });
    await flushMacrotasks();
    expect(originSwitch?.getAttribute("aria-checked")).toBe("true");

    // 2. Edit threadTitleInstructions and blur -> sends trimmed value via update_settings
    const textarea = container.querySelector<HTMLTextAreaElement>(
      'textarea[aria-label="Thread title instructions"]',
    );
    expect(textarea).not.toBeNull();
    const nativeSetter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;

    await act(async () => {
      textarea!.focus();
      nativeSetter.call(textarea, "  Prefix with area name.  ");
      textarea!.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => {
      textarea!.blur();
    });
    await flushMacrotasks();

    const titleFrames = fake.received.filter(
      (f): f is Extract<typeof f, { type: "update_settings" }> =>
        f.type === "update_settings" && f.threadTitleInstructions !== undefined,
    );
    expect(titleFrames.at(-1)?.threadTitleInstructions).toBe("Prefix with area name.");

    // 3. Over-limit instructions show inline alert and do not dispatch update_settings
    const countBeforeOverflow = titleFrames.length;
    await act(async () => {
      textarea!.focus();
      nativeSetter.call(textarea, "z".repeat(THREAD_TITLE_INSTRUCTIONS_MAX_UTF16 + 5));
      textarea!.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => {
      textarea!.blur();
    });
    await flushMacrotasks();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("4096");
    const countAfterOverflow = fake.received.filter(
      (f) => f.type === "update_settings" && "threadTitleInstructions" in f && f.threadTitleInstructions !== undefined,
    ).length;
    expect(countAfterOverflow).toBe(countBeforeOverflow);

    // 4. Text generation model displays live HostSettings model
    const modelTrigger = container.querySelector<HTMLElement>(
      `button[aria-label="Text generation model: ${DEFAULT_HOST_SETTINGS.textGenerationModelSelection.model}"]`,
    );
    expect(modelTrigger).not.toBeNull();

    const templates = container.querySelector<HTMLElement>('[role="switch"][aria-label="Follow pull request templates"]');
    expect(templates).not.toBeNull();
    await act(async () => { templates!.click(); });
    await flushMacrotasks();
    expect(fake.received).toContainEqual(expect.objectContaining({ type: "update_settings", followChangeRequestTemplates: false }));

    client.close();
  }, 15_000);

  it("P1-1: disables host controls while loading, on disconnected HostClient, and when null client", async () => {
    // 1. Null client -> unavailable
    const c1 = mountScreen(null);
    expect(
      c1.querySelector<HTMLElement>('[role="switch"][aria-label="Start new worktrees from remote by default"]')?.getAttribute("aria-disabled"),
    ).toBe("true");
    expect(c1.querySelector<HTMLTextAreaElement>('textarea[aria-label="Thread title instructions"]')?.disabled).toBe(true);
    expect(c1.textContent).toContain("Host settings are not available on this connection.");
    cleanup?.();
    cleanup = null;

    // 2. Non-null HostClient in loading state (open socket, waiting for first settings frame) -> disabled with Loading message
    const tLoading = new ManualTransport("open");
    const loadingClient = new HostClient(tLoading, { outbox: memoryStorage(), cache: null, demo: null });
    const c2 = mountScreen(loadingClient);
    expect(
      c2.querySelector<HTMLElement>('[role="switch"][aria-label="Start new worktrees from remote by default"]')?.getAttribute("aria-disabled"),
    ).toBe("true");
    expect(c2.querySelector<HTMLTextAreaElement>('textarea[aria-label="Thread title instructions"]')?.disabled).toBe(true);
    expect(c2.textContent).toContain("Loading host settings…");
    expect(c2.textContent).not.toContain("Host settings are not available on this connection.");

    // First settings frame arrives -> controls become enabled
    act(() => {
      tLoading.emit({
        type: "settings",
        subId: tLoading.lastSettingsSubId()!,
        settings: DEFAULT_HOST_SETTINGS,
      });
    });
    expect(c2.querySelector<HTMLTextAreaElement>('textarea[aria-label="Thread title instructions"]')?.disabled).toBe(false);

    // 3. Disconnected non-null HostClient -> disabled with unavailable message
    act(() => {
      tLoading.setState("closed");
    });
    await flushMacrotasks(30);
    expect(c2.querySelector<HTMLTextAreaElement>('textarea[aria-label="Thread title instructions"]')?.disabled).toBe(true);
    expect(c2.textContent).toContain("Host settings are not available on this connection.");
    loadingClient.close();
  }, 15_000);

  it("P1-1: ThreadTitleInstructionsRow Reset suppresses blur-save race and preserves draft when reset fails", async () => {
    const transport = new ManualTransport("open");
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const container = mountScreen(client);
    const subId = transport.lastSettingsSubId()!;

    act(() => {
      transport.emit({
        type: "settings",
        subId,
        settings: { ...DEFAULT_HOST_SETTINGS, threadTitleInstructions: "Existing rule" },
      });
    });

    const textarea = container.querySelector<HTMLTextAreaElement>(
      'textarea[aria-label="Thread title instructions"]',
    )!;
    const nativeSetter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;

    // User focuses textarea and types a new draft, then presses Reset button (mousedown + click).
    await act(async () => {
      textarea.focus();
      nativeSetter.call(textarea, "Unsaved draft edit");
      textarea.dispatchEvent(new Event("input", { bubbles: true }));
    });

    const resetBtn = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Reset thread title instructions to default"]',
    )!;
    expect(resetBtn).not.toBeNull();

    // Mousedown on Reset must be prevented so textarea does not blur-save "Unsaved draft edit" before click.
    const mouseDown = new MouseEvent("mousedown", { bubbles: true, cancelable: true });
    act(() => {
      resetBtn.dispatchEvent(mouseDown);
    });
    expect(mouseDown.defaultPrevented).toBe(true);

    // Click Reset, then fail the host command -> draft must NOT be wiped to blank!
    act(() => {
      resetBtn.click();
    });
    const resetReq1 = transport.sent.findLast(
      (f): f is Extract<ClientFrame, { type: "update_settings" }> => f.type === "update_settings",
    )!;
    expect(resetReq1.threadTitleInstructions).toBe("");

    await act(async () => {
      transport.emit({
        type: "command_result",
        reqId: resetReq1.reqId,
        ok: false,
        error: { code: "internal", reason: "internal", message: "disk full", retryable: true },
      } as CommandResult);
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(textarea.value).toBe("Unsaved draft edit");
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("disk full");

    // Click Reset again and succeed -> textarea clears cleanly to "".
    act(() => {
      resetBtn.click();
    });
    const resetReq2 = transport.sent.findLast(
      (f): f is Extract<ClientFrame, { type: "update_settings" }> => f.type === "update_settings",
    )!;
    expect(resetReq2.threadTitleInstructions).toBe("");
    await act(async () => {
      transport.emit({ type: "command_result", reqId: resetReq2.reqId, ok: true, value: {} } as CommandResult);
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(textarea.value).toBe("");

    client.close();
  }, 15_000);

  it("persists Composer, Confirmations, and Snooze settings changes, and toasts when the host refuses a save", async () => {
    const { client } = await createConnectedHost();
    const container = mountScreen(client);
    await flushMacrotasks();

    // Composer switch: Rich text composer
    const richTextSwitch = container.querySelector<HTMLElement>(
      '[role="switch"][aria-label="Rich text composer"]',
    );
    expect(richTextSwitch?.getAttribute("aria-checked")).toBe("true");
    await act(async () => {
      richTextSwitch!.click();
      await Promise.resolve();
    });
    expect(getClientSettings().composerRichTextEnabled).toBe(false);

    // Confirmations switch: Confirm thread unpinning
    const unpinSwitch = container.querySelector<HTMLElement>(
      '[role="switch"][aria-label="Confirm thread unpinning"]',
    );
    expect(unpinSwitch?.getAttribute("aria-checked")).toBe("false");
    await act(async () => {
      unpinSwitch!.click();
      await Promise.resolve();
    });
    expect(getClientSettings().confirmThreadUnpin).toBe(true);

    // Snooze presets: add option + reset
    const addOptionBtn = [...container.querySelectorAll<HTMLButtonElement>("button")].find((btn) =>
      btn.textContent?.includes("Add option"),
    );
    expect(addOptionBtn).not.toBeNull();
    expect(getSnoozeSettings().snoozePresets).toHaveLength(DEFAULT_SNOOZE_PRESETS.length);

    await act(async () => {
      addOptionBtn!.click();
      await Promise.resolve();
    });
    expect(getSnoozeSettings().snoozePresets).toHaveLength(DEFAULT_SNOOZE_PRESETS.length + 1);

    const resetSnoozeBtn = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Reset snooze options to default"]',
    );
    expect(resetSnoozeBtn).not.toBeNull();
    await act(async () => {
      resetSnoozeBtn!.click();
      await Promise.resolve();
    });
    expect(getSnoozeSettings().snoozePresets).toEqual(DEFAULT_SNOOZE_PRESETS);

    // Usage limits switches: a host refusal shows the error toast and puts the host's value back.
    const toastSpy = vi.spyOn(toastManager, "add");
    __liveSnoozeHostForTests(async () => ({ ok: false, error: { code: "invalid_request", message: "denied" } }) as never);

    const autoResumeSwitch = container.querySelector<HTMLElement>(
      '[role="switch"][aria-label="Resume after usage limits"]',
    )!;
    const snoozeLimitedSwitch = container.querySelector<HTMLElement>(
      '[role="switch"][aria-label="Snooze until limits reset"]',
    )!;

    await act(async () => {
      autoResumeSwitch.click();
      await Promise.resolve();
      await Promise.resolve();
      snoozeLimitedSwitch.click();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(getSnoozeSettings().autoResumeLimitedThreads).toBe(false);
    expect(getSnoozeSettings().snoozeLimitedThreads).toBe(false);
    expect(toastSpy).toHaveBeenCalledWith(
      expect.objectContaining({ type: "error", title: "Setting not saved" }),
    );
    expect(toastSpy).toHaveBeenCalledTimes(2);

    __liveSnoozeHostForTests();
    await act(async () => {
      snoozeLimitedSwitch.click();
    });
    expect(getSnoozeSettings().snoozeLimitedThreads).toBe(true);

    client.close();
  }, 15_000);

  it("P1-4: SnoozePresetsRow NumberField edit + blur out of list sorts using the new committed value without reverting", async () => {
    // Start with two simple duration presets: 1 hour (60 min) and 3 hours (180 min).
    updateSnoozeSettings({
      snoozePresets: [
        { kind: "after", minutes: 60 },
        { kind: "after", minutes: 180 },
      ],
    });
    const { client } = await createConnectedHost();
    const container = mountScreen(client);
    await flushMacrotasks();

    const outsideButton = document.createElement("button");
    outsideButton.textContent = "Outside";
    document.body.appendChild(outsideButton);

    const amountInputs = container.querySelectorAll<HTMLInputElement>('input[aria-label="Amount"]');
    expect(amountInputs).toHaveLength(2);
    const firstAmount = amountInputs[0]!;
    expect(firstAmount.value).toBe("1");

    // Edit first preset from 1 hour -> 5 hours (300 min), then blur focus outside the snooze list.
    const nativeSetter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    await act(async () => {
      firstAmount.focus();
      nativeSetter.call(firstAmount, "5");
      firstAmount.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => {
      outsideButton.focus();
      firstAmount.dispatchEvent(new FocusEvent("blur", { bubbles: true, relatedTarget: outsideButton }));
      await Promise.resolve();
    });
    await flushMacrotasks();

    // Must keep 300 minutes (5 hours) AND sort soonest-first: [180, 300] (never reverted to [60, 180]!).
    expect(getSnoozeSettings().snoozePresets).toEqual([
      { kind: "after", minutes: 180 },
      { kind: "after", minutes: 300 },
    ]);

    outsideButton.remove();
    client.close();
  }, 15_000);

  it("P1-2: Text generation model picker uses unified ModelChip and shares goat2.favoriteModels with composer ModelChip", async () => {
    const entries = demoProviderEntries("2026-11-30T09:00:00.000Z");
    const codex = entries.find((e) => e.instanceId === "codex")!;
    const pickedModel = codex.probe.models.find((m) => m.slug !== DEFAULT_HOST_SETTINGS.textGenerationModelSelection.model)!;
    const providerPort: HostProviderPort = {
      subscribe: (listener) => {
        listener(entries);
        return () => {};
      },
      onRefused: () => () => {},
      watchState: () => () => {},
      call: async () => undefined,
      watch: () => () => {},
      dispose: () => {},
    };

    const { fake, client } = await createConnectedHost();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => {
      root.render(
        createElement(
          HostProvider,
          { value: { client, now: () => new Date("2026-11-30T09:00:00.000Z"), desktop: true, build: null } },
          createElement(
            ProvidersProvider,
            { port: providerPort },
            createElement(
              V1I18n,
              null,
              createElement(
                RegistryContext.Provider,
                { value: appAtomRegistry },
                createElement(
                  "div",
                  null,
                  createElement(
                    "div",
                    { "data-testid": "settings-host" },
                    createElement(GeneralSettingsScreen),
                  ),
                  createElement(
                    "div",
                    { "data-testid": "composer-host" },
                    createElement(ModelChip, {
                      selection: { instanceId: codex.instanceId, model: codex.probe.models[0]!.slug },
                      label: "Composer",
                      onChange: () => {},
                    }),
                  ),
                ),
              ),
            ),
          ),
        ),
      );
    });
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };
    await flushMacrotasks();

    const settingsHost = container.querySelector<HTMLElement>('[data-testid="settings-host"]')!;
    const composerHost = container.querySelector<HTMLElement>('[data-testid="composer-host"]')!;

    // 1. Open Settings > General text generation model picker (unified ModelChip)
    const settingsTrigger = settingsHost.querySelector<HTMLButtonElement>(
      `button[aria-label="Text generation model: ${DEFAULT_HOST_SETTINGS.textGenerationModelSelection.model}"]`,
    );
    expect(settingsTrigger).not.toBeNull();
    expect(settingsTrigger?.disabled).toBe(false);
    await act(async () => {
      settingsTrigger!.click();
    });

    // The picker panel renders in the shared popup root (gap G33), outside the settings host.
    const settingsPanel = document.querySelector<HTMLElement>('[data-model-panel]');
    expect(settingsPanel).not.toBeNull();

    // 2. Star a model inside Settings > General and verify goat2.favoriteModels is updated
    const starBtn = settingsPanel!.querySelector<HTMLButtonElement>(
      `button[aria-label="Add ${pickedModel.name} to favorites"]`,
    );
    expect(starBtn).not.toBeNull();
    await act(async () => {
      starBtn!.click();
    });

    const expectedFavKey = favoriteKey(codex.instanceId, pickedModel.slug);
    expect(JSON.parse(localStorage.getItem("goat2.favoriteModels") ?? "[]")).toContain(expectedFavKey);

    // 3. Pick that model in Settings > General -> sends update_settings with textGenerationModelSelection
    const modelRowBtn = [...settingsPanel!.querySelectorAll<HTMLButtonElement>("button[data-model-row]")].find(
      (btn) => btn.textContent?.trim() === pickedModel.name,
    );
    expect(modelRowBtn).not.toBeNull();
    await act(async () => {
      modelRowBtn!.click();
    });
    await flushMacrotasks();

    const modelFrames = fake.received.filter(
      (f): f is Extract<typeof f, { type: "update_settings" }> =>
        f.type === "update_settings" && f.textGenerationModelSelection !== undefined,
    );
    expect(modelFrames.at(-1)?.textGenerationModelSelection).toMatchObject({
      instanceId: codex.instanceId,
      model: pickedModel.slug,
    });

    // 4. Open composer ModelChip and verify the exact same starred model is synced in both its provider tab and Favorites tab
    const composerTrigger = composerHost.querySelector<HTMLButtonElement>(
      `button[aria-label="Composer model: ${codex.probe.models[0]!.slug}"]`,
    );
    expect(composerTrigger).not.toBeNull();
    await act(async () => {
      composerTrigger!.click();
    });

    // Each picker panel renders in the shared popup root (gap G33); the composer's is the one opened last.
    const composerPanel = [...document.querySelectorAll<HTMLElement>("[data-model-chip-popup]")].at(-1);
    expect(composerPanel).toBeTruthy();
    expect(
      composerPanel!.querySelector<HTMLButtonElement>(
        `button[aria-label="Remove ${pickedModel.name} from favorites"]`,
      ),
    ).not.toBeNull();

    // Switch to the dedicated Favorites rail tab in the single-tab picker and verify the starred model appears there.
    const favoritesTab = composerPanel!.querySelector<HTMLButtonElement>('button[aria-label="Favorites"]');
    expect(favoritesTab).not.toBeNull();
    await act(async () => {
      favoritesTab!.click();
    });
    const composerFavorites = composerPanel!.querySelector<HTMLElement>('[data-model-section="favorites"]');
    expect(composerFavorites).not.toBeNull();
    expect(composerFavorites!.textContent).toContain(pickedModel.name);

    client.close();
  }, 15_000);

  it("P1-2: GeneralSettingsScreen accepts optional renderModelPicker slot override", async () => {
    const { client } = await createConnectedHost();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => {
      root.render(
        createElement(
          HostProvider,
          { value: { client, now: () => new Date("2026-11-30T09:00:00.000Z"), desktop: true, build: null } },
          createElement(
            V1I18n,
            null,
            createElement(
              RegistryContext.Provider,
              { value: appAtomRegistry },
              createElement(GeneralSettingsScreen, {
                renderModelPicker: ({ selection, disabled }) =>
                  createElement(
                    "button",
                    { type: "button", "data-custom-picker": "", disabled },
                    `${selection.instanceId}/${selection.model}`,
                  ),
              }),
            ),
          ),
        ),
      );
    });
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };
    await flushMacrotasks();

    const customBtn = container.querySelector<HTMLButtonElement>("button[data-custom-picker]");
    expect(customBtn).not.toBeNull();
    expect(customBtn?.textContent).toBe(
      `${DEFAULT_HOST_SETTINGS.textGenerationModelSelection.instanceId}/${DEFAULT_HOST_SETTINGS.textGenerationModelSelection.model}`,
    );
    expect(customBtn?.disabled).toBe(false);
    client.close();
  }, 15_000);
});
