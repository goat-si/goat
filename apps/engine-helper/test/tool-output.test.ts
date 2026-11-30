// Tool output stays on the item so the store can keep it (owner 2026-12-01 data rule: redacted,
// capped output in blobs/). v1 kept it too: provider-opencode toolItems.ts:197-279 and
// provider-muse itemPresentation.ts:74-145 at 916b5ccc1b2.
import { test } from "node:test";
import assert from "node:assert/strict";
import type { ToolPart } from "@opencode-ai/sdk/v2";
import type { EngineHost } from "../src/engine.ts";
import { projectTool } from "../src/engines/opencode/project.ts";
import { projectMuseItem } from "../src/engines/muse/presentation.ts";

const host = { now: () => "2026-01-01T00:00:00Z" } as unknown as EngineHost;
const part = (tool: string, state: Record<string, unknown>) =>
  ({ id: "part", sessionID: "s", messageID: "m", type: "tool", callID: "c", tool, state }) as unknown as ToolPart;
const done = (input: Record<string, unknown>, output: string) =>
  ({ status: "completed", input, output, title: "t", metadata: {}, time: { start: 1, end: 2 } });

test("OpenCode 1.x keeps a command's and a tool's output, and a failed tool's error", () => {
  const command = projectTool(part("bash", done({ command: "ls" }, "a.txt\nb.txt")), "turn", host, "opencode");
  assert.equal(command.type, "command_execution");
  if (command.type === "command_execution") { assert.equal(command.output, "a.txt\nb.txt"); assert.equal(command.outputOmitted, undefined); }
  const tool = projectTool(part("mcp__docs__lookup", done({ q: "x" }, "found it")), "turn", host, "opencode");
  assert.equal(tool.type, "dynamic_tool");
  if (tool.type === "dynamic_tool") { assert.equal(tool.output, "found it"); assert.equal(tool.outputOmitted, undefined); assert.equal(tool.input, null); }
  const failed = projectTool(part("bash", { status: "error", input: { command: "false" }, error: "exit 1", time: { start: 1, end: 2 } }), "turn", host, "opencode");
  if (failed.type === "command_execution") assert.equal(failed.output, "exit 1"); else assert.fail(failed.type);
  const quiet = projectTool(part("bash", done({ command: "true" }, "")), "turn", host, "opencode");
  if (quiet.type === "command_execution") assert.equal("output" in quiet, false); else assert.fail(quiet.type);
});

test("Muse keeps a command's and a tool's visible output, with a failure's reason first", () => {
  const project = (fields: Record<string, unknown>) => projectMuseItem({ itemId: "i", kind: "toolCall", revision: 2, ...fields }, "turn", "turn:i", "2026-01-01T00:00:00Z", "muse");
  const command = project({ tool: "shell", status: "completed", args: JSON.stringify({ command: "ls" }), visibleOutput: "a.txt", exitCode: 0 });
  if (command?.type === "command_execution") { assert.equal(command.output, "a.txt"); assert.equal(command.outputOmitted, undefined); } else assert.fail(command?.type);
  const tool = project({ tool: "lookup", status: "completed", args: "{}", visibleOutput: "answer" });
  if (tool?.type === "dynamic_tool") { assert.equal(tool.output, "answer"); assert.equal(tool.outputOmitted, undefined); } else assert.fail(tool?.type);
  const failed = project({ tool: "shell", status: "failed", args: JSON.stringify({ command: "x" }), failureReason: "denied", visibleOutput: "partial" });
  if (failed?.type === "command_execution") assert.equal(failed.output, "denied\npartial"); else assert.fail(failed?.type);
});

import { toolOutputFields, toolValueFields, TOOL_OUTPUT_READ_MAX_BYTES } from "../src/items.ts";

test("a long output goes whole and uncut, command and tool alike (the store makes the one cut)", () => {
  const long = "BEGIN sk-proj-" + "y".repeat(300 * 1024) + " \u{1F600} END";
  const command = projectTool(part("bash", done({ command: "yes" }, long)), "turn", host, "opencode");
  if (command.type !== "command_execution") assert.fail(command.type);
  assert.equal(command.output, long);
  const tool = projectTool(part("mcp__docs__lookup", done({}, long)), "turn", host, "opencode");
  if (tool.type !== "dynamic_tool") assert.fail(tool.type);
  assert.equal(tool.output, long);
  const museCommand = projectMuseItem({ itemId: "i", kind: "toolCall", tool: "shell", status: "completed", args: "{}", visibleOutput: long }, "turn", "turn:i", "2026-01-01T00:00:00Z", "muse");
  if (museCommand?.type !== "command_execution") assert.fail(museCommand?.type);
  assert.equal(museCommand.output, long);
  const museTool = projectMuseItem({ itemId: "i", kind: "toolCall", tool: "lookup", status: "completed", args: "{}", visibleOutput: long }, "turn", "turn:i", "2026-01-01T00:00:00Z", "muse");
  if (museTool?.type !== "dynamic_tool") assert.fail(museTool?.type);
  assert.equal(museTool.output, long);
});

test("over the read bound the output is omitted, never cut", () => {
  assert.equal(TOOL_OUTPUT_READ_MAX_BYTES, 64 * 1024 * 1024);
  assert.deepEqual(toolOutputFields("12345678", 10), { output: "12345678" }); // JSON "12345678" = 10 bytes
  assert.deepEqual(toolOutputFields("123456789", 10), { outputOmitted: true });
  assert.deepEqual(toolOutputFields("\u0001\u0001", 10), { outputOmitted: true }); // escapes count: 14 bytes as JSON
  assert.deepEqual(toolOutputFields("", 10), {});
  assert.deepEqual(toolOutputFields(undefined, 10), {});
  assert.deepEqual(toolValueFields({ a: "b" }, 9), { output: { a: "b" } });
  assert.deepEqual(toolValueFields({ a: "bc" }, 9), { outputOmitted: true });
  assert.deepEqual(toolValueFields(undefined, 9), {});
});
