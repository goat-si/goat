// What the client makes of the host's answers about project servers: the list after a change, and output longer than one read.
import { describe, expect, it } from "vitest";
import type { ProjectServer } from "@goat2/contracts-rs";
import { PROJECT_SERVER_LOG_CHARS, isActiveProjectServer, mergeProjectServerLog, withProjectServers } from "./projectServers.ts";

const server = (serverId: string, status: ProjectServer["status"] = "running"): ProjectServer => ({
  serverId, projectId: "prj_1", name: serverId, url: "http://127.0.0.1:19001/", status, command: "npm run dev", cwd: "/work/app", port: 19001, keepRunning: false, lastUsedAtMs: 1,
});

describe("withProjectServers", () => {
  it("replaces the answered servers in place and adds unknown ones at the end", () => {
    const next = withProjectServers([server("a"), server("b")], [server("a", "stopped"), server("c")]);
    expect(next.map((entry) => [entry.serverId, entry.status])).toEqual([["a", "stopped"], ["b", "running"], ["c", "running"]]);
  });

  it("counts a starting server as active and an ended one not", () => {
    expect((["starting", "running", "stopped", "crashed"] as const).map((status) => isActiveProjectServer(server("a", status)))).toEqual([true, true, false, false]);
  });
});

describe("mergeProjectServerLog", () => {
  it("keeps what the host's tail has already dropped", () => {
    expect(mergeProjectServerLog("one\ntwo\nthree\n", "two\nthree\nfour\n")).toBe("one\ntwo\nthree\nfour\n");
  });

  it("takes the new text of a last line that was still being written", () => {
    expect(mergeProjectServerLog("one\ntwo\nbuild 40%", "two\nbuild 100%\n")).toBe("one\ntwo\nbuild 100%\n");
  });

  it("starts over when nothing connects the two, as after a restart", () => {
    expect(mergeProjectServerLog("old\nrun\n", "new run\n")).toBe("new run\n");
    expect(mergeProjectServerLog("", "first\n")).toBe("first\n");
    expect(mergeProjectServerLog("cleared\n", "")).toBe("");
  });

  it("keeps the lines before one that has outgrown the host's tail", () => {
    const history = "ready\n".repeat(100);
    const line = Array.from({ length: 200 }, (_, index) => "[" + index + "]").join("");
    // The tail starts in the middle of the line that is still being written.
    expect(mergeProjectServerLog(history + line, line.slice(300) + "[200]")).toBe(history + line + "[200]");
  });

  it("does not repeat equal lines", () => {
    const tail = "GET / 200\n".repeat(50);
    expect(mergeProjectServerLog(tail, tail)).toBe(tail);
    expect(mergeProjectServerLog(tail, tail + "GET / 200\n")).toBe(tail + "GET / 200\n");
  });

  it("stays within its limit and drops whole lines from the start", () => {
    const line = (n: number) => "line " + String(n).padStart(8, "0") + "\n";
    const lines = (from: number, to: number) => Array.from({ length: to - from }, (_, index) => line(from + index)).join("");
    let shown = "";
    for (let from = 0; from < 40_000; from += 2_000) shown = mergeProjectServerLog(shown, lines(from, from + 4_000));
    expect(shown.length).toBeLessThanOrEqual(PROJECT_SERVER_LOG_CHARS);
    expect(shown.length).toBeGreaterThan(PROJECT_SERVER_LOG_CHARS - 20);
    expect(shown.startsWith("line ")).toBe(true);
    expect(shown.endsWith(line(41_999))).toBe(true);
    expect(shown).toBe(lines(42_000 - shown.length / line(0).length, 42_000));
  });
});
