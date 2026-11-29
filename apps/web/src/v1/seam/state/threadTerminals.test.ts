import { ThreadId } from "@goat/contracts";
import { expect, it } from "vitest";
import { HostClient } from "../../../host/client.ts";
import { memoryStorage } from "../../../host/outbox.ts";
import type { Transport } from "../../../host/transport.ts";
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
  const transport: Transport = {
    state: "open",
    send: (frame) => { sent.push(frame); },
    onFrame(receive) {
      receivers.add(receive);
      return () => { receivers.delete(receive); };
    },
    onState: () => () => {},
    close: () => {},
  };
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const emit = (frame: HostFrame) => { for (const receive of receivers) receive(frame); };
  return { client, sent, emit, removeHost: installTerminalHost(client) };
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
