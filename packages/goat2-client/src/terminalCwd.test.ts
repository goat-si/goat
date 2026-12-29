import { describe, expect, it } from "vitest";
import {
  applyOsc7,
  decideRemoteSpawn,
  EMPTY_TERMINAL_CWD,
  splitCwd,
} from "./terminalCwd.ts";

describe("applyOsc7", () => {
  it("takes the first report's host as the terminal's own and follows its cwd", () => {
    const first = applyOsc7(EMPTY_TERMINAL_CWD, { host: "Box.", path: "/a" });
    expect(first).toEqual({ originHost: "box", liveCwd: "/a", foreign: false });
    expect(applyOsc7(first, { host: "box", path: "/b" }).liveCwd).toBe("/b");
  });

  it("never lets a nested ssh shell on another host move liveCwd, and recovers when the shell comes back", () => {
    const local = applyOsc7(EMPTY_TERMINAL_CWD, { host: "box", path: "/home/me/repo" });
    const nested = applyOsc7(local, { host: "prod-db", path: "/var/lib" });
    expect(nested).toEqual({ originHost: "box", liveCwd: "/home/me/repo", foreign: true });
    expect(splitCwd(nested, "/spawn")).toBe("/home/me/repo");
    expect(applyOsc7(nested, { host: "box", path: "/home/me" })).toEqual({ originHost: "box", liveCwd: "/home/me", foreign: false });
  });

  it("checks against a known host before any report; a localhost report matches only a localhost origin", () => {
    expect(applyOsc7(EMPTY_TERMINAL_CWD, { host: "other", path: "/x" }, "box")).toEqual({ originHost: "box", liveCwd: null, foreign: true });
    const local = applyOsc7(EMPTY_TERMINAL_CWD, { host: "box", path: "/x" });
    // A nested ssh shell that reports file://localhost/... is on another machine: it never moves liveCwd.
    expect(applyOsc7(local, { host: "localhost", path: "/z" })).toEqual({ originHost: "box", liveCwd: "/x", foreign: true });
    const loopback = applyOsc7(EMPTY_TERMINAL_CWD, { host: "", path: "/a" });
    expect(loopback.originHost).toBe("localhost");
    expect(applyOsc7(loopback, { host: "127.0.0.1", path: "/b" }).liveCwd).toBe("/b");
    expect(applyOsc7(loopback, { host: "box", path: "/c" }).foreign).toBe(true);
  });
});

describe("decideRemoteSpawn", () => {
  it("spawns only on a reachable machine, waits while it wakes or reconnects, and refuses offline (no local fallback)", () => {
    expect(decideRemoteSpawn("online")).toEqual({ action: "spawn" });
    expect(decideRemoteSpawn("waking")).toEqual({ action: "wait", reach: "waking" });
    expect(decideRemoteSpawn("reconnecting")).toEqual({ action: "wait", reach: "reconnecting" });
    expect(decideRemoteSpawn("offline")).toEqual({ action: "refuse", reason: "host_offline" });
  });
});
