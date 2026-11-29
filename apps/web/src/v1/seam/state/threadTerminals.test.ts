import { ThreadId } from "@goat/contracts";
import { expect, it } from "vitest";
import { HostClient } from "../../../host/client.ts";
import { memoryStorage } from "../../../host/outbox.ts";
import type { ConnectionState, Transport } from "../../../host/transport.ts";
import type { ClientFrame, HostFrame } from "../../../host/wire.ts";
import { terminalOutputReplay } from "../../packages/client-runtime/src/state/terminalSession";
import { appAtomRegistry } from "../../rpc/atomRegistry";
import { GOAT2_ENVIRONMENT_ID } from "../goat2/environment";
import { installTerminalHost, setTerminalsVisible, terminalEnvironment } from "./terminal";
import { threadTerminals } from "./threadTerminals";

// P3-T panel move: the two invariants the drawer <-> right-panel move rests on.

function host() {
  const sent: ClientFrame[] = [];
  const receivers = new Set<(frame: HostFrame) => void>();
  const states = new Set<(state: ConnectionState) => void>();
  const transport: Transport = {
    state: "open",
    send: (frame) => { sent.push(frame); },
    onFrame(receive) {
      receivers.add(receive);
      return () => { receivers.delete(receive); };
    },
    onState(listener) {
      states.add(listener);
      return () => { states.delete(listener); };
    },
    close: () => {},
  };
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const emit = (frame: HostFrame) => { for (const receive of receivers) receive(frame); };
  const setState = (state: ConnectionState) => {
    (transport as { state: ConnectionState }).state = state;
    for (const listener of states) listener(state);
  };
  return { client, sent, emit, setState, removeHost: installTerminalHost(client) };
}

const microtasks = () => new Promise<void>((resolve) => queueMicrotask(() => queueMicrotask(resolve)));
// The atom registry drops an idle attach atom (setIdleTTL(0)) on its next timer turn.
const idleTurn = () => new Promise<void>((resolve) => setTimeout(resolve, 0));

it("publishes a terminal's output only while some owner shows that terminal", () => {
  const { sent, emit, removeHost } = host();
  const threadId = ThreadId.make("t-owners");
  const atom = terminalEnvironment.attach({ environmentId: GOAT2_ENVIRONMENT_ID, input: { threadId, terminalId: "t2" } });
  const unmount = appAtomRegistry.mount(atom);
  try {
    const subId = sent.find((frame) => frame.type === "subscribe_terminal")!.subId!;
    const replay = () => {
      const result = appAtomRegistry.get(atom);
      return result._tag === "Success" ? terminalOutputReplay(result.value.output) : "";
    };
    const output = (position: number, data: string) =>
      emit({ type: "terminal_output", subId, terminalId: "t2", cursor: { epoch: 1, position }, data });
    // The drawer shows the thread's other terminal: t2 (moved to a tab that is not shown) stays unpainted.
    setTerminalsVisible(threadId, "drawer", ["t1"]);
    output(5, "first");
    expect(replay()).toBe("");
    // The tab that holds t2 is shown: the buffered output is published at once, later output as it comes.
    setTerminalsVisible(threadId, "panel", ["t2"]);
    expect(replay()).toBe("first");
    output(11, " second");
    expect(replay()).toBe("first second");
    setTerminalsVisible(threadId, "panel", []);
    output(16, " third");
    expect(replay()).toBe("first second");
  } finally {
    unmount();
    setTerminalsVisible(threadId, "drawer", []);
    removeHost();
  }
});

it("keeps a listed terminal's host watch through a release and acquire in the same task", async () => {
  const { client, sent, emit, removeHost } = host();
  const threadId = ThreadId.make("t-registry");
  const registry = threadTerminals(client, threadId);
  try {
    const release = registry.acquire();
    const list = sent.find((frame) => frame.type === "terminal_list")!;
    emit({ type: "command_result", reqId: list.reqId!, ok: true, value: { terminals: [
      { terminalId: "t2", threadId, cwd: "/repo", argv: [], title: "zsh", cols: 80, rows: 24, live: true },
    ] } });
    await microtasks();
    const subscriptions = () => sent.filter((frame): frame is Extract<ClientFrame, { type: "subscribe_terminal" }> =>
      frame.type === "subscribe_terminal" && frame.terminalId === "t2");
    const unsubscribes = () => sent.filter((frame): frame is Extract<ClientFrame, { type: "unsubscribe" }> => frame.type === "unsubscribe");
    expect(subscriptions()).toHaveLength(1);

    // The drawer unmounts in the same commit as the panel tab that takes its terminal mounts.
    release();
    const next = registry.acquire();
    await microtasks();
    await idleTurn();
    expect(unsubscribes()).toHaveLength(0);
    expect(subscriptions()).toHaveLength(1);
    expect(sent.filter((frame) => frame.type === "terminal_list")).toHaveLength(1);

    next();
    await microtasks();
    await idleTurn();
    expect(unsubscribes().map((frame) => frame.subId)).toEqual([subscriptions()[0]!.subId]);
  } finally {
    removeHost();
  }
});

const reqIdOf = (frame: ClientFrame | undefined) => (frame as { reqId: string }).reqId;
const summary = (threadId: ThreadId, terminalId: string) =>
  ({ terminalId, threadId, cwd: "/repo", argv: [], title: "zsh", cols: 80, rows: 24, live: true });

it("keeps a terminal opened while a release and re-acquire restarted the list, and applies that list", async () => {
  const { client, sent, emit, removeHost } = host();
  const threadId = ThreadId.make("t-relist-open");
  const registry = threadTerminals(client, threadId);
  const answer = (frame: ClientFrame | undefined, value: unknown) =>
    emit({ type: "command_result", reqId: reqIdOf(frame), ok: true, value } as HostFrame);
  const lists = () => sent.filter((frame) => frame.type === "terminal_list");
  let release = registry.acquire();
  try {
    answer(lists()[0], { terminals: [summary(threadId, "t1")] });
    await microtasks();
    expect(registry.getState().listRevision).toBe(1);
    const placed: string[] = [];
    const launched = registry.launch("/repo", "panel", ({ terminalId }) => placed.push(terminalId));
    const open = sent.find((frame) => frame.type === "terminal_open");
    // Every user lets go and one comes back while terminal_open is pending: the registry restarts with a new list.
    release();
    await microtasks();
    release = registry.acquire();
    expect(lists()).toHaveLength(2);
    answer(open, { threadId, terminal: summary(threadId, "t2") });
    await launched;
    expect(placed).toEqual(["t2"]);
    // The list was taken before the host had t2; the registry still lists both and counts the list result.
    answer(lists()[1], { terminals: [summary(threadId, "t1")] });
    await microtasks();
    expect(registry.getState().summaries?.map(({ terminalId }) => terminalId)).toEqual(["t1", "t2"]);
    expect(registry.getState().listRevision).toBe(1);
  } finally {
    release();
    await microtasks();
    removeHost();
  }
});

it("drops a terminal this client closed while a list was in flight, and scopes failures to the place that asked", async () => {
  const { client, sent, emit, setState, removeHost } = host();
  const threadId = ThreadId.make("t-relist-close");
  const registry = threadTerminals(client, threadId);
  const lists = () => sent.filter((frame) => frame.type === "terminal_list");
  const release = registry.acquire();
  try {
    emit({ type: "command_result", reqId: lists()[0]!.reqId!, ok: true, value: { terminals: [summary(threadId, "t1"), summary(threadId, "t2")] } });
    await microtasks();
    // A failed close is reported to the drawer only.
    const failed = registry.close("t1", "drawer", () => {});
    emit({ type: "command_result", reqId: reqIdOf(sent.at(-1)), ok: false, error: { code: "internal", message: "nope" } } as HostFrame);
    await failed;
    expect(registry.getState().errors).toEqual({ drawer: "nope", panel: null });
    // Reconnect: a new list goes out, then the panel closes t2 before that list answers with it.
    setState("closed");
    setState("open");
    expect(lists()).toHaveLength(2);
    const closed = registry.close("t2", "panel", () => {});
    emit({ type: "command_result", reqId: reqIdOf(sent.at(-1)), ok: true, value: { accepted: true } });
    await closed;
    emit({ type: "command_result", reqId: lists()[1]!.reqId!, ok: true, value: { terminals: [summary(threadId, "t1"), summary(threadId, "t2")] } });
    await microtasks();
    expect(registry.getState().summaries?.map(({ terminalId }) => terminalId)).toEqual(["t1"]);
    expect(registry.getState().listRevision).toBe(2);
    expect(registry.getState().errors).toEqual({ drawer: "nope", panel: null });
  } finally {
    release();
    await microtasks();
    removeHost();
  }
});
