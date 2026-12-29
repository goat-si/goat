import { HostClient } from "../client.ts";
import { memoryStorage } from "../outbox.ts";
import type { ConnectionState, Transport } from "../transport.ts";
import type { ClientFrame, HostFrame } from "../wire.ts";

// The read-deadline and VCS transports replace their only callback on registration.
function listeners<T>(mode: "single" | "multiple") {
  type Listener = (value: T) => void;
  if (mode === "single") {
    let current: Listener | undefined;
    return {
      add(cb: Listener) { current = cb; return () => { current = undefined; }; },
      emit(value: T) { current?.(value); },
    };
  }
  const callbacks = new Set<Listener>();
  return {
    add(cb: Listener) { callbacks.add(cb); return () => { callbacks.delete(cb); }; },
    emit(value: T) { for (const cb of callbacks) cb(value); },
  };
}

export class ScriptedTransport implements Transport {
  state: ConnectionState;
  readonly sent: ClientFrame[] = [];
  private readonly frames;
  private readonly states;

  constructor(initial: "closed" | "connecting" = "connecting", mode: "single" | "multiple" = "multiple") {
    this.state = initial;
    this.frames = listeners<HostFrame>(mode);
    this.states = listeners<ConnectionState>(mode);
  }

  send(frame: ClientFrame) { this.sent.push(frame); }
  onFrame(cb: (frame: HostFrame) => void) { return this.frames.add(cb); }
  onState(cb: (state: ConnectionState) => void) { return this.states.add(cb); }
  open() { this.state = "open"; this.states.emit("open"); }
  close() { this.state = "closed"; this.states.emit("closed"); }
  emit(frame: HostFrame) { this.frames.emit(frame); }

  sentFrames<T extends ClientFrame["type"]>(type: T) {
    return this.sent.filter((frame): frame is Extract<ClientFrame, { type: T }> => frame.type === type);
  }

  firstFrame<T extends ClientFrame["type"]>(type: T) {
    const frame = this.sent.find((f): f is Extract<ClientFrame, { type: T }> => f.type === type);
    if (!frame) throw new Error(`expected ${type}`);
    return frame;
  }
}

export function connectClient<T extends ScriptedTransport>(transport: T, demo: "test" | null = null) {
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo });
  transport.open();
  return { transport, client };
}
