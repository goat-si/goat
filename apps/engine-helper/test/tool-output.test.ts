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

test("OpenCode 1.x keeps the tail of a very long output", () => {
  const long = "x".repeat(300 * 1024) + "END";
  const command = projectTool(part("bash", done({ command: "yes" }, long)), "turn", host, "opencode");
  if (command.type !== "command_execution") assert.fail(command.type);
  assert.equal(command.output!.length, 256 * 1024);
  assert.ok(command.output!.endsWith("END"));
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

import { outputTail, OUTPUT_TAIL_CHARS } from "../src/items.ts";

test("a cut output never starts inside a surrogate pair and parses as JSON in Rust's sense", () => {
  const emoji = "\u{1F600}".repeat(OUTPUT_TAIL_CHARS); // two UTF-16 units each, no whitespace
  const tail = outputTail(emoji + "x");
  assert.equal(/^[\udc00-\udfff]/.test(tail), false);
  assert.ok(tail.length <= OUTPUT_TAIL_CHARS);
  assert.ok(tail.endsWith("x"));
  assert.equal(JSON.stringify(tail).includes("\\ud"), false);
  const opencode = projectTool(part("bash", done({ command: "emoji" }, emoji + "x")), "turn", host, "opencode");
  if (opencode.type !== "command_execution") assert.fail(opencode.type);
  assert.equal(/^[\udc00-\udfff]/.test(opencode.output!), false);
  const muse = projectMuseItem({ itemId: "i", kind: "toolCall", tool: "shell", status: "completed", args: "{}", visibleOutput: emoji + "x" }, "turn", "turn:i", "2026-01-01T00:00:00Z", "muse");
  if (muse?.type !== "command_execution") assert.fail(muse?.type);
  assert.equal(/^[\udc00-\udfff]/.test(muse.output!), false);
});

test("a cut output starts after the first whitespace, so a token cut in half is not kept", () => {
  const text = "sk-proj-SECRETTOKEN1234 " + "line\n".repeat(OUTPUT_TAIL_CHARS / 5);
  const tail = outputTail("A".repeat(10) + text, text.length - 4);
  assert.equal(tail.includes("SECRETTOKEN"), false);
  assert.ok(tail.startsWith("line\n"), JSON.stringify(tail.slice(0, 20)));
  assert.equal(outputTail("short"), "short");
});

import { outputHead } from "../src/items.ts";

test("a dynamic tool's long output keeps its start (v1 truncateDetail), commands keep their end", () => {
  const long = "BEGIN " + "y".repeat(300 * 1024) + " END";
  const tool = projectTool(part("mcp__docs__lookup", done({}, long)), "turn", host, "opencode");
  if (tool.type !== "dynamic_tool") assert.fail(tool.type);
  assert.equal(tool.output, long); // under the 8 MiB bound: passed whole, the store cuts its blob
  const muse = projectMuseItem({ itemId: "i", kind: "toolCall", tool: "lookup", status: "completed", args: "{}", visibleOutput: long }, "turn", "turn:i", "2026-01-01T00:00:00Z", "muse");
  if (muse?.type !== "dynamic_tool") assert.fail(muse?.type);
  assert.equal(muse.output, long);
  const command = projectTool(part("bash", done({ command: "yes" }, long)), "turn", host, "opencode");
  if (command.type !== "command_execution") assert.fail(command.type);
  assert.ok(command.output!.endsWith(" END") && !command.output!.startsWith("BEGIN"));
});

test("outputHead keeps whole characters and stops before a token cut in half", () => {
  const emoji = "\u{1F600}".repeat(100);
  const head = outputHead(emoji, 31); // 7 whole emoji = 28 bytes; a cut through the 8th is dropped
  assert.equal(head, "\u{1F600}".repeat(7));
  assert.equal(JSON.stringify(head).includes("\\ud"), false);
  const cut = outputHead("line one sk-proj-SECRETTOKEN1234", 20);
  assert.equal(cut, "line one ");
  assert.equal(outputHead("short", 10), "short");
});
