import { describe, expect, it } from "vitest";
import { ThreadId } from "@goat2/contracts";
import { scopeThreadRef } from "~/runtime-overrides/client-runtime/environment/index.ts";
import type { TerminalSummary } from "../host/wire.ts";
import { adoptDrawerTerminalIds } from "../state/threadTerminals";
import { selectThreadTerminalUiState, useTerminalUiStateStore } from "../terminalUiStateStore";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { holdMuxTerminal, muxHeldTerminalIds, muxTerminalHoldSubscription } from "./muxHeldTerminals";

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

  it("a pane's hold survives StrictMode's subscribe / unsubscribe / subscribe and never opens the drawer", () => {
    const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("th-strict"));
    const drawer = () => selectThreadTerminalUiState(useTerminalUiStateStore.getState().terminalUiStateByThreadKey, ref);
    const subscribe = muxTerminalHoldSubscription("th-strict", "t7");
    expect(muxTerminalHoldSubscription("th-strict", "t7")).toBe(subscribe);
    const first = subscribe();
    first();
    const second = subscribe();
    expect(muxHeldTerminalIds("th-strict")).toEqual(["t7"]);
    expect(drawer().terminalOpen).toBe(false);
    expect(drawer().terminalIds).not.toContain("t7");
    second();
    expect(muxHeldTerminalIds("th-strict")).toEqual([]);
    expect(drawer().terminalOpen).toBe(false);
  });
});

