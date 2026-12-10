import { describe, expect, it } from "vitest";
import {
  acceptsTerminalInput,
  shouldFoldIdleTerminal,
  spawnSpinnerVisible,
  TERMINAL_IDLE_FOLD_MS,
  terminalSidebarGroup,
  terminalTitle,
  terminalUxState,
  type TerminalUxInput,
} from "./terminalLifecycle.ts";

const base: TerminalUxInput = { spawnPending: false, hostReach: "online", status: "running", everLive: true, exitCode: null, signal: null };

describe("terminalTitle", () => {
  it("prefers a manual title, then the process, then a sanitized OSC title, then shell + folder", () => {
    const input = { manualTitle: "api", processName: "node", oscTitle: "\x1b[1mvim\x1b[0m x", shellName: "/bin/zsh", liveCwd: "/home/me/repo/" };
    expect(terminalTitle(input)).toBe("api");
    expect(terminalTitle({ ...input, manualTitle: "  " })).toBe("node");
    expect(terminalTitle({ ...input, manualTitle: null, processName: null })).toBe("vim x");
    expect(terminalTitle({ ...input, manualTitle: null, processName: null, oscTitle: "\x07" })).toBe("zsh · repo");
    expect(terminalTitle({ manualTitle: null, processName: null, oscTitle: null, shellName: "zsh", liveCwd: null })).toBe("zsh");
    expect(terminalTitle({ manualTitle: null, processName: null, oscTitle: null, shellName: null, liveCwd: "C:\\src\\app" })).toBe("app");
  });
});

describe("terminalUxState", () => {
  it("maps the six states", () => {
    expect(terminalUxState({ ...base, spawnPending: true, status: "starting", everLive: false })).toBe("spawning");
    expect(terminalUxState({ ...base, status: "starting", everLive: false })).toBe("spawning");
    expect(terminalUxState(base)).toBe("live");
    expect(terminalUxState({ ...base, status: "starting" })).toBe("reconnecting");
    expect(terminalUxState({ ...base, hostReach: "reconnecting" })).toBe("reconnecting");
    expect(terminalUxState({ ...base, hostReach: "waking" })).toBe("reconnecting");
    expect(terminalUxState({ ...base, status: "exited", exitCode: 0 })).toBe("exited_ok");
    expect(terminalUxState({ ...base, status: "exited" })).toBe("exited_ok");
    expect(terminalUxState({ ...base, status: "exited", exitCode: 1 })).toBe("exited_error");
    expect(terminalUxState({ ...base, status: "exited", signal: 9 })).toBe("exited_error");
    expect(terminalUxState({ ...base, status: "error" })).toBe("exited_error");
    expect(terminalUxState({ ...base, hostReach: "offline" })).toBe("host_offline");
  });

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

describe("spawnSpinnerVisible", () => {
  it("shows the spinner only after 200ms of spawning", () => {
    expect(spawnSpinnerVisible(1000, 1199)).toBe(false);
    expect(spawnSpinnerVisible(1000, 1200)).toBe(true);
    expect(spawnSpinnerVisible(null, 5000)).toBe(false);
  });
});

describe("idle fold", () => {
  const idle = { state: "live" as const, hasRunningSubprocess: false, lastActivityAt: 0, now: TERMINAL_IDLE_FOLD_MS, openInActiveSpace: false };
  it("folds a live terminal with no running command after 10 minutes quiet, unless the active Space shows it", () => {
    expect(shouldFoldIdleTerminal(idle)).toBe(true);
    expect(shouldFoldIdleTerminal({ ...idle, now: TERMINAL_IDLE_FOLD_MS - 1 })).toBe(false);
    expect(shouldFoldIdleTerminal({ ...idle, hasRunningSubprocess: true })).toBe(false);
    expect(shouldFoldIdleTerminal({ ...idle, openInActiveSpace: true })).toBe(false);
    expect(shouldFoldIdleTerminal({ ...idle, lastActivityAt: null, now: 1 })).toBe(true);
  });

  it("files exited_ok under idle, keeps exited_error and offline machines apart", () => {
    expect(terminalSidebarGroup({ ...idle, state: "exited_ok", now: 1 })).toBe("idle");
    expect(terminalSidebarGroup({ ...idle, state: "exited_error", now: TERMINAL_IDLE_FOLD_MS * 9 })).toBe("active");
    expect(terminalSidebarGroup({ ...idle, state: "host_offline" })).toBe("offline");
    expect(terminalSidebarGroup({ ...idle, now: 1 })).toBe("active");
    expect(terminalSidebarGroup(idle)).toBe("idle");
  });
});
