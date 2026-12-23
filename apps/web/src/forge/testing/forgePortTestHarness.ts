import type { ClientFrame, HostFrame } from "@goat2/contracts-rs";
import { HostClient } from "../../host/client.ts";
import { memoryStorage } from "../../host/outbox.ts";
import type { ConnectionState, Transport } from "../../host/transport.ts";

export function makeHarness() {
  const sent: ClientFrame[] = [];
  let frameCb: ((frame: HostFrame) => void) | null = null;
  let stateCb: ((state: ConnectionState) => void) | null = null;
  const transport: Transport = {
    send(frame) { sent.push(frame); },
    onFrame(cb) { frameCb = cb; return () => { frameCb = null; }; },
    onState(cb) { stateCb = cb; return () => { stateCb = null; }; },
    close() {},
  } as Omit<Transport, "state"> as Transport;
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null } as unknown as ConstructorParameters<typeof HostClient>[1]);
  return {
    client,
    sent,
    open: () => stateCb?.("open"),
    close: () => stateCb?.("closed"),
    emit: (frame: HostFrame) => frameCb?.(frame),
  };
}
