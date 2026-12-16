import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { afterEach, expect, it, vi } from "vite-plus/test";
import { openLiveCall, changeLiveCall, endLiveCall, viewLiveThread } from "../../state/liveCall";
import type { SpeechFrame } from "./liveSpeech";

const mock = vi.hoisted(() => {
  const paired = { _tag: "Goat2PenConnectionTarget" };
  const messages: { id: string; text: string; role: string; runId: string; streaming: boolean }[] =
    [];
  const runs: { id: string; status: string }[] = [];
  const projection = {
    thread: { id: "thread", runtimeMode: "full-access", interactionMode: "default" },
    messages,
    runs,
  };
  const listeners = new Map<string, () => void>();
  const registry = {
    get: (atom: string) =>
      atom === "thread"
        ? { projection }
        : atom === "connection"
          ? new Map([["paired", { prepared: { target: paired } }]])
          : null,
    mount: vi.fn(() => vi.fn()),
    subscribe: (key: string, listener: () => void) => {
      listeners.set(key, listener);
      return () => listeners.delete(key);
    },
  };
  const audio = {
    capture: vi.fn(async () => {}),
    stop: vi.fn(async () => {}),
    speak: vi.fn(async () => {}),
    addListener: vi.fn((_event: string, _callback: (frame: SpeechFrame) => void) => ({
      remove: vi.fn(),
    })),
  };
  return {
    registry,
    listeners,
    audio,
    projection,
    messages,
    runs,
    send: vi.fn(),
    open: vi.fn(),
    uuid: vi.fn(),
    permitted: true,
    receipt: vi.fn(),
    appState: {
      currentState: "active",
      listener: (_state: string) => {},
      addEventListener(_name: string, listener: (state: string) => void) {
        this.listener = listener;
        return { remove: () => {} };
      },
    },
    granted: true,
    v2: false,
    capabilities: null as object | null,
    v2Capabilities: null as object | null,
    asked: [] as string[],
    posts: [] as string[],
    onPost: null as null | (() => void),
    activate: null as null | (() => Promise<boolean>),
    start: { status: 404, body: "" },
  };
});
vi.mock("react-native", () => ({ AppState: mock.appState }));
vi.mock("expo", () => ({ requireNativeModule: () => mock.audio }));
vi.mock("expo-audio", () => ({
  requestRecordingPermissionsAsync: async () => ({ granted: mock.granted }),
}));
vi.mock("../../lib/uuid", () => ({ uuidv4: mock.uuid }));
vi.mock("../../state/atom-registry", () => ({ appAtomRegistry: mock.registry }));
vi.mock("../../state/session", () => ({
  environmentSession: { sessionStateAtom: () => "scope" },
  readEnvironmentScope: () => mock.permitted,
}));
vi.mock("../../lib/audioSession", () => ({
  acquireAudioSession: () => ({ released: false }),
  activateAudioSession: async () => (mock.activate ? mock.activate() : true),
  releaseAudioSession: async () => {},
}));
vi.mock("./voiceEnvironment", () => ({ voiceRequestContextsAtom: "connection" }));
vi.mock("./voiceGrant", () => ({ voiceGrantAtom: "grant" }));
vi.mock("../../state/channels", () => ({ channelEnvironment: { ingest: "bot" } }));
vi.mock("../../state/threads", () => ({
  environmentThreadDetails: { threadAtom: () => "thread" },
  threadEnvironment: { startTurn: "turn" },
}));
vi.mock("@goat2/client-runtime/state/runtime", () => ({ runAtomCommand: mock.send }));
vi.mock("../../connection/penSocket", () => ({
  observePenInput: (
    _node: string,
    _thread: string,
    _key: string,
    accepted: (id: string) => void,
  ) => {
    mock.receipt.mockImplementation(accepted);
    return vi.fn();
  },
}));
vi.mock("../../connection/penHttpTunnel", () => ({
  isPenTarget: () => true,
  openPenSpeech: mock.open,
  penAwareFetch: async (url: string) => {
    mock.asked.push(url);
    const body = url.includes("/v2/") ? mock.v2Capabilities : mock.capabilities;
    return body ? { ok: true, status: 200, json: async () => body } : { ok: false, status: 404 };
  },
  uploadPenBody: async ({ path }: { path: string }) => {
    mock.posts.push(path);
    mock.onPost?.();
    return path.endsWith("prewarm") ? { status: 200, body: '{"ready":true}' } : mock.start;
  },
}));
vi.mock("./liveV2", async (actual) => ({
  ...(await actual<typeof import("./liveV2")>()),
  liveV2Enabled: () => mock.v2,
}));
import { runLiveConversation } from "./liveConversation";

const target = {
  environmentId: EnvironmentId.make("paired"),
  threadId: ThreadId.make("thread"),
  title: "Chat",
};
function connect(bot = false) {
  const first = Promise.withResolvers<void>();
  const next = Promise.withResolvers<void>();
  const speaking = Promise.withResolvers<void>();
  const playback = Promise.withResolvers<void>();
  let receive: (raw: string) => void = () => {
    throw new Error("No socket");
  };
  const close = vi.fn(async () => {});
  let drop: () => void = () => {};
  let count = 0;
  mock.uuid.mockImplementation(() => "id-" + ++count);
  mock.open.mockImplementation(async (_paired: object, path: string) => ({
    close,
    send: async () => {},
    closed: (fn: () => void) => {
      drop = fn;
      return { remove: vi.fn() };
    },
    messages: (fn: typeof receive) => {
      receive = fn;
      return { remove: vi.fn() };
    },
    control: async () =>
      receive(
        JSON.stringify({ type: "ready", sessionId: path.split("/").at(-1), sampleRateHz: 16000 }),
      ),
  }));
  mock.audio.capture
    .mockImplementationOnce(async () => first.resolve())
    .mockImplementationOnce(async () => next.resolve());
  mock.audio.speak.mockImplementation(async () => {
    speaking.resolve();
    await playback.promise;
  });
  mock.send.mockResolvedValue({
    _tag: "Success",
    value: { inputId: "speech-id", state: "accepted" },
  });
  const feedback = { phase: vi.fn(), transcript: vi.fn(), level: vi.fn(), failed: vi.fn() };
  const address = bot ? { ...target, botId: "openbot" } : target;
  openLiveCall(address);
  changeLiveCall({ confirmed: true });
  const mount = vi.fn();
  const conversation = runLiveConversation(address, feedback, mount);
  const dispose = () => conversation.dispose();
  const event = (type: string, text: string) =>
    receive(JSON.stringify({ type, sessionId: "id-1", text }));
  const eventWith = (data: object) => receive(JSON.stringify({ sessionId: "id-1", ...data }));
  return {
    first,
    next,
    speaking,
    playback,
    event,
    feedback,
    close,
    dispose,
    conversation,
    mount,
    drop: () => drop(),
    eventWith,
  };
}
function receiveClosed(h: ReturnType<typeof connect>, reason: string) {
  h.eventWith({ type: "closed", reason });
}
afterEach(() => {
  endLiveCall();
  mock.messages.length = mock.runs.length = 0;
  mock.permitted = true;
  mock.appState.currentState = "active";
  mock.granted = true;
  mock.v2 = false;
  mock.capabilities = null;
  mock.v2Capabilities = null;
  mock.asked.length = 0;
  mock.posts.length = 0;
  mock.onPost = null;
  mock.activate = null;
  mock.start = { status: 404, body: "" };
  vi.resetAllMocks();
});

it.each([false, true])(
  "isolates partial captions, dispatches one final and speaks only the matching run, bot=%s",
  async (bot) => {
    const h = connect(bot);
    await h.first.promise;
    h.event("partial", "Still talking");
    expect(h.feedback.transcript).toHaveBeenLastCalledWith(
      expect.objectContaining({ role: "user", mode: "replace", text: "Still talking" }),
    );
    expect(mock.send).not.toHaveBeenCalled();
    mock.messages.push(
      { id: "typed", text: "Typed independently", role: "user", runId: "typed", streaming: false },
      { id: "other", text: "Unrelated", role: "assistant", runId: "typed", streaming: false },
    );
    mock.send.mockImplementationOnce(async () => {
      if (!bot) mock.receipt("speech-id");
      mock.messages.push({
        id: "also-typed",
        text: "Spoken",
        role: "user",
        runId: "typed",
        streaming: false,
      });
      mock.messages.push(
        { id: "speech-id", text: "Spoken", role: "user", runId: "speech", streaming: false },
        {
          id: "answer",
          text: "Voice answer",
          role: "assistant",
          runId: "speech",
          streaming: false,
        },
      );
      mock.runs.push({ id: "speech", status: "completed" });
      return { _tag: "Success", value: { inputId: "speech-id", state: "accepted" } };
    });
    h.event("final", "Spoken");
    h.event("final", "duplicate");
    await h.speaking.promise;
    expect(mock.send).toHaveBeenCalledOnce();
    expect(mock.send.mock.calls[0]?.[1]).toBe(bot ? "bot" : "turn");
    expect(mock.audio.stop).toHaveBeenCalledBefore(mock.audio.speak);
    expect(mock.audio.speak).toHaveBeenCalledWith(
      expect.any(String),
      "Voice answer",
      expect.any(String),
    );
    expect(mock.audio.capture).toHaveBeenCalledOnce();
    h.playback.resolve();
    await h.next.promise;
    expect(mock.audio.capture).toHaveBeenCalledTimes(2);
    endLiveCall();
    expect(mock.listeners.size).toBe(0);
    h.dispose();
  },
);

it.each(["scope", "switch", "end"])("discards late speech after %s", async (reason) => {
  const h = connect();
  await h.first.promise;
  if (reason === "scope") {
    mock.permitted = false;
    mock.listeners.get("scope")?.();
  }
  if (reason === "switch") viewLiveThread({ ...target, threadId: ThreadId.make("next") });
  if (reason === "end") endLiveCall();
  h.event("final", "late");
  await Promise.resolve();
  expect(mock.audio.stop).toHaveBeenCalledOnce();
  expect(h.close).toHaveBeenCalledOnce();
  expect(mock.send).not.toHaveBeenCalled();
  expect(mock.listeners.size).toBe(0);
});

it("keeps a queued and then running voice turn alive through a long typed turn", async () => {
  vi.useFakeTimers();
  const h = connect();
  try {
    await h.first.promise;
    const sent = {
      id: "speech-id",
      text: "Spoken",
      role: "user",
      runId: "speech-id",
      streaming: false,
    };
    const run = { id: "speech-id", userMessageId: sent.id, status: "queued" };
    mock.send.mockImplementationOnce(async () => {
      mock.receipt(sent.id);
      mock.messages.push(sent);
      mock.runs.push(run);
      return { _tag: "Success", value: {} };
    });
    h.event("final", sent.text);
    await vi.advanceTimersByTimeAsync(0);
    expect(mock.listeners.has("thread")).toBe(true);
    for (const status of ["queued", "preparing", "starting", "running", "waiting"]) {
      if (status !== "queued") sent.runId = run.id = "real-run";
      run.status = status;
      mock.listeners.get("thread")?.();
      await vi.advanceTimersByTimeAsync(181_000);
      expect(h.feedback.failed).not.toHaveBeenCalled();
      expect(mock.audio.speak).not.toHaveBeenCalled();
    }
    run.status = "completed";
    mock.messages.push({
      id: "answer",
      role: "assistant",
      runId: run.id,
      text: "Done",
      streaming: false,
    });
    mock.listeners.get("thread")?.();
    await vi.advanceTimersByTimeAsync(0);
    expect(mock.audio.speak).toHaveBeenCalledWith(expect.any(String), "Done", expect.any(String));
    endLiveCall();
    h.playback.resolve();
    expect(vi.getTimerCount()).toBe(0);
  } finally {
    h.dispose();
    vi.useRealTimers();
  }
});

it("mute pauses capture and keeps the call: no restart, no send, the same listeners", async () => {
  const h = connect();
  await h.first.promise;
  h.event("partial", "아직 말하는 중");
  const listeners = mock.listeners.size;
  changeLiveCall({ muted: true });
  // The old generation is gone: its final is neither shown nor sent.
  h.event("final", "늦게 도착한 말");
  await vi.waitFor(() => expect(h.close).toHaveBeenCalledOnce());
  expect(mock.audio.stop).toHaveBeenCalledOnce();
  expect(mock.send).not.toHaveBeenCalled();
  expect(h.feedback.failed).not.toHaveBeenCalled();
  expect(mock.listeners.size).toBe(listeners);
  expect(h.feedback.transcript).toHaveBeenLastCalledWith(
    expect.objectContaining({ role: "user", mode: "replace", text: "" }),
  );
  expect(h.feedback.phase.mock.calls.filter(([phase]) => phase === "connecting")).toHaveLength(1);
  expect(mock.audio.capture).toHaveBeenCalledOnce();
  changeLiveCall({ muted: false });
  await h.next.promise;
  expect(mock.audio.capture).toHaveBeenCalledTimes(2);
  expect(h.feedback.phase.mock.calls.filter(([phase]) => phase === "connecting")).toHaveLength(1);
  h.dispose();
});

it("stays muted after returning from the background until the person unmutes", async () => {
  const h = connect();
  await h.first.promise;
  mock.appState.currentState = "background";
  changeLiveCall({ muted: true });
  await vi.waitFor(() => expect(h.close).toHaveBeenCalledOnce());
  mock.appState.currentState = "active";
  await Promise.resolve();
  expect(mock.audio.capture).toHaveBeenCalledOnce();
  expect(h.feedback.failed).not.toHaveBeenCalled();
  expect(mock.listeners.size).toBeGreaterThan(0);
  changeLiveCall({ muted: false });
  await h.next.promise;
  expect(mock.audio.capture).toHaveBeenCalledTimes(2);
  h.dispose();
});

it("does not capture when the call is muted before the microphone permission resolves", async () => {
  mock.uuid.mockImplementation(() => "id");
  openLiveCall(target);
  changeLiveCall({ confirmed: true, muted: true });
  const feedback = { phase: vi.fn(), transcript: vi.fn(), level: vi.fn(), failed: vi.fn() };
  const conversation = runLiveConversation(target, feedback, vi.fn());
  await vi.waitFor(() => expect(feedback.level).toHaveBeenCalledWith(0));
  expect(mock.open).not.toHaveBeenCalled();
  expect(mock.audio.capture).not.toHaveBeenCalled();
  expect(feedback.failed).not.toHaveBeenCalled();
  conversation.dispose();
});

it("names a denied microphone and a refused computer instead of one generic error", async () => {
  mock.granted = false;
  openLiveCall(target);
  changeLiveCall({ confirmed: true });
  const denied = { phase: vi.fn(), transcript: vi.fn(), level: vi.fn(), failed: vi.fn() };
  runLiveConversation(target, denied, vi.fn());
  await vi.waitFor(() => expect(denied.failed).toHaveBeenCalledWith("mic_denied"));
  endLiveCall();
  mock.granted = true;
  mock.start = { status: 403, body: "" };
  openLiveCall(target);
  changeLiveCall({ confirmed: true });
  const refused = { phase: vi.fn(), transcript: vi.fn(), level: vi.fn(), failed: vi.fn() };
  runLiveConversation(target, refused, vi.fn());
  await vi.waitFor(() => expect(refused.failed).toHaveBeenCalledWith("not_allowed"));
  // A refusal is final: one start request, no second route, no socket.
  expect(mock.posts.filter((path) => path.endsWith("/sessions"))).toHaveLength(1);
  expect(mock.open).not.toHaveBeenCalled();
});

it("reconnects once after an established drop without sending anything again", async () => {
  const h = connect();
  await h.first.promise;
  h.event("partial", "끊기기 전에 하던 말");
  h.drop();
  await h.next.promise;
  expect(h.feedback.phase).toHaveBeenCalledWith("reconnecting");
  expect(h.feedback.failed).not.toHaveBeenCalled();
  expect(mock.send).not.toHaveBeenCalled();
  await vi.waitFor(() =>
    expect(h.feedback.transcript).toHaveBeenCalledWith(
      expect.objectContaining({
        kind: "marker",
        marker: expect.objectContaining({ marker: "reconnected" }),
      }),
    ),
  );
  h.dispose();
});

it("reports a reconnect that does not come back as a dropped call, once", async () => {
  const h = connect();
  await h.first.promise;
  const open = mock.open.getMockImplementation();
  mock.open.mockImplementation(async () => {
    throw new Error("Pen link is down");
  });
  h.drop();
  await vi.waitFor(() => expect(h.feedback.failed).toHaveBeenCalledWith("disconnected"));
  expect(h.feedback.failed).toHaveBeenCalledOnce();
  expect(h.feedback.phase.mock.calls.filter(([phase]) => phase === "reconnecting")).toHaveLength(1);
  expect(mock.listeners.size).toBe(0);
  mock.open.mockImplementation(open!);
});

it("lets the host be the only consumer of speech in a v2 session", async () => {
  mock.v2 = true;
  const offered = {
    transports: ["codex_webrtc"],
    providers: ["codex"],
    canType: false,
    canSaveSummary: false,
    workScopes: ["thread"],
    playbackFeedback: false,
    observations: [],
  };
  mock.v2Capabilities = offered;
  mock.start = {
    status: 201,
    body: JSON.stringify({
      sessionId: "v2-1",
      epoch: "e1",
      scopeRevision: 0,
      acceptedFeatures: offered,
      media: { kind: "codex_webrtc", answer: "answer-sdp" },
      expiresAt: 1,
    }),
  };
  let receive: (raw: string) => void = () => {};
  const opened = Promise.withResolvers<void>();
  mock.open.mockImplementation(async () => ({
    close: vi.fn(async () => {}),
    send: async () => {},
    control: vi.fn(async () => {}),
    closed: () => ({ remove: vi.fn() }),
    messages: (fn: typeof receive) => {
      receive = fn;
      opened.resolve();
      return { remove: vi.fn() };
    },
  }));
  mock.uuid.mockImplementation(() => "id");
  openLiveCall(target);
  changeLiveCall({ confirmed: true });
  const feedback = { phase: vi.fn(), transcript: vi.fn(), level: vi.fn(), failed: vi.fn() };
  const mount = vi.fn();
  const conversation = runLiveConversation(target, feedback, mount);
  await vi.waitFor(() => expect(mount).toHaveBeenCalled());
  mount.mock.calls[0]![0].receive(JSON.stringify({ offer: "offer-sdp" }));
  await opened.promise;
  expect(mock.open).toHaveBeenCalledWith(expect.anything(), "/ws/speech/live/v2/v2-1", expect.anything());
  receive(
    JSON.stringify({
      v: 2,
      sessionId: "v2-1",
      epoch: "e1",
      seq: 1,
      scopeRevision: 0,
      payload: {
        kind: "caption",
        turnId: "t1",
        role: "user",
        segmentId: "s1",
        utteranceId: "u1",
        rev: 1,
        op: "final",
        text: "테스트 스레드 하나 열어줘",
      },
    }),
  );
  expect(feedback.transcript).toHaveBeenCalledWith(expect.objectContaining({ kind: "frame" }));
  // No legacy session and no thread turn: the same words are never consumed twice.
  expect(mock.posts).toEqual(["/api/speech/live/v2/sessions"]);
  expect(mock.send).not.toHaveBeenCalled();
  expect(mock.audio.capture).not.toHaveBeenCalled();
  conversation.dispose();
});

it("never asks for v2 while the switch is off, even when the computer offers it", async () => {
  mock.v2Capabilities = {
    transports: ["codex_webrtc"],
    providers: ["codex"],
    canType: true,
    canSaveSummary: false,
    workScopes: [],
    playbackFeedback: false,
    observations: [],
  };
  const h = connect();
  await h.first.promise;
  expect(mock.asked.some((url) => url.includes("/v2/"))).toBe(false);
  expect(mock.posts.some((path) => path.includes("/v2/"))).toBe(false);
  h.dispose();
});

it("keeps the v1 routes when the switch is on and the computer has no v2", async () => {
  mock.v2 = true;
  const h = connect();
  await h.first.promise;
  expect(mock.asked[0]).toContain("/api/speech/live/v2/capabilities");
  expect(mock.posts.some((path) => path.includes("/v2/"))).toBe(false);
  expect(h.feedback.failed).not.toHaveBeenCalled();
  h.dispose();
});

it("pauses capture when the app leaves the foreground and resumes it on return, without an error", async () => {
  const h = connect();
  await h.first.promise;
  h.event("partial", "앱을 내리기 전에 하던 말");
  mock.appState.currentState = "inactive";
  mock.appState.listener("inactive");
  await vi.waitFor(() => expect(h.close).toHaveBeenCalledOnce());
  h.event("final", "앱을 내린 뒤 도착한 말");
  expect(mock.send).not.toHaveBeenCalled();
  expect(h.feedback.failed).not.toHaveBeenCalled();
  expect(h.feedback.phase).not.toHaveBeenCalledWith("reconnecting");
  expect(mock.audio.capture).toHaveBeenCalledOnce();
  mock.appState.currentState = "active";
  mock.appState.listener("active");
  await h.next.promise;
  expect(mock.audio.capture).toHaveBeenCalledTimes(2);
  expect(h.feedback.failed).not.toHaveBeenCalled();
  h.dispose();
});

it("cancels a pending reconnect deadline when the person mutes", async () => {
  vi.useFakeTimers();
  const h = connect();
  try {
    await h.first.promise;
    const open = mock.open.getMockImplementation();
    const hang = Promise.withResolvers<never>();
    mock.open.mockImplementation(() => hang.promise);
    h.drop();
    await vi.advanceTimersByTimeAsync(10);
    expect(h.feedback.phase).toHaveBeenLastCalledWith("reconnecting");
    changeLiveCall({ muted: true });
    await vi.advanceTimersByTimeAsync(20_000);
    expect(h.feedback.failed).not.toHaveBeenCalled();
    mock.open.mockImplementation(open!);
  } finally {
    h.dispose();
    vi.useRealTimers();
  }
});

it("neither shows nor sends a final when mute lands while its session is closing", async () => {
  const h = connect();
  await h.first.promise;
  h.event("partial", "끝까지 말했지만");
  // The capture is stopped after the final arrives; the person mutes in that gap.
  mock.audio.stop.mockImplementationOnce(async () => {
    changeLiveCall({ muted: true });
  });
  h.event("final", "끝까지 말했지만 바로 음소거");
  await vi.waitFor(() => expect(h.close).toHaveBeenCalledOnce());
  await vi.waitFor(() =>
    expect(h.feedback.transcript).toHaveBeenLastCalledWith(
      expect.objectContaining({ role: "user", mode: "replace", text: "" }),
    ),
  );
  expect(h.feedback.transcript).not.toHaveBeenCalledWith(expect.objectContaining({ mode: "final" }));
  expect(mock.send).not.toHaveBeenCalled();
  expect(h.feedback.failed).not.toHaveBeenCalled();
  h.dispose();
});

it("does not reconnect a session the host revoked", async () => {
  const h = connect();
  await h.first.promise;
  receiveClosed(h, "client_revoked");
  await vi.waitFor(() => expect(h.feedback.failed).toHaveBeenCalledWith("not_allowed"));
  expect(h.feedback.phase).not.toHaveBeenCalledWith("reconnecting");
  expect(mock.open).toHaveBeenCalledOnce();
});

it("keeps a realtime microphone off whenever the app is not in front", async () => {
  mock.capabilities = {
    consumerOauthProxyingAllowed: false,
    transports: [
      { transport: "codex_webrtc_v3_byos", authPolicy: "official_app_server_only", available: true },
    ],
  };
  mock.uuid.mockImplementation(() => "id");
  openLiveCall(target);
  changeLiveCall({ confirmed: true });
  const feedback = { phase: vi.fn(), transcript: vi.fn(), level: vi.fn(), failed: vi.fn() };
  const mount = vi.fn();
  const conversation = runLiveConversation(target, feedback, mount);
  await vi.waitFor(() => expect(mount).toHaveBeenCalled());
  const sent: string[] = [];
  mount.mock.calls[0]![0].attach((value: string) => sent.push(value));
  mock.appState.currentState = "inactive";
  mock.appState.listener("inactive");
  expect(sent.at(-1)).toBe('{"mute":true}');
  // Unmuting from another surface cannot open the track while the app is away.
  changeLiveCall({ muted: true });
  changeLiveCall({ muted: false });
  expect(sent.at(-1)).toBe('{"mute":true}');
  mock.appState.currentState = "active";
  mock.appState.listener("active");
  expect(sent.at(-1)).toBe('{"mute":false}');
  expect(mount).toHaveBeenCalledOnce();
  expect(feedback.failed).not.toHaveBeenCalled();
  conversation.dispose();
});

it("reports a revocation once even when the app leaves the foreground while the session closes", async () => {
  const h = connect();
  await h.first.promise;
  mock.audio.stop.mockImplementationOnce(async () => {
    mock.appState.currentState = "inactive";
    mock.appState.listener("inactive");
  });
  receiveClosed(h, "client_revoked");
  await vi.waitFor(() => expect(h.feedback.failed).toHaveBeenCalledWith("not_allowed"));
  mock.appState.currentState = "active";
  mock.appState.listener("active");
  await Promise.resolve();
  expect(h.feedback.failed).toHaveBeenCalledOnce();
  expect(mock.open).toHaveBeenCalledOnce();
  expect(mock.audio.capture).toHaveBeenCalledOnce();
  expect(mock.listeners.size).toBe(0);
});

it("reports a refused start once even when the app leaves the foreground while it is pending", async () => {
  mock.start = { status: 403, body: "" };
  mock.onPost = () => {
    mock.appState.currentState = "inactive";
    mock.appState.listener("inactive");
  };
  mock.uuid.mockImplementation(() => "id");
  openLiveCall(target);
  changeLiveCall({ confirmed: true });
  const feedback = { phase: vi.fn(), transcript: vi.fn(), level: vi.fn(), failed: vi.fn() };
  runLiveConversation(target, feedback, vi.fn());
  await vi.waitFor(() => expect(feedback.failed).toHaveBeenCalledWith("not_allowed"));
  mock.onPost = null;
  mock.appState.currentState = "active";
  mock.appState.listener("active");
  await Promise.resolve();
  expect(feedback.failed).toHaveBeenCalledOnce();
  expect(mock.posts.filter((path) => path.endsWith("/sessions"))).toHaveLength(1);
  expect(mock.open).not.toHaveBeenCalled();
});

it("treats a mute during microphone activation as a pause, and a refused activation as busy", async () => {
  const h = connect();
  await h.first.promise;
  // Second attempt: the audio session is still activating when the person mutes.
  const pending = Promise.withResolvers<boolean>();
  mock.activate = () => pending.promise;
  h.drop();
  await vi.waitFor(() => expect(h.feedback.phase).toHaveBeenCalledWith("reconnecting"));
  changeLiveCall({ muted: true });
  pending.resolve(false);
  await Promise.resolve();
  await Promise.resolve();
  expect(h.feedback.failed).not.toHaveBeenCalled();
  expect(mock.listeners.size).toBeGreaterThan(0);
  // Unmuted, the microphone really is taken by something else: that is said, once.
  mock.activate = async () => false;
  changeLiveCall({ muted: false });
  await vi.waitFor(() => expect(h.feedback.failed).toHaveBeenCalledWith("mic_busy"));
  expect(h.feedback.failed).toHaveBeenCalledOnce();
});

it("does not end the call when the system takes the microphone as the app leaves the foreground", async () => {
  let frame: (f: SpeechFrame) => void = () => {};
  mock.audio.addListener.mockImplementation((_event, callback) => {
    frame = callback;
    return { remove: vi.fn() };
  });
  const h = connect();
  await h.first.promise;
  mock.appState.currentState = "inactive";
  frame({ id: "id-1", failed: true, pcm: "", rms: 0 });
  mock.appState.listener("inactive");
  await vi.waitFor(() => expect(h.close).toHaveBeenCalledOnce());
  expect(h.feedback.failed).not.toHaveBeenCalled();
  mock.appState.currentState = "active";
  mock.appState.listener("active");
  await h.next.promise;
  expect(h.feedback.failed).not.toHaveBeenCalled();
  h.dispose();
});
