import { describe, expect, it } from "vite-plus/test";
import type { SafeGTFn } from "../i18n/safeGT";
import { boardMenuSubtitle, boardWakeBoardId, isBoardWakeText } from "./threadBoardEntry";

describe("Board menu entry and board wakes", () => {
  const gt = ((source: string, values?: { count?: number }) =>
    source.startsWith("{count, plural")
      ? `${values?.count} need${values?.count === 1 ? "s" : ""} you`
      : source.replace("{count}", String(values?.count))) as unknown as SafeGTFn;
  it("summarizes what needs the person, then who is active, and stays quiet at zero", () => {
    expect(boardMenuSubtitle({ needsYou: 0, active: 0 }, gt)).toBeUndefined();
    expect(boardMenuSubtitle({ needsYou: 1, active: 0 }, gt)).toBe("1 needs you");
    expect(boardMenuSubtitle({ needsYou: 0, active: 3 }, gt)).toBe("3 active");
    expect(boardMenuSubtitle({ needsYou: 2, active: 3 }, gt)).toBe("2 need you · 3 active");
  });
  it("reads only the host's board wake prefix", () => {
    expect(isBoardWakeText("[board wake] Board brd_1 has event 4 for you. Read it with board.read.")).toBe(true);
    expect(isBoardWakeText("please check the [board wake] text")).toBe(false);
    expect(isBoardWakeText("[board wake]no space")).toBe(false);
  });
  it("names the board a delivery or waiter wake came from", () => {
    expect(boardWakeBoardId("[board wake] Board brd_t1 has event ev_9 for you. Read it with board.read.")).toBe("brd_t1");
    expect(boardWakeBoardId("[board wake] Your board.wait on board brd_t2 has a matching event after seq 3. Read it with board.read.")).toBe("brd_t2");
    expect(boardWakeBoardId("[board wake] something else")).toBeNull();
  });
});
