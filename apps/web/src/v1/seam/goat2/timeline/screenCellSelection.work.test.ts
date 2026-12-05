import { expect, it, vi } from "vitest";
import { line, item } from "../../../../host/fakeHost.ts";
import type { LogLine } from "../../../../host/wire.ts";
import { extractComputerUseHistory } from "../../components/chat/ComputerUseHistorySection.tsx";
import { screenCellImagesByToolItem } from "./screenCellThumbnails.tsx";

it("keys only relevant completed items once across actual consumers", () => {
  const at = "2026-01-01T00:00:00.000Z";
  function completed(i: number, body: Record<string, unknown> & { type: string }): LogLine {
    return line(i, at, { type: "item.completed", runId: "r", engineLocator: null, item: item("t", "r", `id${i}`, at, body as never) });
  }
  const lines = [
    ...Array.from({ length: 500 }, (_, i) => completed(i, { type: "assistant_message", text: "noise" })),
    completed(501, { type: "dynamic_tool", toolName: "goat_screen_run", server: null, arguments: null, output: null, success: true }),
    completed(502, { type: "screen_cell", cellStatus: "completed", action: "observe", durationMs: 1, images: [] }),
  ];
  const stringify = vi.spyOn(JSON, "stringify");
  try {
    extractComputerUseHistory(lines);
    screenCellImagesByToolItem(lines);
    const keys = stringify.mock.calls.filter(([value]) => Array.isArray(value) && value.length === 2 &&
      typeof value[0] === "string" && typeof value[1] === "string");
    expect(keys).toHaveLength(2);
  } finally {
    stringify.mockRestore();
  }
});
