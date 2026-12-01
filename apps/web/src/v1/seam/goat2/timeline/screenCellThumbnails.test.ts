import { describe, expect, it } from "vitest";
// P3-S thumbnails: each completed screen cell's images land on the goat_screen_run row that ran it (v1
// ComputerUseCallApps present + screenRow @916b5ccc1b2), never on another row, and never for a failed cell.
import { line, item } from "../../../../host/fakeHost.ts";
import type { LogLine } from "../../../../host/wire.ts";
import { screenCellImagesByToolItem } from "./screenCellThumbnails.tsx";

const at = (s: number) => new Date(Date.parse("2026-12-01T01:00:00.000Z") + s * 1000).toISOString();
const done = (seq: number, runId: string, body: Record<string, unknown> & { type: string }, start: number, end: number): LogLine => {
  const base = item("t", runId, body.type + seq, at(end), body as never) as Record<string, unknown>;
  return line(seq, at(end), { type: "item.completed", runId, engineLocator: null, item: { ...base, startedAt: at(start), completedAt: at(end), updatedAt: at(end) } as never });
};
const image = (id: string) => ({ attachmentId: id, mimeType: "image/png", width: 32, height: 24, byteLen: 10 });
const call = (seq: number, runId: string, start: number, end: number, toolName = "goat_screen_run") =>
  done(seq, runId, { type: "dynamic_tool", toolName, server: null, arguments: null, output: null, success: true }, start, end);
const cell = (seq: number, runId: string, start: number, end: number, images: unknown[], cellStatus = "completed") =>
  done(seq, runId, { type: "screen_cell", cellStatus, action: "observe", durationMs: 5, images }, start, end);

describe("screenCellImagesByToolItem", () => {
  it("puts each completed cell's images on the screen-run call that contains it", () => {
    const lines = [
      cell(2, "r1", 11, 12, [image("c1.0"), image("c1.1")]),
      call(3, "r1", 10, 13, "mcp__goat__goat_screen_run"),
      cell(5, "r1", 21, 22, [image("c2.0")]),
      call(6, "r1", 20, 23),
      call(7, "r1", 30, 33, "goat_html_render"),
      cell(8, "r1", 31, 32, [image("x.0")]),
    ];
    const map = screenCellImagesByToolItem(lines);
    expect([...map.keys()]).toEqual(["dynamic_tool3", "dynamic_tool6"]);
    expect(map.get("dynamic_tool3")?.map((i) => i.attachmentId)).toEqual(["c1.0", "c1.1"]);
    expect(map.get("dynamic_tool6")?.map((i) => i.attachmentId)).toEqual(["c2.0"]);
  });

  it("shows nothing for a failed cell, another run's call or a call that does not contain the cell", () => {
    const lines = [
      cell(2, "r1", 11, 12, [image("f.0")], "failed"),
      call(3, "r1", 10, 13),
      cell(4, "r2", 21, 22, [image("o.0")]),
      call(5, "r1", 20, 23),
      cell(6, "r1", 41, 42, [image("late.0")]),
      call(7, "r1", 30, 33),
    ];
    expect(screenCellImagesByToolItem(lines).size).toBe(0);
  });

  it("keeps at most four images", () => {
    const lines = [cell(2, "r1", 11, 12, ["a", "b", "c", "d", "e"].map(image)), call(3, "r1", 10, 13)];
    expect(screenCellImagesByToolItem(lines).get("dynamic_tool3")).toHaveLength(4);
  });
});
