import { describe, expect, it } from "vitest";
import { HostClient } from "./client.ts";
import { memoryStorage } from "./outbox.ts";
import type { ClientFrame, HostFrame } from "./wire.ts";
import type { ConnectionState, Transport } from "./transport.ts";

class ScriptedTransport implements Transport {
  state: ConnectionState = "connecting";
  sent: ClientFrame[] = [];
  private frames = new Set<(f: HostFrame) => void>();
  private states = new Set<(s: ConnectionState) => void>();

  send(frame: ClientFrame) {
    this.sent.push(frame);
  }
  onFrame(cb: (f: HostFrame) => void) {
    this.frames.add(cb);
    return () => {
      this.frames.delete(cb);
    };
  }
  onState(cb: (s: ConnectionState) => void) {
    this.states.add(cb);
    return () => {
      this.states.delete(cb);
    };
  }
  open() {
    this.state = "open";
    for (const cb of this.states) cb("open");
  }
  emit(frame: HostFrame) {
    for (const cb of this.frames) cb(frame);
  }
  close() {
    this.state = "closed";
    for (const cb of this.states) cb("closed");
  }
}

describe("HostClient computer_use_state", () => {
  it("handles live unscoped computer_use_state pushes and stop/resume transitions without dropping frames", () => {
    const t = new ScriptedTransport();
    const client = new HostClient(t, { outbox: memoryStorage(), cache: null, demo: null });
    t.open();
    try {
      expect(client.getSnapshot().computerUseState).toEqual({
        emergencyStopped: false,
        reason: null,
        stoppedAt: null,
      });

      const events: Array<string | null> = [];
      const onStop = (ev: Event) => {
        events.push((ev as CustomEvent<{ reason: string | null }>).detail.reason);
      };
      if (typeof window !== "undefined") {
        window.addEventListener("goat2:cua-emergency-stop", onStop);
      }

      try {
        t.emit({
          type: "computer_use_state",
          emergencyStopped: true,
          reason: "user_escape",
          stoppedAt: 1733132500000,
        });
        expect(client.getSnapshot().computerUseState).toEqual({
          emergencyStopped: true,
          reason: "user_escape",
          stoppedAt: 1733132500000,
        });
        if (typeof window !== "undefined") {
          expect(events).toEqual(["user_escape"]);
        }

        // Duplicate emergency-stopped push keeps state without re-firing the false->true transition event.
        t.emit({
          type: "computer_use_state",
          emergencyStopped: true,
          reason: "user_escape",
          stoppedAt: 1733132500000,
        });
        if (typeof window !== "undefined") {
          expect(events).toEqual(["user_escape"]);
        }

        // Live resume push clears emergency stop.
        t.emit({
          type: "computer_use_state",
          emergencyStopped: false,
        });
        expect(client.getSnapshot().computerUseState).toEqual({
          emergencyStopped: false,
          reason: null,
          stoppedAt: null,
        });
      } finally {
        if (typeof window !== "undefined") {
          window.removeEventListener("goat2:cua-emergency-stop", onStop);
        }
      }
    } finally {
      client.close();
    }
  });
});
