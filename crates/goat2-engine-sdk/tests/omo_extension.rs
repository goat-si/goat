//! GOAT's Pi/OmO extension run by Node from the shipped source, the way a standalone OmO binary loads
//! it: from a folder where no engine package can be resolved.
use std::path::PathBuf;
use std::process::Command;

/// Runs a module after a prelude that offers load(env, engine) -> { handlers, confirms, statuses }.
fn run(body: &str) {
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/pi/pi-goat-mcp-extension.ts");
    let script = [
        PRELUDE,
        body,
        "fs.rmSync(dir, { recursive: true, force: true });",
    ]
    .concat();
    let output = Command::new("node")
        .args(["--input-type=module", "-e", &script])
        .env("EXT_PATH", source)
        .output()
        .expect("node runs");
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

const PRELUDE: &str = r#"
import assert from "node:assert/strict";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { pathToFileURL } from "node:url";

const dir = fs.mkdtempSync(path.join(os.tmpdir(), "goat2-omo-ext-"));
const file = path.join(dir, "ext.ts");
fs.copyFileSync(process.env.EXT_PATH, file);
const prompts = "pi-goat-mcp-prompts.ts";
fs.copyFileSync(path.join(path.dirname(process.env.EXT_PATH), prompts), path.join(dir, prompts));
const { default: extension } = await import(pathToFileURL(file).href);
const gateFile = path.join(dir, "subagents");

async function load({ mode = "approval-required", plan = false, profile = "omo", subagents = "on", engine = {} } = {}) {
  fs.writeFileSync(gateFile, subagents);
  for (const name of Object.keys(process.env)) if (name.startsWith("GOAT_")) delete process.env[name];
  Object.assign(process.env, { GOAT_PI_PROFILE: profile, GOAT_PI_RUNTIME_MODE: mode, GOAT_SUBAGENT_GATE: gateFile });
  if (plan) process.env.GOAT_PI_INTERACTION_MODE = "plan";
  const handlers = {}, confirms = [], statuses = [], notices = [];
  await extension({
    on: (event, handler) => (handlers[event] ??= []).push(handler),
    registerCommand() {}, registerTool() {}, getCommands: () => [], getActiveTools: () => [], setActiveTools() {},
    ...engine,
  });
  const ctx = { cwd: "/w", ui: {
    notify: (text) => notices.push(text),
    confirm: async (title, message) => { confirms.push({ title, message }); return true; },
    setStatus: (key, text) => statuses.push([key, text]),
  } };
  const fire = async (event, data = {}) => {
    let result;
    for (const handler of handlers[event] ?? []) result = (await handler(data, ctx)) ?? result;
    return result;
  };
  const call = (toolName, input = {}, toolCallId = "call-1") => fire("tool_call", { toolName, input, toolCallId });
  return { fire, call, confirms, statuses, notices };
}
"#;

#[test]
fn loads_without_engine_packages_and_without_a_trust_check() {
    run(r#"
const session = await load();
const { systemPrompt } = await session.fire("before_agent_start", { systemPrompt: "Base" });
assert.match(systemPrompt, /^Base\n\n## GOAT development discipline\n/);
assert.deepEqual(session.notices, []);
"#);
}

#[test]
fn reports_its_approval_gate_for_omo_only_while_the_session_runs() {
    run(r#"
const omo = await load();
await omo.fire("session_start");
await omo.fire("session_shutdown");
assert.deepEqual(omo.statuses, [["goat-approval-gate", "on"], ["goat-approval-gate", undefined]]);
const pi = await load({ profile: "pi" });
await pi.fire("session_start");
assert.deepEqual(pi.statuses, []);
"#);
}

#[test]
fn delegation_tools_are_blocked_when_native_subagents_are_off() {
    run(r#"
const tools = ["subagent", "task", "task_send", "task_cancel", "task_create", "task_update", "team_create", "team_delete",
  "workpool", "workflow", "schedule_prompt", "thread_create", "thread_send"];
const off = await load({ mode: "full-access", subagents: "off" });
for (const tool of tools) assert.equal((await off.call(tool))?.block, true, tool);
assert.equal(await off.call("read"), undefined);
const on = await load({ mode: "full-access" });
for (const tool of tools) assert.equal(await on.call(tool), undefined, tool);
"#);
}

#[test]
fn accept_edits_lets_every_file_tool_through_and_asks_for_the_rest() {
    run(r#"
const session = await load({ mode: "auto-accept-edits" });
for (const tool of ["edit", "write", "apply_patch", "multiedit", "ast_grep_replace"]) await session.call(tool);
assert.deepEqual(session.confirms, []);
await session.call("bash", { command: "ls" });
assert.equal(session.confirms.length, 1);
"#);
}

#[test]
fn a_confirm_names_its_call_for_omo_and_stays_as_it_was_for_pi() {
    run(r#"
const input = { command: "ls" };
const omo = await load();
await omo.call("bash", input, "call-7");
assert.deepEqual(omo.confirms, [{ title: "Allow bash?", message: JSON.stringify(input, null, 2) + "\n\nGOAT call: call-7" }]);
const pi = await load({ profile: "pi" });
await pi.call("bash", input, "call-7");
assert.deepEqual(pi.confirms, [{ title: "Allow bash?", message: JSON.stringify(input, null, 2) }]);
"#);
}

#[test]
fn only_the_engines_own_auto_policy_replaces_goats_question() {
    run(r#"
const preset = (name) => ({ getPermissionPreset: () => name });
const asks = async (options, tool = "bash") => { const s = await load(options); await s.call(tool); return s.confirms.length; };
assert.equal(await asks({ mode: "auto", engine: preset("auto") }), 0);
// GOAT's own tools, another preset, no preset, Plan and the asking modes all still ask.
assert.equal(await asks({ mode: "auto", engine: preset("auto") }, "mcp__goat__goat_call"), 1);
assert.equal(await asks({ mode: "auto", engine: preset("full-access") }), 1);
assert.equal(await asks({ mode: "auto" }), 1);
assert.equal(await asks({ mode: "auto", plan: true, engine: preset("auto") }), 1);
assert.equal(await asks({ mode: "approval-required", engine: preset("ask") }), 1);
"#);
}
