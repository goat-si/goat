// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { postLiveVoiceStart, resetLiveVoiceCapabilitiesForTest } from "./liveVoiceCapabilities.ts";
import { DEFAULT_LIVE_VOICE_PREFERENCES, LIVE_V2_SWITCH_STORAGE_KEY, writeLiveVoicePreferences } from "./liveVoicePreferences.ts";
import { getLiveVoiceSnapshot, startLiveVoiceSession, stopLiveVoiceSession, switchLiveVoiceTarget } from "./liveVoiceSession.ts";
import { FakeSocket } from "./voiceTestFakes.ts";
import {
  ASSISTANT_SPEAKING_RMS_THRESHOLD,
  canStopLiveVoiceSpeaking,
  deriveLiveVoiceOrbState,
  formatLiveVoiceElapsed,
  INTERRUPTED_VISIBLE_MS,
  LiveVoiceHeldWorkQueue,
  resolveLiveVoiceKey,
  USER_SPEAKING_RMS_THRESHOLD,
} from "./liveVoiceStateMachine.ts";
import {
  clampOrbPosition,
  defaultDockedOrbPosition,
  nudgeOrbPosition,
} from "./orbPosition.ts";

describe("deriveLiveVoiceOrbState", () => {
  const base = { sessionState: "listening", muted: false, vadActive: false, inputLevel: 0, outputLevel: 0 } as const;

  it("shows nothing for an idle call and for a closed call that is not kept on screen", () => {
    expect(deriveLiveVoiceOrbState({ ...base, sessionState: "idle" })).toBeNull();
    expect(deriveLiveVoiceOrbState({ ...base, sessionState: "closed" })).toBeNull();
    expect(deriveLiveVoiceOrbState({ ...base, sessionState: "closed", ended: true })).toBe("ended");
  });

  it("follows the precedence error, connecting, reconnecting, switching, muted, hearing, interrupted, speaking, working, thinking, listening", () => {
    const everything = {
      ...base,
      sessionState: "speaking",
      muted: true,
      vadActive: true,
      inputLevel: 0.9,
      outputLevel: 0.9,
      runningActivityCount: 2,
      interruptedAtMs: 1_000,
      nowMs: 1_500,
      reconnecting: true,
      switching: true,
    } as const;
    expect(deriveLiveVoiceOrbState({ ...everything, sessionState: "error" })).toBe("error");
    expect(deriveLiveVoiceOrbState({ ...everything, sessionState: "error", setupNeeded: true })).toBe("setup_needed");
    expect(deriveLiveVoiceOrbState({ ...everything, sessionState: "connecting" })).toBe("reconnecting");
    expect(deriveLiveVoiceOrbState({ ...everything, sessionState: "connecting", reconnecting: false })).toBe("switching");
    expect(deriveLiveVoiceOrbState({ ...everything, sessionState: "connecting", reconnecting: false, switching: false })).toBe("connecting");
    const running = { ...everything, reconnecting: false, switching: false } as const;
    expect(deriveLiveVoiceOrbState(running)).toBe("muted");
    expect(deriveLiveVoiceOrbState({ ...running, muted: false })).toBe("user_speaking");
    expect(deriveLiveVoiceOrbState({ ...running, muted: false, vadActive: false, inputLevel: USER_SPEAKING_RMS_THRESHOLD })).toBe("user_speaking");
    const quiet = { ...running, muted: false, vadActive: false, inputLevel: 0.01 } as const;
    expect(deriveLiveVoiceOrbState(quiet)).toBe("interrupted");
    // Interrupted shows for 1.2 s, then the call is simply what it is doing.
    expect(deriveLiveVoiceOrbState({ ...quiet, nowMs: 1_000 + INTERRUPTED_VISIBLE_MS })).toBe("assistant_speaking");
    expect(deriveLiveVoiceOrbState({ ...quiet, interruptedAtMs: null, sessionState: "listening", outputLevel: ASSISTANT_SPEAKING_RMS_THRESHOLD })).toBe("assistant_speaking");
    const silent = { ...quiet, interruptedAtMs: null, outputLevel: 0 } as const;
    expect(deriveLiveVoiceOrbState({ ...silent, sessionState: "thinking" })).toBe("working");
    expect(deriveLiveVoiceOrbState({ ...silent, sessionState: "thinking", runningActivityCount: 0 })).toBe("thinking");
    expect(deriveLiveVoiceOrbState({ ...silent, sessionState: "listening", runningActivityCount: 0 })).toBe("listening");
    expect(deriveLiveVoiceOrbState({ ...silent, sessionState: "interrupted", runningActivityCount: 0 })).toBe("listening");
  });

  it("takes hearing, speaking, interrupted and thinking from the v2 host's phase, not from audio levels", () => {
    const v2 = (input: "listening" | "speech" | "muted", output: "idle" | "thinking" | "playing" | "cut", runningActivityCount = 0) =>
      deriveLiveVoiceOrbState({ ...base, inputLevel: 0.9, outputLevel: 0.9, runningActivityCount, phase: { input, output } });
    expect(v2("speech", "playing")).toBe("user_speaking");
    expect(v2("muted", "playing")).toBe("muted");
    expect(v2("listening", "playing")).toBe("assistant_speaking");
    expect(v2("listening", "cut")).toBe("interrupted");
    expect(v2("listening", "thinking")).toBe("thinking");
    expect(v2("listening", "thinking", 1)).toBe("working");
    expect(v2("listening", "idle")).toBe("listening");
  });

  it("offers Stop speaking only while there is something to stop", () => {
    expect((["assistant_speaking", "thinking", "working"] as const).every((state) => canStopLiveVoiceSpeaking(state))).toBe(true);
    expect((["listening", "user_speaking", "muted", "connecting", "ended", "error", null] as const).some((state) => canStopLiveVoiceSpeaking(state))).toBe(false);
  });

  it("maps keys to call actions: Escape never ends a call, Alt shortcuts yield to text fields", () => {
    const key = (init: Partial<{ key: string; code: string; altKey: boolean; metaKey: boolean; ctrlKey: boolean; shiftKey: boolean }>) => ({
      key: "",
      code: "",
      altKey: false,
      metaKey: false,
      ctrlKey: false,
      shiftKey: false,
      ...init,
    });
    const call = { active: true, terminalView: false, expanded: true, typing: false, canType: true };
    const free = { inTextField: false, escapeOwned: false };
    expect(resolveLiveVoiceKey(key({ key: "Escape" }), call, free)).toBe("collapse");
    expect(resolveLiveVoiceKey(key({ key: "Escape" }), { ...call, typing: true }, free)).toBe("exit_typing");
    expect(resolveLiveVoiceKey(key({ key: "Escape" }), { ...call, expanded: false }, free)).toBeNull();
    expect(resolveLiveVoiceKey(key({ key: "Escape" }), call, { ...free, escapeOwned: true })).toBeNull();
    expect(resolveLiveVoiceKey(key({ key: "Escape" }), { ...call, active: false, terminalView: true }, free)).toBe("close");
    expect(resolveLiveVoiceKey(key({ code: "KeyM", altKey: true }), call, free)).toBe("mute");
    expect(resolveLiveVoiceKey(key({ code: "Period", altKey: true }), call, free)).toBe("stop_speaking");
    expect(resolveLiveVoiceKey(key({ code: "KeyT", altKey: true }), call, free)).toBe("type");
    expect(resolveLiveVoiceKey(key({ code: "KeyT", altKey: true }), { ...call, canType: false }, free)).toBeNull();
    expect(resolveLiveVoiceKey(key({ code: "KeyM", altKey: true }), call, { ...free, inTextField: true })).toBeNull();
    expect(resolveLiveVoiceKey(key({ code: "KeyM", altKey: true, shiftKey: true }), call, free)).toBeNull();
    expect(resolveLiveVoiceKey(key({ code: "KeyM", altKey: true }), { ...call, active: false }, free)).toBeNull();
  });

  it("formats elapsed call duration in MM:SS", () => {
    expect(formatLiveVoiceElapsed(null, 5000)).toBe("00:00");
    expect(formatLiveVoiceElapsed(10_000, 10_000)).toBe("00:00");
    expect(formatLiveVoiceElapsed(10_000, 94_000)).toBe("01:24");
  });
});

describe("LiveVoiceHeldWorkQueue", () => {
  it("gates announcements until mic is quiet >= 400ms and re-queues at head if barge-in happens at 0ms", () => {
    const queue = new LiveVoiceHeldWorkQueue();
    queue.enqueue({ id: "w1", summary: "Tests passed", createdAtMs: 1 });
    queue.enqueue({ id: "w2", summary: "PR ready", createdAtMs: 2 });

    expect(queue.takeWhenLineIdle(200, true)).toBeNull();
    expect(queue.takeWhenLineIdle(600, false)).toBeNull();

    const taken = queue.takeWhenLineIdle(500, true);
    expect(taken?.id).toBe("w1");

    // Interrupted before user heard anything -> re-queued at head.
    expect(queue.settleInFlight(0)).toBe(true);
    const retaken = queue.takeWhenLineIdle(500, true);
    expect(retaken?.id).toBe("w1");

    // Heard > 0ms -> consumed permanently.
    expect(queue.settleInFlight(650)).toBe(false);
    expect(queue.takeWhenLineIdle(500, true)?.id).toBe("w2");
  });
});

describe("orbPosition", () => {
  const bounds = { viewportWidth: 1280, viewportHeight: 800, topbarHeight: 40, safeMargin: 16 };
  const size = { width: 288, height: 56 };

  it("clamps dragged positions inside viewport and below WCO topbar", () => {
    expect(clampOrbPosition({ x: -100, y: 0 }, size, bounds)).toEqual({ x: 16, y: 56 });
    expect(clampOrbPosition({ x: 5000, y: 5000 }, size, bounds)).toEqual({
      x: 1280 - 288 - 16,
      y: 800 - 56 - 16,
    });
  });

  it("places default docked orb in the top-right safe corner and supports keyboard nudging", () => {
    const def = defaultDockedOrbPosition(size, bounds);
    expect(def).toEqual({ x: 976, y: 56 });

    const movedLeft = nudgeOrbPosition(def, "ArrowLeft", false, size, bounds);
    expect(movedLeft).toEqual({ x: 960, y: 56 });

    const movedDownFast = nudgeOrbPosition(def, "ArrowDown", true, size, bounds);
    expect(movedDownFast).toEqual({ x: 976, y: 96 });

    const reset = nudgeOrbPosition({ x: 200, y: 400 }, "Home", false, size, bounds);
    expect(reset).toEqual(def);
  });
});

// ---------------------------------------------------------------------------
// Starting while the host still holds its one microphone lock for an earlier start or session.
// ---------------------------------------------------------------------------

const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
const flushPromises = async () => {
  for (let i = 0; i < 20; i += 1) await Promise.resolve();
};
const capabilitiesWith = (transport: string) => ({
  consumerOauthProxyingAllowed: false,
  modes: ["thread_live", "bot_live"],
  transports: [{ transport, available: true, authPolicy: "local_only", byokProviders: [], voices: ["marin"] }],
  activeSessionCount: 0,
  maxConcurrentSessions: 4,
});
const startedResponse = (sessionId: string, transport: string) => ({
  sessionId,
  mode: "thread_live",
  transport,
  state: "listening",
  turnId: 1,
  voices: ["marin"],
  authPolicy: "local_only",
  consumerOauthProxyingAllowed: false,
});

describe("one microphone lock on the host (v1 wire, the default)", () => {
  beforeEach(() => {
    localStorage.clear();
    resetLiveVoiceCapabilitiesForTest();
    (window as { goat2Host?: unknown }).goat2Host = { wsUrl: "ws://127.0.0.1:47123/ws", token: "ui-token" };
    FakeSocket.instances = [];
    vi.stubGlobal("WebSocket", FakeSocket);
  });
  afterEach(async () => {
    vi.useRealTimers();
    await stopLiveVoiceSession();
    vi.unstubAllGlobals();
    delete (window as { goat2Host?: unknown }).goat2Host;
    localStorage.clear();
  });
  /** A host that admits one session at a time, as the real one does, and lets go only when a stop was answered. */
  function lockingHost() {
    let holder: string | null = null;
    let serial = 0;
    const posts: number[] = [];
    const answers: Array<() => void> = [];
    const stops: Array<{ id: string; answer: () => void }> = [];
    const fetchMock = vi.fn(async (url: string) => {
      if (url.endsWith("/api/speech/live/capabilities")) return json(capabilitiesWith("composable_pipeline"));
      if (url.endsWith("/auth/ws-ticket")) return json({ ticket: "t" });
      if (url.endsWith("/api/speech/live/sessions")) {
        if (holder !== null) {
          posts.push(409);
          return json({ code: "audio_busy", message: "The microphone is in use." }, 409);
        }
        const id = "live-" + (serial += 1);
        holder = id;
        posts.push(201);
        // The session exists on the host from here on, whether or not its answer has been read.
        if (host.holdAnswers) await new Promise<void>((resolve) => answers.push(resolve));
        return json(startedResponse(id, "composable_pipeline"), 201);
      }
      const stop = /\/api\/speech\/live\/sessions\/([^/]+)\/stop$/.exec(url);
      if (stop) {
        const id = stop[1] ?? "";
        // A stop sent over the socket removed the session first: the HTTP stop finds nothing, while the
        // session's teardown, and with it the microphone lock, is still running.
        if (host.stopFindsNothing) {
          stops.push({ id, answer: () => {} });
          return json({ code: "session_not_found" }, 404);
        }
        // The host answers a stop only when the session is really gone (a provider bridge shuts down first).
        if (host.holdStops) await new Promise<void>((resolve) => stops.push({ id, answer: resolve }));
        else stops.push({ id, answer: () => {} });
        if (holder === id) holder = null;
        return json({ ok: true });
      }
      return json({ ok: true });
    });
    const host = { fetchMock, posts, answers, stops, holdAnswers: false, holdStops: false, stopFindsNothing: false, holder: () => holder, free: () => (holder = null) };
    vi.stubGlobal("fetch", fetchMock);
    writeLiveVoicePreferences({ ...DEFAULT_LIVE_VOICE_PREFERENCES, liveTransport: "composable_pipeline" });
    return host;
  }
  const settle = async (ms: number) => {
    await vi.advanceTimersByTimeAsync(ms);
    for (let i = 0; i < 4; i += 1) await flushPromises();
  };
  it("stops a start the host admitted before it was replaced, by its id, and the replacement waits for that", async () => {
    const host = lockingHost();
    host.holdAnswers = true;
    host.holdStops = true;
    vi.useFakeTimers();
    void startLiveVoiceSession({ scopeKey: "thr-1", mode: "thread_live", threadId: "thr-1" });
    await settle(0);
    expect(host.posts).toEqual([201]);
    // The person starts Live elsewhere while the first start is still on its way. The host already holds
    // the microphone for the first one, so the second is refused for now.
    host.holdAnswers = false;
    const second = startLiveVoiceSession({ scopeKey: "thr-2", mode: "thread_live", threadId: "thr-2" });
    await settle(0);
    expect(host.posts).toEqual([201, 409]);
    await settle(2_000);
    // Nothing is asked again while the first start has not answered: there is no id to stop yet.
    expect(host.posts).toEqual([201, 409]);
    // The first start answers. Its session is stopped by id, and only when that stop was answered is the
    // microphone free.
    host.answers[0]?.();
    await settle(300);
    expect(host.stops.map((stop) => stop.id)).toEqual(["live-1"]);
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "connecting", scopeKey: "thr-2" });
    host.holdStops = false;
    host.stops[0]?.answer();
    await settle(600);
    await second;
    expect(host.posts.at(-1)).toBe(201);
    expect(host.holder()).toBe("live-2");
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "listening", sessionId: "live-2", scopeKey: "thr-2", errorCause: null });
  });

  it("waits for a slow teardown instead of giving up after a fixed time", async () => {
    const host = lockingHost();
    await startLiveVoiceSession({ scopeKey: "thr-1", mode: "thread_live", threadId: "thr-1" });
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "listening", sessionId: "live-1" });
    host.holdStops = true;
    vi.useFakeTimers();
    const switching = switchLiveVoiceTarget({ scopeKey: "thr-2", mode: "thread_live", threadId: "thr-2", targetMode: "pinned" });
    await settle(0);
    expect(host.stops.map((stop) => stop.id)).toEqual(["live-1"]);
    // The old session takes seconds to go (its provider bridge is still shutting down).
    await settle(6_000);
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "connecting", switching: true, errorCause: null });
    host.holdStops = false;
    host.stops[0]?.answer();
    await settle(600);
    await switching;
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "listening", sessionId: "live-2", activeThreadId: "thr-2", errorCause: null });
  });

  it("keeps asking through a teardown that no answer marks the end of", async () => {
    const host = lockingHost();
    await startLiveVoiceSession({ scopeKey: "thr-1", mode: "thread_live", threadId: "thr-1" });
    host.stopFindsNothing = true;
    vi.useFakeTimers();
    const switching = switchLiveVoiceTarget({ scopeKey: "thr-2", mode: "thread_live", threadId: "thr-2", targetMode: "pinned" });
    await settle(0);
    // The HTTP stop answered "not found" at once; the microphone is still held.
    expect(host.stops.map((stop) => stop.id)).toEqual(["live-1"]);
    expect(host.holder()).toBe("live-1");
    await settle(6_000);
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "connecting", switching: true, errorCause: null });
    // The provider bridge finally shut down: the lock is free, and the next ask is admitted.
    host.free();
    await settle(1_000);
    await switching;
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "listening", sessionId: "live-2", activeThreadId: "thr-2", errorCause: null });
  });

  it("gives up with the microphone busy when the host never lets go, within its bound", async () => {
    const host = lockingHost();
    await startLiveVoiceSession({ scopeKey: "thr-1", mode: "thread_live", threadId: "thr-1" });
    host.stopFindsNothing = true;
    vi.useFakeTimers();
    const switching = switchLiveVoiceTarget({ scopeKey: "thr-2", mode: "thread_live", threadId: "thr-2", targetMode: "pinned" });
    await settle(12_000);
    await switching;
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "error", errorCause: "mic_busy" });
    const asked = host.posts.length;
    await settle(30_000);
    expect(host.posts).toHaveLength(asked);
  });

  it("measures the teardown from when it began, not from when the next start was finally posted", async () => {
    vi.useFakeTimers();
    const tornDownAt = Date.now();
    // Opening the microphone and the peer took 3.5 s; the host's teardown (up to 8 s) still holds the lock.
    await vi.advanceTimersByTimeAsync(3_500);
    let busy = true;
    const asked: number[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => {
        asked.push(Date.now() - tornDownAt);
        return busy ? json({ code: "audio_busy" }, 409) : json({ sessionId: "live-2" }, 201);
      }),
    );
    const posting = postLiveVoiceStart("http://127.0.0.1:47123/api/speech/live/sessions", {}, "{}", { releasedAtMs: tornDownAt, isCurrent: () => true });
    await vi.advanceTimersByTimeAsync(3_000);
    // Still asking 6.5 s after the teardown began: the old 3 s window had already expired before the first ask.
    expect(asked.length).toBeGreaterThan(4);
    busy = false;
    await vi.advanceTimersByTimeAsync(500);
    expect((await posting).status).toBe(201);

    // A host that never lets go is given up on when the teardown bound has passed, and not asked again.
    busy = true;
    asked.length = 0;
    const stuck = postLiveVoiceStart("http://127.0.0.1:47123/api/speech/live/sessions", {}, "{}", { releasedAtMs: tornDownAt, isCurrent: () => true });
    await vi.advanceTimersByTimeAsync(10_000);
    expect((await stuck).status).toBe(409);
    expect(Math.max(...asked)).toBeLessThanOrEqual(10_500);
    const afterBound = asked.length;
    await vi.advanceTimersByTimeAsync(10_000);
    expect(asked).toHaveLength(afterBound);
    // A start that was replaced while it waited posts nothing more.
    let current = true;
    asked.length = 0;
    const replaced = postLiveVoiceStart("http://127.0.0.1:47123/api/speech/live/sessions", {}, "{}", { releasedAtMs: Date.now(), isCurrent: () => current });
    await vi.advanceTimersByTimeAsync(600);
    current = false;
    await vi.advanceTimersByTimeAsync(5_000);
    expect((await replaced).status).toBe(409);
    expect(asked.length).toBeLessThanOrEqual(3);
  });

  it("asks a busy v2 host nothing more once the rollout switch is turned off", async () => {
    localStorage.setItem(LIVE_V2_SWITCH_STORAGE_KEY, "1");
    writeLiveVoicePreferences({ ...DEFAULT_LIVE_VOICE_PREFERENCES, liveTransport: "composable_pipeline" });
    const liveV2 = { transports: ["local_stt"], providers: ["local"], canType: false, canSaveSummary: false, workScopes: [], playbackFeedback: false, observations: [] };
    const started = { sessionId: "v2-1", epoch: "1", scopeRevision: 1, acceptedFeatures: { canType: false, canSaveSummary: false, workScopes: [], playbackFeedback: false, observations: [] }, media: { kind: "local_stt", format: "pcm16", sampleRateHz: 16000 }, expiresAt: 1_800_000_000_000 };
    let busy = false;
    let v2Posts = 0;
    const fetchMock = vi.fn(async (url: string) => {
      if (url.endsWith("/api/speech/live/v2/capabilities")) return json(liveV2);
      if (url.endsWith("/api/speech/live/capabilities")) return json(capabilitiesWith("composable_pipeline"));
      if (url.endsWith("/auth/ws-ticket")) return json({ ticket: "t" });
      if (url.endsWith("/api/speech/live/v2/sessions")) {
        v2Posts += 1;
        return busy ? json({ code: "mic_busy", recoverable: true }, 409) : json(started, 201);
      }
      return json({ ok: true });
    });
    vi.stubGlobal("fetch", fetchMock);
    await startLiveVoiceSession({ scopeKey: "thr-1", mode: "thread_live", threadId: "thr-1" });
    expect(getLiveVoiceSnapshot()).toMatchObject({ protocol: 2, state: "listening" });
    // The call moves to another target; the host still holds the microphone for the old session.
    busy = true;
    vi.useFakeTimers();
    const switching = switchLiveVoiceTarget({ scopeKey: "thr-2", mode: "thread_live", threadId: "thr-2", targetMode: "pinned" });
    await vi.advanceTimersByTimeAsync(700);
    const askedBefore = v2Posts;
    expect(askedBefore).toBeGreaterThanOrEqual(2);
    // The switch is turned off while the start waits to ask again.
    localStorage.removeItem(LIVE_V2_SWITCH_STORAGE_KEY);
    busy = false;
    await vi.advanceTimersByTimeAsync(5_000);
    await switching;
    expect(v2Posts).toBe(askedBefore);
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "error", errorCause: "transport_unavailable" });
  });

  it("reports a microphone another capture holds at once", async () => {
    const host = lockingHost();
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(Date.now() + 60_000);
    // Not ours: nothing of this page is pending, and nothing was torn down a moment ago.
    const other = host.fetchMock.getMockImplementation();
    host.fetchMock.mockImplementation(async (url: string) =>
      url.endsWith("/api/speech/live/sessions") ? json({ code: "audio_busy", message: "The microphone is in use." }, 409) : (other?.(url) ?? json({ ok: true })),
    );
    await startLiveVoiceSession({ scopeKey: "thr-1", mode: "thread_live", threadId: "thr-1" });
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "error", errorCause: "mic_busy" });
    expect(host.fetchMock.mock.calls.filter(([url]) => String(url).endsWith("/api/speech/live/sessions"))).toHaveLength(1);
  });
});
