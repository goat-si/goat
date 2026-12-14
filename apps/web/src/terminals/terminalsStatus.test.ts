import { describe, expect, it } from "vitest";
import { filterCounts, groupTerminals, matchesFilter, terminalStatus, type TerminalListItem, type TerminalStatusFacts } from "./terminalsStatus.ts";

const live: TerminalStatusFacts = { live: true, status: "running", exitCode: null, signal: null, commandRunning: false, lastActivityAt: null, needsYou: false, machineOffline: false };

describe("terminal status", () => {
  it("files a quiet shell as idle and a running command as working", () => {
    expect(terminalStatus(live)).toBe("idle");
    expect(terminalStatus({ ...live, commandRunning: true })).toBe("working");
  });

  it("puts the person's attention first: Needs-you events and OSC 7501 blocked", () => {
    expect(terminalStatus({ ...live, needsYou: true, commandRunning: true })).toBe("needs_you");
    expect(terminalStatus({ ...live, programState: { state: "blocked", blockedKind: "permission" } })).toBe("needs_you");
  });

  it("lets OSC 7501 program state decide over the shell's command flag", () => {
    expect(terminalStatus({ ...live, programState: { state: "working" } })).toBe("working");
    expect(terminalStatus({ ...live, commandRunning: true, programState: { state: "done" } })).toBe("idle");
    expect(terminalStatus({ ...live, programState: { state: "error" } })).toBe("error");
  });

  it("separates clean exits, failed exits and offline machines", () => {
    expect(terminalStatus({ ...live, live: false, status: "exited", exitCode: 0 })).toBe("exited");
    expect(terminalStatus({ ...live, live: false, status: "exited", exitCode: 2 })).toBe("error");
    expect(terminalStatus({ ...live, status: "exited", signal: 9 })).toBe("error");
    expect(terminalStatus({ ...live, machineOffline: true, needsYou: true })).toBe("offline");
  });

  it("Needs you shows failures too; Idle shows only quiet live shells", () => {
    expect(matchesFilter("error", "needs_you")).toBe(true);
    expect(matchesFilter("exited", "idle")).toBe(false);
    expect(matchesFilter("offline", "all")).toBe(true);
  });
});

describe("terminal grouping", () => {
  const item = (key: string, machineId: string, status: TerminalListItem["status"], text = key): TerminalListItem => ({
    key, machineId, machineName: machineId === "local" ? "This machine" : machineId, status, searchText: text,
  });
  const items = [
    item("1", "studio", "idle", "api server"),
    item("2", "local", "working", "web dev"),
    item("3", "local", "needs_you", "codex review"),
    item("4", "linux", "exited", "migrate"),
    item("5", "local", "idle", "notes"),
  ];

  it("groups this machine first, others by name, and sorts by status keeping the given order inside a status", () => {
    const groups = groupTerminals(items, "all", "");
    expect(groups.map((g) => g.machineId)).toEqual(["local", "linux", "studio"]);
    expect(groups[0]!.items.map((i) => i.key)).toEqual(["3", "2", "5"]);
  });

  it("filters by pill and by every word of the search, and counts each pill over the searched list", () => {
    expect(groupTerminals(items, "idle", "").flatMap((g) => g.items.map((i) => i.key))).toEqual(["5", "1"]);
    expect(groupTerminals(items, "all", "ser API").flatMap((g) => g.items.map((i) => i.key))).toEqual(["1"]);
    expect(filterCounts(items, "")).toEqual({ all: 5, needs_you: 1, working: 1, idle: 2 });
    expect(filterCounts(items, "web")).toEqual({ all: 1, needs_you: 0, working: 1, idle: 0 });
  });
});
