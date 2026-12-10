import { describe, expect, it } from "vitest";
import {
  applyOsc7,
  decideRemoteSpawn,
  EMPTY_TERMINAL_CWD,
  homeFromPath,
  isMissingFolderError,
  spawnCwdChain,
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

describe("splitCwd", () => {
  it("uses the verified liveCwd, else the terminal's spawn folder", () => {
    expect(splitCwd(EMPTY_TERMINAL_CWD, "/spawn")).toBe("/spawn");
    expect(splitCwd({ originHost: "box", liveCwd: "/live", foreign: false }, "/spawn")).toBe("/live");
  });
});

describe("spawnCwdChain", () => {
  it("orders requested, project and home folders without repeats", () => {
    expect(spawnCwdChain({ requested: "/home/me/wt/feature", projectCwd: "/home/me/repo", home: null })).toEqual([
      { cwd: "/home/me/wt/feature", step: "requested" },
      { cwd: "/home/me/repo", step: "project" },
      { cwd: "/home/me", step: "home" },
    ]);
    expect(spawnCwdChain({ requested: "/r", projectCwd: "/r", home: "/Users/me" })).toEqual([
      { cwd: "/r", step: "requested" },
      { cwd: "/Users/me", step: "home" },
    ]);
    expect(spawnCwdChain({ requested: null, projectCwd: null, home: null })).toEqual([]);
  });
});

describe("homeFromPath", () => {
  it("finds the home folder of common layouts, else null", () => {
    expect(homeFromPath("/Users/jun/dev/x")).toBe("/Users/jun");
    expect(homeFromPath("/home/lidge")).toBe("/home/lidge");
    expect(homeFromPath("/root/work")).toBe("/root");
    expect(homeFromPath("C:\\Users\\jun\\src")).toBe("C:\\Users\\jun");
    expect(homeFromPath("/srv/app")).toBeNull();
  });
});

describe("isMissingFolderError", () => {
  it("matches the host's missing or non-directory folder refusals only", () => {
    expect(isMissingFolderError("Terminal folder does not exist: /x. Restore the folder at this path before retrying.")).toBe(true);
    expect(isMissingFolderError("Terminal cwd is not a directory: /x")).toBe(true);
    expect(isMissingFolderError("worktree is missing")).toBe(true);
    expect(isMissingFolderError("thread not found")).toBe(false);
    expect(isMissingFolderError(null)).toBe(false);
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
