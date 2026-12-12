// #5549: the web prototype scripts run on every OS. pnpm runs package scripts through cmd.exe on Windows, where the
// POSIX `VITE_GOAT2_MODE=prototype vite` is not a command, so `pnpm dev:web` and `build:prototype` exited 1 before
// Vite started. scripts/vite-prototype.mjs sets the variable and runs Vite's own CLI in its process instead.
import { spawnSync } from "node:child_process";
import { mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const webRoot = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const wrapper = join(webRoot, "scripts", "vite-prototype.mjs");
// `NAME=value command`: a POSIX shell sets NAME for the command; cmd.exe looks for a program called NAME=value.
const INLINE_ASSIGNMENT = /^\s*[A-Za-z_][A-Za-z0-9_]*=/;

function startsWithInlineAssignment(command: string): boolean {
  return command.split(/&&|\|\||[;|]/).some((segment) => INLINE_ASSIGNMENT.test(segment));
}

// The child never inherits the identity of a GOAT host this test runs under (AGENTS.md, self-hosting isolation), nor
// DEBUG, which would make Vite log to stdout before the probe's JSON.
function childEnv(mode: string | undefined): NodeJS.ProcessEnv {
  const env: NodeJS.ProcessEnv = {};
  for (const [name, value] of Object.entries(process.env)) {
    if (/^(GOAT2?_|T3CODE_|T3_ACP_MCP_)/i.test(name) || /^(ELECTRON_RUN_AS_NODE|VITE_GOAT2_MODE|DEBUG)$/i.test(name)) continue;
    env[name] = value;
  }
  if (mode !== undefined) env.VITE_GOAT2_MODE = mode;
  return env;
}

describe("web prototype scripts (#5549)", () => {
  it("start no command with an inline NAME=value assignment", () => {
    const scripts = (JSON.parse(readFileSync(join(webRoot, "package.json"), "utf8")) as { scripts: Record<string, string> }).scripts;
    const commands: Array<[string, string]> = Object.entries(scripts).map(([name, command]) => [`package.json ${name}`, command]);
    for (const file of readdirSync(webRoot).filter((name) => /^playwright.*\.config\.ts$/.test(name))) {
      for (const match of readFileSync(join(webRoot, file), "utf8").matchAll(/command:\s*`([^`]*)`/g)) {
        commands.push([file, match[1] ?? ""]);
      }
    }
    expect(commands.filter(([, command]) => startsWithInlineAssignment(command))).toEqual([]);
    expect(scripts.dev).toBe("node scripts/vite-prototype.mjs");
    expect(scripts["build:prototype"]).toBe("node scripts/vite-prototype.mjs build --base=./");
  });

  it("runs Vite in prototype mode with the given arguments and exit code; an explicit VITE_GOAT2_MODE wins", () => {
    const dir = mkdtempSync(join(tmpdir(), "goat2-vite-prototype-"));
    try {
      // Vite loads its config first: the probe reports what the Vite process sees, then exits with a code of its own.
      const config = join(dir, "probe.config.mjs");
      writeFileSync(
        config,
        "process.stdout.write(JSON.stringify({ mode: process.env.VITE_GOAT2_MODE ?? null, args: process.argv.slice(2) }));\nprocess.exit(7);\n",
      );
      const args = ["build", "--config", config, "--configLoader", "native"];
      const run = (mode: string | undefined) =>
        spawnSync(process.execPath, [wrapper, ...args], { cwd: dir, env: childEnv(mode), encoding: "utf8", windowsHide: true });

      const plain = run(undefined);
      expect(plain.status, plain.stderr).toBe(7);
      expect(JSON.parse(plain.stdout)).toEqual({ mode: "prototype", args });

      const live = run("live");
      expect(live.status, live.stderr).toBe(7);
      expect(JSON.parse(live.stdout)).toEqual({ mode: "live", args });
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  }, 60_000);
});
