import { EnvironmentId } from "@goat2/contracts";
import { AsyncResult } from "effect/reactivity";
import { beforeEach, expect, it, vi } from "vite-plus/test";

const state = vi.hoisted(() => ({
  files: new Map<string, string>(),
  write: vi.fn(),
  call: vi.fn(),
  chat: vi.fn<typeof import("../../state/threads").mobileThreadBotChat>(),
  connected: true,
}));

vi.mock("expo-file-system", () => ({
  Paths: { document: "documents" },
  File: class {
    readonly name: string;
    constructor(...parts: string[]) { this.name = parts.at(-1)!; }
    get exists() { return state.files.has(this.name); }
    async text() { return state.files.get(this.name); }
    delete() { state.files.delete(this.name); }
  },
}));
vi.mock("../../lib/atomic-file", () => ({ writeFileAtomically: state.write }));
vi.mock("react", async importOriginal => ({
  ...await importOriginal<typeof import("react")>(),
  useContext: () => ({}),
  useEffect: () => {},
  useState: (initial: unknown) => [initial, vi.fn()],
}));
vi.mock("../../connection/runtime", () => ({ connectionAtomRuntime: {} }));
vi.mock("@goat2/client-runtime/state/runtime", () => ({ createEnvironmentCommand: () => ({}) }));
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: () => state.call }));
vi.mock("../../state/threads", () => ({ mobileThreadBotChat: state.chat }));

const unavailable = { ok: false, unavailable: null,
  message: "The Hub or its bot list changed or is unavailable. Reopen the chat before sending." };
const input = {
  text: "held text", selection: { instanceId: "codex", model: "mini" }, threadProvider: "codex",
  requestId: "hold", clientRequestId: "bot-model-override:run",
};

async function attempt(generation: string | null | undefined, secondary = false) {
  const { useMobileBotModelPolicy } = await import("./useMobileBotModelPolicy");
  const { threadBotChat } = await import("./mobilePoolOwner");
  const { publishPoolReading } = await import("../../state/mobilePoolReadings");
  const environmentId = EnvironmentId.make(secondary ? "secondary" : "hub");
  const threadId = secondary ? "goat2-remote:hub:home" : "home";
  publishPoolReading(environmentId, { session: Symbol(), value: generation ? {
    owner: { v: 1, phase: "ready", clusterId: "cluster", nodeId: "hub", generation,
      rosterRevision: "3", roster: { "a/goat": "mapped" } },
    ...(secondary ? { mainId: "mapped", remoteBots: true } : {}),
  } : generation === null ? null : undefined });
  state.chat.mockImplementation((_, id, thread, owner) => threadBotChat([
    { environmentId: id, primary: true, supportsChannelLedger: true, connected: state.connected },
  ], id, thread, owner));
  return useMobileBotModelPolicy(environmentId, threadId).replyOverride({ ...input, threadId });
}

beforeEach(() => {
  vi.resetModules();
  state.files.clear();
  state.connected = true;
  state.write.mockReset().mockImplementation(async (file: { name: string }, value: string) => {
    state.files.set(file.name, value);
  });
  state.call.mockReset().mockResolvedValue(AsyncResult.success({ ok: true }));
});

it.each(["restart", "route", "both"])("keeps the first reading after a pre-send refusal and %s", async change => {
  state.connected = false;
  expect(await attempt("1", change !== "restart")).toEqual(unavailable);
  expect(state.call).not.toHaveBeenCalled();
  state.connected = true;
  if (change !== "route") vi.resetModules();
  expect(await attempt("2")).toEqual(unavailable);
  expect(state.call).not.toHaveBeenCalled();
  expect(await attempt("1")).toEqual({ ok: true });
  expect(state.call).toHaveBeenCalledOnce();
  expect(state.files.size).toBe(0);
});

it.each(["1", undefined])("persists %s before dispatch and keeps it after a lost answer", async generation => {
  state.call.mockImplementationOnce(async () => {
    expect(state.files.size).toBe(1);
    const [value] = state.files.values();
    expect(JSON.parse(value!)).toEqual(generation ? {
      kind: "owner", owner: { clusterId: "cluster", nodeId: "hub", generation, rosterRevision: "3" },
    } : { kind: "standalone" });
    return AsyncResult.success(null);
  });
  expect((await attempt(generation)).ok).toBe(false);
  vi.resetModules();
  expect(await attempt("2")).toEqual(unavailable);
  expect(state.call).toHaveBeenCalledOnce();
  expect(await attempt(generation)).toEqual({ ok: true });
  expect(state.files.size).toBe(0);
});

it("does not dispatch when persistence fails", async () => {
  state.write.mockRejectedValueOnce(new Error("disk full"));
  expect(await attempt("1")).toEqual(unavailable);
  expect(state.call).not.toHaveBeenCalled();
});

it("keeps an unavailable reading distinct from standalone after restart", async () => {
  expect(await attempt(null)).toEqual(unavailable);
  vi.resetModules();
  expect(await attempt(undefined)).toEqual(unavailable);
  expect(await attempt("1")).toEqual(unavailable);
  expect(state.call).not.toHaveBeenCalled();
});

it("does not replace an unreadable pin", async () => {
  state.connected = false;
  expect(await attempt("1")).toEqual(unavailable);
  const [name] = state.files.keys();
  state.files.set(name!, '{"kind":"owner"}');
  state.connected = true;
  vi.resetModules();
  expect(await attempt("2")).toEqual(unavailable);
  expect(state.call).not.toHaveBeenCalled();
  expect(state.files.get(name!)).toBe('{"kind":"owner"}');
});

it("rechecks the live route after awaiting the durable write", async () => {
  const pending = Promise.withResolvers<void>();
  const writing = Promise.withResolvers<void>();
  state.write.mockImplementationOnce(async (file: { name: string }, value: string) => {
    writing.resolve();
    await pending.promise;
    state.files.set(file.name, value);
  });
  const first = attempt("1");
  await writing.promise;
  expect(state.call).not.toHaveBeenCalled();
  state.connected = false;
  pending.resolve();
  expect(await first).toEqual(unavailable);
  expect(state.call).not.toHaveBeenCalled();
});
