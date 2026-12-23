// SwitchableTransport (P4-C): one stable Transport for HostClient over an inner transport that can be replaced (an
// endpoint switch, P4-A) without HostClient noticing anything but connection states.
//
// - Generation fencing: every inner transport gets a generation number. Its state, frame and refusal callbacks carry that
//   number and are dropped once a newer inner transport took over (or this transport closed), so a late callback from an
//   old socket never changes the state, folds a frame or reports a refusal.
// - Exactly-once send_input: a send_input frame that cannot be written now (the inner transport is not open yet, or its
//   socket would drop the frame) is held, keyed by clientRequestId, and written once when the current generation opens
//   (OperationalReady). Such a frame never left this page, so writing it later is its first send, not a resend (the
//   outbox's "never resent automatically" rule is about frames that may have reached the host). A frame written in this
//   generation whose command_result has not come back is in flight: another send_input with the same clientRequestId
//   (a double submit, or the outbox flushing a resent entry) is dropped instead of being written twice.
// - A refusal of the current generation clears the cached endpoint at once (endpointCache), so the next start does not
//   dial a host that refused this device, and drops held frames: their outbox entries stay as drafts to resend.
import type { DesktopWakeup } from "./desktopWakeups.ts";
import type { AccessRefusal, ConnectionState, Transport } from "./transport.ts";
import type { ClientFrame, HostFrame } from "./wire.ts";
import { recordSendTrace } from "./sendTrace.ts";

/** The last endpoint that worked, kept by whoever chooses endpoints (P4-A). Cleared at once when the host refuses. */
export interface EndpointCache {
  clear(): void;
}

/** An inner transport that can say whether a frame was written (WebSocketTransport.trySend). */
interface WritableTransport extends Transport {
  trySend?(frame: ClientFrame): boolean;
  wake?(reason: DesktopWakeup): void;
}

export interface SwitchableTransportOptions {
  readonly endpointCache?: EndpointCache | null;
}

type SendInput = Extract<ClientFrame, { type: "send_input" }>;

export class SwitchableTransport implements Transport {
  private inner: WritableTransport | null = null;
  private detach: Array<() => void> = [];
  private generationValue = 0;
  private closed = false;
  private stateValue: ConnectionState = "closed";
  private readonly frameCbs = new Set<(frame: HostFrame) => void>();
  private readonly stateCbs = new Set<(state: ConnectionState) => void>();
  private readonly refusalCbs = new Set<(reason: AccessRefusal) => void>();
  /** send_input frames that never left this page, by clientRequestId, in submit order. */
  private readonly held = new Map<string, SendInput>();
  /** clientRequestId -> reqId of the send_input written in this generation, until its command_result. */
  private readonly inFlight = new Map<string, string>();
  private readonly endpointCache: EndpointCache | null;

  constructor(initial: Transport | null, options: SwitchableTransportOptions = {}) {
    this.endpointCache = options.endpointCache ?? null;
    if (initial) this.attach(initial);
  }

  get state(): ConnectionState {
    return this.stateValue;
  }

  get uploadHttpBase(): string | null {
    return this.inner?.uploadHttpBase ?? null;
  }

  /** The current inner transport's generation; bumps on every switchTo and on close. */
  get generation(): number {
    return this.generationValue;
  }

  /** How many send_input frames wait for the current generation to open. */
  get heldCount(): number {
    return this.held.size;
  }

  /** Only before the first open. Move the pending dial, never a queue, live
   * subscription or a frame callback from the unverified shell. */
  takePendingSocket(): Transport | null {
    if (this.closed || this.state !== "connecting" || this.held.size || this.inFlight.size) return null;
    const socket = this.inner;
    this.inner = null;
    this.retire();
    return socket;
  }

  /** Replace the inner transport (an endpoint switch). The old one is closed and its late callbacks are ignored; frames
   * that never left are written once the new one opens. A connection that was open reports closed first, so HostClient
   * ends that connection's subscriptions and marks what was in flight unconfirmed. */
  switchTo(next: Transport | null): void {
    if (this.closed) {
      next?.close();
      return;
    }
    this.retire();
    if (this.stateValue === "open") this.setState("closed");
    if (next) this.attach(next);
    else this.setState("closed");
  }

  wake(reason: DesktopWakeup): void {
    this.inner?.wake?.(reason);
  }

  getSmoothedRttMs(): number | null {
    return this.inner?.getSmoothedRttMs?.() ?? null;
  }

  reconnectNow(): void {
    if (this.closed) return;
    this.inner?.reconnectNow?.();
  }

  send(frame: ClientFrame): void {
    if (this.closed) return;
    if (frame.type !== "send_input") {
      if (this.stateValue === "open") this.inner?.send(frame);
      return;
    }
    const id = frame.clientRequestId;
    if (this.inFlight.has(id)) {
      recordSendTrace({ clientRequestId: id, stage: "transport_duplicate_dropped" });
      return;
    }
    // A newer copy replaces a held one, written now or held: the older one is never written later as well.
    this.held.delete(id);
    if (this.stateValue === "open" && this.write(frame)) return;
    // Held until the current generation opens; a second submit of the same message replaces the first (one send).
    this.held.set(id, frame);
    recordSendTrace({ clientRequestId: id, stage: "transport_held" });
  }

  onFrame(cb: (frame: HostFrame) => void) { this.frameCbs.add(cb); return () => { this.frameCbs.delete(cb); }; }
  onState(cb: (state: ConnectionState) => void) { this.stateCbs.add(cb); return () => { this.stateCbs.delete(cb); }; }
  onRefusal(cb: (reason: AccessRefusal) => void) { this.refusalCbs.add(cb); return () => { this.refusalCbs.delete(cb); }; }

  close(): void {
    if (this.closed) return;
    this.closed = true;
    this.retire();
    this.held.clear();
    this.stateValue = "closed";
  }

  private attach(next: WritableTransport) {
    const gen = ++this.generationValue;
    this.inner = next;
    const current = () => !this.closed && gen === this.generationValue;
    this.detach = [
      next.onState((state) => { if (current()) this.onInnerState(state); }),
      next.onFrame((frame) => { if (current()) this.onInnerFrame(frame); }),
      ...(next.onRefusal ? [next.onRefusal((reason) => { if (current()) this.onInnerRefusal(reason); })] : []),
    ];
    this.onInnerState(next.state);
  }

  /** Detach and close the current inner transport; nothing it says afterwards counts. */
  private retire() {
    this.generationValue++;
    for (const off of this.detach) off();
    this.detach = [];
    const old = this.inner;
    this.inner = null;
    this.inFlight.clear();
    old?.close();
  }

  private onInnerState(state: ConnectionState) {
    if (state === "open") {
      // OperationalReady for this generation: write what was held, once each, before HostClient hears "open" and
      // flushes its own queue (so a resent entry's frame meets the in-flight guard instead of going out twice).
      for (const [id, frame] of [...this.held]) {
        this.held.delete(id);
        if (!this.write(frame)) {
          this.held.set(id, frame);
          break;
        }
      }
    } else {
      // Whatever was written on the connection that ended has an unknown outcome; HostClient marks it unconfirmed and
      // an explicit Resend may write it again.
      this.inFlight.clear();
    }
    this.setState(state);
  }

  private onInnerFrame(frame: HostFrame) {
    if (frame.type === "command_result" && this.inFlight.size > 0) {
      for (const [id, reqId] of this.inFlight) {
        if (reqId === frame.reqId) {
          this.inFlight.delete(id);
          break;
        }
      }
    }
    for (const cb of this.frameCbs) cb(frame);
  }

  private onInnerRefusal(reason: AccessRefusal) {
    this.endpointCache?.clear();
    this.held.clear();
    for (const cb of this.refusalCbs) cb(reason);
  }

  /** Write one send_input on the current inner transport; false when it would have been dropped. */
  private write(frame: SendInput): boolean {
    const inner = this.inner;
    if (!inner) return false;
    if (inner.trySend) {
      if (!inner.trySend(frame)) return false;
    } else {
      if (inner.state !== "open") return false;
      inner.send(frame);
    }
    this.inFlight.set(frame.clientRequestId, frame.reqId);
    return true;
  }

  private setState(state: ConnectionState) {
    if (state === this.stateValue) return;
    this.stateValue = state;
    for (const cb of this.stateCbs) cb(state);
  }
}
