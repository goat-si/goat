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
  };
});
vi.mock("react-native", () => ({ AppState: { currentState: "active" } }));
vi.mock("expo", () => ({ requireNativeModule: () => mock.audio }));
vi.mock("expo-audio", () => ({
  requestRecordingPermissionsAsync: async () => ({ granted: true }),
}));
vi.mock("../../lib/uuid", () => ({ uuidv4: mock.uuid }));
vi.mock("../../state/atom-registry", () => ({ appAtomRegistry: mock.registry }));
vi.mock("../../state/session", () => ({
  environmentSession: { sessionStateAtom: () => "scope" },
  readEnvironmentScope: () => mock.permitted,
}));
vi.mock("../../lib/audioSession", () => ({
  acquireAudioSession: () => ({ released: false }),
  activateAudioSession: async () => true,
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
  penAwareFetch: async () => ({ ok: false, status: 404 }),
  uploadPenBody: async ({ path }: { path: string }) =>
    path.endsWith("prewarm") ? { status: 200, body: '{"ready":true}' } : { status: 404, body: "" },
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
  let count = 0;
  mock.uuid.mockImplementation(() => "id-" + ++count);
  mock.open.mockImplementation(async (_paired: object, path: string) => ({
    close,
    send: async () => {},
    closed: () => ({ remove: vi.fn() }),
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
  const feedback = { phase: vi.fn(), caption: vi.fn(), level: vi.fn() };
  const address = bot ? { ...target, botId: "openbot" } : target;
  openLiveCall(address);
  changeLiveCall({ confirmed: true });
  const dispose = runLiveConversation(address, feedback, vi.fn());
  const event = (type: string, text: string) =>
    receive(JSON.stringify({ type, sessionId: "id-1", text }));
  return { first, next, speaking, playback, event, feedback, close, dispose };
}
afterEach(() => {
  endLiveCall();
  mock.messages.length = mock.runs.length = 0;
  mock.permitted = true;
  vi.resetAllMocks();
});

it.each([false, true])(
  "isolates partial captions, dispatches one final and speaks only the matching run, bot=%s",
  async (bot) => {
    const h = connect(bot);
    await h.first.promise;
    h.event("partial", "Still talking");
    expect(h.feedback.caption).toHaveBeenCalledWith("Still talking");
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

it.each(["scope", "mute", "switch", "end"])("discards late speech after %s", async (reason) => {
  const h = connect();
  await h.first.promise;
  if (reason === "scope") {
    mock.permitted = false;
    mock.listeners.get("scope")?.();
  }
  if (reason === "mute") changeLiveCall({ muted: true });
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
      expect(h.feedback.phase).not.toHaveBeenCalledWith("error");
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
