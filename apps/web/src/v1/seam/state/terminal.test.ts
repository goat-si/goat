import { ThreadId } from "@goat/contracts";
import { expect, it } from "vitest";
import { HostClient } from "../../../host/client.ts";
import { memoryStorage } from "../../../host/outbox.ts";
import type { Transport } from "../../../host/transport.ts";
import type { ClientFrame, HostFrame } from "../../../host/wire.ts";
import { terminalOutputReplay } from "../../packages/client-runtime/src/state/terminalSession";
import { appAtomRegistry } from "../../rpc/atomRegistry";
import { GOAT2_ENVIRONMENT_ID } from "../goat2/environment";
import { installTerminalHost, setTerminalVisible, terminalEnvironment } from "./terminal";

it("buffers hidden output and clears the renderer history on either a gap or a reset", () => {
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
  const threadId = ThreadId.make("t-test");
  const terminalId = "t1";
  const removeHost = installTerminalHost(client);
  setTerminalVisible(threadId, true);
  const atom = terminalEnvironment.attach({ environmentId: GOAT2_ENVIRONMENT_ID, input: { threadId, terminalId } });
  const unmount = appAtomRegistry.mount(atom);
  try {
    const subscribe = sent.find((frame) => frame.type === "subscribe_terminal");
    expect(subscribe?.terminalId).toBe(terminalId);
    const emit = (epoch: number, position: number, data: string, flags: { gap?: boolean; reset?: boolean } = {}) => {
      for (const receive of receivers) {
        receive({ type: "terminal_output", subId: subscribe!.subId, terminalId, cursor: { epoch, position }, data, ...flags });
      }
    };
    const replay = () => {
      const result = appAtomRegistry.get(atom);
      if (result._tag !== "Success") throw new Error("Expected an attached terminal");
      return terminalOutputReplay(result.value.output);
    };
    emit(12, 6, "before");
    expect(replay()).toBe("before");
    setTerminalVisible(threadId, false);
    emit(12, 57, "after gap", { gap: true });
    emit(12, 65, " and more");
    expect(replay()).toBe("before");
    setTerminalVisible(threadId, true);
    expect(replay()).toBe("after gap and more");
    emit(13, 3, "new", { reset: true });
    expect(replay()).toBe("new");
  } finally {
    unmount();
    setTerminalVisible(threadId, false);
    removeHost();
  }
});
