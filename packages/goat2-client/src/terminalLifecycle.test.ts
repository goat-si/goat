import { describe, expect, it } from "vitest";
import {
  acceptsTerminalInput,
  terminalUxState,
  type TerminalUxInput,
} from "./terminalLifecycle.ts";

const base: TerminalUxInput = { spawnPending: false, hostReach: "online", status: "running", everLive: true, exitCode: null, signal: null };

describe("terminalUxState", () => {
  it("keeps an exit final while the host is unreachable, but shows host_offline on stream error while offline", () => {
    expect(terminalUxState({ ...base, status: "exited", exitCode: 0, hostReach: "offline" })).toBe("exited_ok");
    expect(terminalUxState({ ...base, status: "exited", exitCode: 3, hostReach: "reconnecting" })).toBe("exited_error");
    expect(terminalUxState({ ...base, status: "error", hostReach: "offline" })).toBe("host_offline");
  });
});

describe("acceptsTerminalInput", () => {
  it("takes keystrokes only while live (a frozen buffer never queues blind input)", () => {
    expect(acceptsTerminalInput("live")).toBe(true);
    for (const state of ["spawning", "reconnecting", "exited_ok", "exited_error", "host_offline"] as const) {
      expect(acceptsTerminalInput(state)).toBe(false);
    }
  });
});
