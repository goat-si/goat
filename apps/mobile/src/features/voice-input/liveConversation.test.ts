import * as Cause from "effect/Cause";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { afterAll, afterEach, expect, it, vi } from "vite-plus/test";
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
    restore: vi.fn(),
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
    capabilities: null as object | null,
    // The reply of the v1 capabilities route when it is not a 200 with mock.capabilities.
    v1Status: 404,
    v2Capabilities: null as object | null,
    // A scripted reply of the v2 discovery route; null: 200 with v2Capabilities, else 404.
    v2Reply: null as null | { status?: number; body?: unknown; unreadable?: boolean; throws?: boolean },
    onAsk: null as null | ((url: string) => Promise<void> | void),
    asked: [] as string[],
    posts: [] as string[],
    bodies: [] as string[],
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
vi.mock("../../state/use-composer-drafts", () => ({ mergeComposerDraftContent: mock.restore }));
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
    await mock.onAsk?.(url);
    if (url.includes("/v2/") && mock.v2Reply) {
      const scripted = mock.v2Reply;
      if (scripted.throws) throw new Error("Pen link is down");
      const status = scripted.status ?? 200;
      return {
        ok: status >= 200 && status < 300,
        status,
        json: async () => {
          if (scripted.unreadable) throw new SyntaxError("Unexpected token < in JSON");
          return scripted.body;
        },
      };
    }
    const body = url.includes("/v2/") ? mock.v2Capabilities : mock.capabilities;
    if (body) return { ok: true, status: 200, json: async () => body };
    return { ok: false, status: url.includes("/v2/") ? 404 : mock.v1Status };
  },
  uploadPenBody: async ({ path, bodyText }: { path: string; bodyText: string }) => {
    mock.posts.push(path);
    mock.bodies.push(bodyText);
    mock.onPost?.();
    return path.endsWith("prewarm") ? { status: 200, body: '{"ready":true}' } : mock.start;
  },
}));
import { runLiveConversation } from "./liveConversation";

// The real build switch: unset (v2 off) unless a test sets it. Restored after every test.
const builtSwitch = process.env.EXPO_PUBLIC_LIVE_V2;
delete process.env.EXPO_PUBLIC_LIVE_V2;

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
  mock.capabilities = null;
  mock.v1Status = 404;
  mock.v2Capabilities = null;
  mock.v2Reply = null;
  mock.onAsk = null;
  mock.asked.length = 0;
  mock.posts.length = 0;
  mock.bodies.length = 0;
  mock.onPost = null;
  mock.activate = null;
  mock.start = { status: 404, body: "" };
  delete process.env.EXPO_PUBLIC_LIVE_V2;
  vi.resetAllMocks();
});
afterAll(() => {
  if (builtSwitch === undefined) delete process.env.EXPO_PUBLIC_LIVE_V2;
  else process.env.EXPO_PUBLIC_LIVE_V2 = builtSwitch;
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

it("keeps an utterance as a draft when the Hub refuses its thread turn", async () => {
  const h = connect();
  await h.first.promise;
  mock.send.mockResolvedValueOnce({ _tag: "Failure", cause: Cause.fail(new Error(
    "The Hub or its bot list changed or is unavailable. Reopen the chat before sending.",
  )) });
  h.event("final", "Spoken");
  await vi.waitFor(() => expect(mock.restore).toHaveBeenCalledWith("paired:thread", {
    text: "Spoken", attachments: [],
  }));
  expect(mock.send).toHaveBeenCalledOnce();
  h.dispose();
});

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

const v2Offer = {
  transports: ["codex_webrtc"],
  providers: ["codex"],
  canType: false,
  canSaveSummary: false,
  workScopes: ["thread"],
  playbackFeedback: false,
  observations: [],
};
const v2Frame = (seq: number, payload: object, sessionId = "v2-1") => ({
  v: 2,
  sessionId,
  epoch: "e1",
  seq,
  scopeRevision: 0,
  payload,
});
/** A v2 call up to the attached socket. Each start gets the next session id. */
function callV2(address: typeof target & { botId?: string } = target) {
  process.env.EXPO_PUBLIC_LIVE_V2 = "1";
  mock.v2Capabilities = v2Offer;
  let started = 0;
  mock.onPost = () => {
    started++;
    mock.start = {
      status: 201,
      body: JSON.stringify({
        sessionId: "v2-" + started,
        epoch: "e1",
        scopeRevision: 0,
        acceptedFeatures: v2Offer,
        media: { kind: "codex_webrtc", answer: "answer-sdp" },
        expiresAt: 1,
      }),
    };
  };
  let receive: (raw: string) => void = () => {};
  let drop: () => void = () => {};
  let attached = Promise.withResolvers<void>();
  const controls: { kind: string; args: object }[] = [];
  const close = vi.fn(async () => {});
  mock.open.mockImplementation(async () => ({
    close,
    send: async () => {},
    control: vi.fn(async (raw: string) => {
      controls.push(JSON.parse(raw));
    }),
    closed: (fn: () => void) => {
      drop = fn;
      return { remove: vi.fn() };
    },
    messages: (fn: typeof receive) => {
      receive = fn;
      attached.resolve();
      return { remove: vi.fn() };
    },
  }));
  mock.uuid.mockImplementation(() => "id");
  openLiveCall(address);
  changeLiveCall({ confirmed: true });
  const feedback = { phase: vi.fn(), transcript: vi.fn(), level: vi.fn(), failed: vi.fn() };
  const mount = vi.fn();
  const conversation = runLiveConversation(address, feedback, mount);
  // The media document of the latest attempt.
  const media = (event: object) => mount.mock.calls.findLast(([peer]) => peer)![0].receive(JSON.stringify(event));
  return {
    feedback,
    mount,
    conversation,
    controls,
    close,
    media,
    drop: () => drop(),
    frame: (seq: number, payload: object, sessionId?: string) =>
      receive(JSON.stringify(v2Frame(seq, payload, sessionId))),
    mounted: () => vi.waitFor(() => expect(mount.mock.calls.filter(([peer]) => peer).length).toBeGreaterThan(0)),
    async attach() {
      await vi.waitFor(() => expect(mount).toHaveBeenCalled());
      media({ offer: "offer-sdp" });
      await attached.promise;
      attached = Promise.withResolvers<void>();
    },
    nextAttach: () => attached.promise,
  };
}

it("lets the host be the only consumer of speech in a v2 session", async () => {
  const h = callV2();
  await h.attach();
  expect(mock.asked).toEqual(["http://pen.invalid/api/speech/live/v2/capabilities"]);
  expect(mock.open).toHaveBeenCalledWith(expect.anything(), "/ws/speech/live/v2/v2-1", expect.anything());
  expect(JSON.parse(mock.bodies[0]!)).toMatchObject({ targetRef: "thread:thread" });
  h.frame(1, {
    kind: "caption",
    turnId: "t1",
    role: "user",
    segmentId: "s1",
    utteranceId: "u1",
    rev: 1,
    op: "final",
    text: "테스트 스레드 하나 열어줘",
  });
  expect(h.feedback.transcript).toHaveBeenCalledWith(expect.objectContaining({ kind: "frame" }));
  // No legacy session and no thread turn: the same words are never consumed twice.
  expect(mock.posts).toEqual(["/api/speech/live/v2/sessions"]);
  expect(mock.send).not.toHaveBeenCalled();
  expect(mock.audio.capture).not.toHaveBeenCalled();
  h.conversation.dispose();
});

it("addresses a bot call by the bot tab on screen", async () => {
  const h = callV2({ ...target, botId: "openbot" });
  await h.attach();
  expect(JSON.parse(mock.bodies[0]!)).toMatchObject({ targetRef: "bot:openbot:thread:thread" });
  h.conversation.dispose();
});

it.each([
  ["unset", undefined],
  ["0", "0"],
  ["empty", ""],
])("never asks for v2 unless the build turns it on (switch %s), even when the computer offers it", async (_name, value) => {
  if (value !== undefined) process.env.EXPO_PUBLIC_LIVE_V2 = value;
  mock.v2Capabilities = { ...v2Offer, canType: true, workScopes: [] };
  const h = connect();
  await h.first.promise;
  expect(mock.asked).toEqual(["http://pen.invalid/api/speech/live/capabilities"]);
  expect(mock.posts.some((path) => path.includes("/v2/"))).toBe(false);
  h.dispose();
});

it.each([
  ["an older computer without the route", { status: 404 }],
  ["a route that takes another method", { status: 405 }],
  ["an unimplemented route", { status: 501 }],
  ["a pairing the computer does not offer v2 to", { status: 403 }],
  ["a failing route", { status: 500 }],
  ["a body that is not JSON", { status: 200, unreadable: true }],
  ["a body that is not a descriptor", { status: 200, body: { liveV2: v2Offer } }],
  ["a descriptor without this phone's transport", { status: 200, body: { ...v2Offer, transports: ["gemini_pcm"] } }],
  [
    "a descriptor that says v2 is unavailable",
    { status: 200, body: { ...v2Offer, unavailableReason: "transport_unavailable" } },
  ],
])("keeps the v1 routes for %s", async (_name, reply) => {
  process.env.EXPO_PUBLIC_LIVE_V2 = "1";
  mock.v2Reply = reply;
  const h = connect();
  await h.first.promise;
  expect(mock.asked).toEqual([
    "http://pen.invalid/api/speech/live/v2/capabilities",
    "http://pen.invalid/api/speech/live/capabilities",
  ]);
  expect(mock.posts.some((path) => path.includes("/v2/"))).toBe(false);
  expect(h.feedback.failed).not.toHaveBeenCalled();
  h.dispose();
});

it("still reports the v1 route's own refusal after v2 discovery was refused", async () => {
  process.env.EXPO_PUBLIC_LIVE_V2 = "1";
  mock.v2Reply = { status: 403 };
  mock.v1Status = 403;
  const h = connect();
  await vi.waitFor(() => expect(h.feedback.failed).toHaveBeenCalledWith("not_allowed"));
  expect(h.feedback.failed).toHaveBeenCalledOnce();
  expect(mock.posts).toEqual([]);
  expect(mock.audio.capture).not.toHaveBeenCalled();
});

it("ends as unreachable when v2 discovery cannot be sent, without trying another route", async () => {
  process.env.EXPO_PUBLIC_LIVE_V2 = "1";
  mock.v2Reply = { throws: true };
  const h = connect();
  await vi.waitFor(() => expect(h.feedback.failed).toHaveBeenCalledWith("host_offline"));
  expect(mock.asked).toEqual(["http://pen.invalid/api/speech/live/v2/capabilities"]);
  expect(mock.posts).toEqual([]);
});

it("checks the call again before it falls back from v2 discovery", async () => {
  process.env.EXPO_PUBLIC_LIVE_V2 = "1";
  const asked = Promise.withResolvers<void>();
  const answer = Promise.withResolvers<void>();
  mock.onAsk = () => {
    asked.resolve();
    return answer.promise;
  };
  const h = connect();
  await asked.promise;
  mock.permitted = false;
  answer.resolve();
  await vi.waitFor(() => expect(h.feedback.failed).toHaveBeenCalledWith("not_allowed"));
  expect(mock.asked).toEqual(["http://pen.invalid/api/speech/live/v2/capabilities"]);
  expect(mock.audio.capture).not.toHaveBeenCalled();
});

it("ends a v2 call the computer closed for a moved scope as a drop, and does not restart it", async () => {
  const h = callV2();
  await h.attach();
  h.media({ connected: true });
  expect(h.feedback.phase).toHaveBeenLastCalledWith("listening");
  h.frame(1, { kind: "closed", code: "scope_changed", recoverable: false });
  await vi.waitFor(() => expect(h.feedback.failed).toHaveBeenCalledWith("disconnected"));
  expect(h.feedback.failed).toHaveBeenCalledOnce();
  expect(h.feedback.phase).not.toHaveBeenCalledWith("reconnecting");
  expect(mock.posts).toEqual(["/api/speech/live/v2/sessions"]);
  expect(mock.asked.some((url) => !url.includes("/v2/"))).toBe(false);
});

it("starts one fresh v2 session after an established one silently drops", async () => {
  const h = callV2();
  await h.attach();
  h.media({ connected: true });
  h.drop();
  await vi.waitFor(() => expect(h.feedback.phase).toHaveBeenCalledWith("reconnecting"));
  await vi.waitFor(() => expect(h.mount.mock.calls.filter(([peer]) => peer)).toHaveLength(2));
  h.media({ offer: "offer-sdp-2" });
  await h.nextAttach();
  expect(mock.posts).toEqual(["/api/speech/live/v2/sessions", "/api/speech/live/v2/sessions"]);
  expect(mock.open).toHaveBeenLastCalledWith(expect.anything(), "/ws/speech/live/v2/v2-2", expect.anything());
  expect(h.controls.some((control) => control.kind === "select_scope")).toBe(false);
  expect(h.feedback.failed).not.toHaveBeenCalled();
  h.conversation.dispose();
});

it("uses composable speech on a phone without WebRTC, decided before any offer", async () => {
  process.env.EXPO_PUBLIC_LIVE_V2 = "1";
  mock.v2Capabilities = v2Offer;
  // The v1 realtime route is offered too; the same media document would answer the same.
  mock.capabilities = {
    consumerOauthProxyingAllowed: false,
    transports: [
      { transport: "codex_webrtc_v3_byos", authPolicy: "official_app_server_only", available: true },
    ],
  };
  const h = connect();
  await vi.waitFor(() => expect(h.mount.mock.calls.some(([peer]) => peer)).toBe(true));
  h.mount.mock.calls.find(([peer]) => peer)![0].receive(JSON.stringify({ unsupported: true }));
  await h.first.promise;
  expect(mock.asked).toEqual([
    "http://pen.invalid/api/speech/live/v2/capabilities",
    "http://pen.invalid/api/speech/live/capabilities",
  ]);
  expect(h.mount.mock.calls.filter(([peer]) => peer)).toHaveLength(1);
  expect(mock.posts.some((path) => path.includes("/v2/"))).toBe(false);
  expect(h.feedback.failed).not.toHaveBeenCalled();
  h.dispose();
});

it("never moves an established v2 call to another route", async () => {
  const h = callV2();
  await h.attach();
  h.media({ connected: true });
  h.drop();
  await vi.waitFor(() => expect(h.mount.mock.calls.filter(([peer]) => peer)).toHaveLength(2));
  h.media({ unsupported: true });
  await vi.waitFor(() => expect(h.feedback.failed).toHaveBeenCalledWith("disconnected"));
  expect(h.feedback.failed).toHaveBeenCalledOnce();
  expect(mock.asked.some((url) => !url.includes("/v2/"))).toBe(false);
  expect(mock.audio.capture).not.toHaveBeenCalled();
});

it("does not reroute a refused v2 start", async () => {
  process.env.EXPO_PUBLIC_LIVE_V2 = "1";
  mock.v2Capabilities = v2Offer;
  mock.start = { status: 403, body: JSON.stringify({ code: "not_allowed", recoverable: false }) };
  openLiveCall(target);
  changeLiveCall({ confirmed: true });
  const feedback = { phase: vi.fn(), transcript: vi.fn(), level: vi.fn(), failed: vi.fn() };
  const mount = vi.fn();
  runLiveConversation(target, feedback, mount);
  await vi.waitFor(() => expect(mount).toHaveBeenCalled());
  mount.mock.calls[0]![0].receive(JSON.stringify({ offer: "offer-sdp" }));
  await vi.waitFor(() => expect(feedback.failed).toHaveBeenCalledWith("not_allowed"));
  expect(mock.posts).toEqual(["/api/speech/live/v2/sessions"]);
  expect(mock.asked.some((url) => !url.includes("/v2/"))).toBe(false);
  expect(mock.open).not.toHaveBeenCalled();
});

it("starts a fresh v2 session for another thread instead of moving the running one", async () => {
  const h = callV2();
  await h.attach();
  h.media({ connected: true });
  const other = { ...target, threadId: ThreadId.make("other"), title: "Other" };
  viewLiveThread(other);
  // The switch ends the old session with its own stop; nothing asks the host to rebind it.
  await vi.waitFor(() => expect(h.close).toHaveBeenCalledOnce());
  expect(h.controls.map((control) => control.kind)).toEqual(["stop"]);
  changeLiveCall({ confirmed: true });
  const feedback = { phase: vi.fn(), transcript: vi.fn(), level: vi.fn(), failed: vi.fn() };
  const mount = vi.fn();
  const next = runLiveConversation(other, feedback, mount);
  await vi.waitFor(() => expect(mount).toHaveBeenCalled());
  mount.mock.calls[0]![0].receive(JSON.stringify({ offer: "offer-sdp" }));
  await h.nextAttach();
  expect(mock.bodies.map((body) => JSON.parse(body).targetRef)).toEqual(["thread:thread", "thread:other"]);
  expect(mock.open).toHaveBeenLastCalledWith(expect.anything(), "/ws/speech/live/v2/v2-2", expect.anything());
  expect(h.controls.some((control) => control.kind === "select_scope")).toBe(false);
  expect(h.feedback.failed).not.toHaveBeenCalled();
  next.dispose();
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
