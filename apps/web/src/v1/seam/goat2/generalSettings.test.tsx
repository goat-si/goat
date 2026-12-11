// @vitest-environment jsdom
// generalSettingsHost and generalSnoozePrefs: pure helpers, host wire integration and snooze persistence
// (GeneralSettingsScreen rendering is in generalSettingsScreen.test.tsx).
import { act } from "react";
import { describe, expect, it, vi } from "vitest";
import { DEFAULT_SNOOZE_PRESETS } from "@goat2/contracts";
import type { HostSettings } from "@goat2/contracts-rs";
import { HostClient } from "../../../host/client.ts";
import { FakeHost } from "../../../host/fakeHost.ts";
import { memoryStorage } from "../../../host/outbox.ts";
import type { ClientFrame, CommandResult } from "../../../host/wire.ts";
import { DEFAULT_HOST_SETTINGS, DEFAULT_TEXT_GENERATION_MODEL_SELECTION, THREAD_TITLE_INSTRUCTIONS_MAX_UTF16, modelSelectionsEqual, normalizeTextGenerationSelection, saveHostGeneralSettings, validateThreadTitleInstructions } from "./generalSettingsHost";
import { DEFAULT_GENERAL_SNOOZE_SETTINGS, connectSnoozeSettings, __setHostSnoozeSettingsForTests, getSnoozeSettingsStore, narrowHostSnoozePresets, __resetSnoozeSettingsCacheForTests, __liveSnoozeHostForTests, formatSnoozePresetLabel, getSnoozeSettings, nextSnoozePresetCandidate, snoozePresetsChanged, sortSnoozeRows, splitMinutes, updateSnoozeSettings, withSnoozeWhen } from "./generalSnoozePrefs";
import { __resetNewThreadDraftForTests, chooseNewThreadEnvMode, readNewThreadDraft, setNewWorktreesStartFromOrigin } from "./newThreadDraft";
import { GeneralSettingsScreen } from "./GeneralSettingsScreen";
import { installGeneralSettingsTestHooks, unmountMounted, flushMacrotasks, createConnectedHost, ManualTransport, mountScreen, mountHostHook } from "./__tests__/generalSettingsKit.ts";

installGeneralSettingsTestHooks();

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
    unmountMounted();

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
