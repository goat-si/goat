import { describe, expect, it } from "vitest";
// A command's commandActions as older hosts logged them: Codex sends `"path": ""` for an `rg` without a directory
// (captured on a live thread), and v1's contract wants non-blank, bounded strings and at most 16 actions. The whole
// item used to fail to decode ("N items in this thread could not be shown").
import { line, item } from "../../../../host/fakeHost.ts";
import type { LogLine } from "../../../../host/wire.ts";
import { projectGoat2Thread } from "./projectThread.ts";

const T = "2026-11-28T01:00:00.000Z";
const command = (id: string, commandActions: unknown[]): LogLine =>
  line(1, T, {
    type: "item.completed", runId: "r", engineLocator: null,
    item: item("t", "r", id, T, { type: "command_execution", input: "rg -n 'mark_unverified\\(' -r '' ../", exitCode: 0, output: "ok", commandActions } as never),
  });
const actionsOf = (lines: LogLine[]) => {
  const p = projectGoat2Thread({ threadId: "t", lines, streaming: {} });
  const row = p.visibleTurnItems[0]?.item;
  return { undecodable: p.undecodable, actions: row?.type === "command_execution" ? row.commandActions : undefined };
};

describe("command actions from older logs and peers", () => {
  it("decodes the captured blank search path, keeping the query", () => {
    const { undecodable, actions } = actionsOf([command("c1", [{ type: "search", query: "mark_unverified\\(", path: "" }])]);
    expect(undecodable).toEqual([]);
    expect(actions).toEqual([{ type: "search", query: "mark_unverified\\(" }]);
  });

  it("omits blank fields, drops a read without a path and bounds lengths and count", () => {
    const many = Array.from({ length: 20 }, (_, i) => ({ type: "list", path: "dir" + i }));
    const { undecodable, actions } = actionsOf([command("c2", [
      { type: "list", path: "   " },
      { type: "search", query: "", path: " src " },
      { type: "read", path: " " },
      { type: "search", query: "q".repeat(2_000), path: "p".repeat(5_000) },
      ...many,
    ])]);
    expect(undecodable).toEqual([]);
    expect(actions?.slice(0, 3)).toEqual([
      { type: "list" },
      { type: "search", path: "src" },
      { type: "search", query: "q".repeat(1_024), path: "p".repeat(4_096) },
    ]);
    expect(actions).toHaveLength(16);
  });
});
