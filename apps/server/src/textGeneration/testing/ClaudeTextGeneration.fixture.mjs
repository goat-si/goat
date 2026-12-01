import * as NodeFS from "node:fs";

if (process.env.GOAT_FAKE_CLAUDE_SPAWN_MARKER) {
  NodeFS.writeFileSync(process.env.GOAT_FAKE_CLAUDE_SPAWN_MARKER, "spawned");
}

const argv = process.argv.slice(2);
if (process.env.GOAT_FAKE_CLAUDE_ATTEMPTS) {
  NodeFS.appendFileSync(process.env.GOAT_FAKE_CLAUDE_ATTEMPTS, `${JSON.stringify(argv)}\n`);
}
const args = argv.join(" ");

function fail(message, code) {
  process.stderr.write(message + "\n");
  process.exit(code);
}

const permissionIndex = argv.indexOf("--permission-mode");
if (permissionIndex === -1 || argv[permissionIndex + 1] !== "dontAsk") {
  fail("text generation must deny permission prompts", 12);
}
const toolsIndex = argv.indexOf("--tools");
if (
  toolsIndex === -1 ||
  argv[toolsIndex + 1] !== (process.env.GOAT_FAKE_CLAUDE_EXPECTED_TOOLS ?? "")
) {
  fail("text generation did not receive the expected tool set", 6);
}
if (argv.includes("--dangerously-skip-permissions")) {
  fail("text generation must not bypass permissions", 7);
}
if (!argv.includes("--disable-slash-commands")) {
  fail("text generation must disable skills", 8);
}
if (!argv.includes("--strict-mcp-config")) {
  fail("text generation must not load configured MCP servers", 9);
}
if (process.env.GOAT_FAKE_CLAUDE_REJECT_PERSISTENCE_ALWAYS === "1") {
  fail("error: unknown option '--no-session-persistence'", 1);
}
if (process.env.GOAT_FAKE_CLAUDE_REJECTS_NO_SESSION_PERSISTENCE === "1") {
  if (argv.includes("--no-session-persistence")) {
    fail("error: unknown option '--no-session-persistence'", 1);
  }
} else if (!argv.includes("--no-session-persistence")) {
  fail("text generation must not save a resumable session", 16);
}
if (process.env.GOAT_FAKE_CLAUDE_SPAWN_MARKER) {
  const sources = argv.indexOf("--setting-sources");
  if (sources === -1 || argv[sources + 1] !== "") {
    fail("memory generation must exclude user and project settings sources", 12);
  }
}
const settingsIndex = argv.indexOf("--settings");
const settingsArg = argv[settingsIndex + 1];
if (settingsIndex === -1 || settingsArg === undefined) fail("missing Claude settings", 10);
if (process.env.GOAT_FAKE_CLAUDE_CHECK_SETTINGS_MODE === "1") {
  if ((NodeFS.statSync(settingsArg).mode & 0o777) !== 0o600) {
    fail("settings file must have mode 0600", 10);
  }
}
const settingsJson = NodeFS.readFileSync(settingsArg, "utf8");
if (JSON.parse(settingsJson).disableAllHooks !== true)
  fail("text generation must disable hooks", 10);
if (process.env.GOAT_FAKE_CLAUDE_SETTINGS_LOG) {
  NodeFS.writeFileSync(process.env.GOAT_FAKE_CLAUDE_SETTINGS_LOG, settingsJson);
}
const settingsMustContain = process.env.GOAT_FAKE_CLAUDE_SETTINGS_MUST_CONTAIN;
if (settingsMustContain && !settingsJson.includes(settingsMustContain)) {
  fail("settings missing expected content", 10);
}
const cwdMustNotBe = process.env.GOAT_FAKE_CLAUDE_CWD_MUST_NOT_BE;
if (cwdMustNotBe && NodeFS.realpathSync(process.cwd()) === NodeFS.realpathSync(cwdMustNotBe)) {
  fail("text generation ran in the project directory", 11);
}

let stdinContent = "";
if (!process.stdin.isTTY) {
  const chunks = [];
  for await (const chunk of process.stdin) {
    chunks.push(chunk);
  }
  stdinContent = Buffer.concat(chunks).toString("utf8");
}

const argsMustContain = process.env.GOAT_FAKE_CLAUDE_ARGS_MUST_CONTAIN;
if (argsMustContain && !args.includes(argsMustContain)) {
  fail("args missing expected content", 2);
}

const argsMustNotContain = process.env.GOAT_FAKE_CLAUDE_ARGS_MUST_NOT_CONTAIN;
if (argsMustNotContain && args.includes(argsMustNotContain)) {
  fail("args contained forbidden content", 3);
}

if (
  process.env.GOAT_FAKE_CLAUDE_REJECTS_IMAGES === "auth" &&
  stdinContent.includes('"type":"image"')
) {
  process.stderr.write("Authentication failed\n");
  process.exit(1);
}

if (
  ["1", "reverse"].includes(process.env.GOAT_FAKE_CLAUDE_REJECTS_IMAGES) &&
  stdinContent.includes('"type":"image"')
) {
  process.stdout.write(
    JSON.stringify({
      type: "result",
      subtype: "success",
      is_error: true,
      api_error_status: 400,
      result:
        process.env.GOAT_FAKE_CLAUDE_REJECTS_IMAGES === "reverse"
          ? "API Error: 400 This model does not support images"
          : "API Error: 400 Image inputs are not supported by this model",
    }) + "\n",
  );
  process.exit(1);
}

const stdinMustContain = process.env.GOAT_FAKE_CLAUDE_STDIN_MUST_CONTAIN;
if (stdinMustContain && !stdinContent.includes(stdinMustContain)) {
  fail("stdin missing expected content", 4);
}

if (process.env.CLAUDE_CODE_IGNORE_PERSISTED_TRUST !== "1") {
  fail("text generation trusted the project folder", 13);
}

const configDirMustBe = process.env.GOAT_FAKE_CLAUDE_CONFIG_DIR_MUST_BE;
if (configDirMustBe && process.env.CLAUDE_CONFIG_DIR !== configDirMustBe) {
  fail("CLAUDE_CONFIG_DIR was " + (process.env.CLAUDE_CONFIG_DIR ?? ""), 5);
}

const stderrText = process.env.GOAT_FAKE_CLAUDE_STDERR;
if (stderrText) {
  process.stderr.write(stderrText + "\n");
}

process.stdout.write(process.env.GOAT_FAKE_CLAUDE_OUTPUT ?? "");
process.exitCode = Number(process.env.GOAT_FAKE_CLAUDE_EXIT_CODE ?? 0);
