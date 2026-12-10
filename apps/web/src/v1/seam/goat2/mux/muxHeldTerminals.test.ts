import { describe, expect, it } from "vitest";
import type { TerminalSummary } from "../../../../host/wire.ts";
import { adoptDrawerTerminalIds } from "../../state/threadTerminals";
import { holdMuxTerminal, muxHeldTerminalIds } from "./muxHeldTerminals";

const summary = (terminalId: string, live = true) => ({ terminalId, threadId: "th", cwd: "/", argv: [], title: terminalId, cols: 80, rows: 24, live }) as unknown as TerminalSummary;

describe("terminals held by Space panes", () => {
  it("counts holds so a pane remounting in one commit keeps the terminal", () => {
    const first = holdMuxTerminal("th", "t1");
    const second = holdMuxTerminal("th", "t1");
    first();
    expect(muxHeldTerminalIds("th")).toEqual(["t1"]);
    second();
    second();
    expect(muxHeldTerminalIds("th")).toEqual([]);
  });

  it("keeps a held live terminal out of the drawer's adoption, so one PTY has one view", () => {
    const release = holdMuxTerminal("th", "t2");
    const panelIds = new Set(muxHeldTerminalIds("th"));
    expect(adoptDrawerTerminalIds(["t1"], [summary("t1"), summary("t2")], panelIds)).toEqual(["t1"]);
    release();
    expect(adoptDrawerTerminalIds(["t1"], [summary("t1"), summary("t2")], new Set(muxHeldTerminalIds("th")))).toEqual(["t1", "t2"]);
  });
});

