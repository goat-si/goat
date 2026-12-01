// Cursor skills and slash commands in the probe (v1 provider-cursor/src/server/skills.ts, status.ts,
// driver.ts:451-470 @916b5ccc1b2). Temporary folders only; a local 401 backend stands in for Cursor.
import assert from "node:assert/strict";
import { test } from "node:test";
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import { createServer } from "node:http";
import { chmod, mkdir, mkdtemp, realpath, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { cursorProbeCatalog } from "../src/engines/cursor/skills.ts";
import { parseYamlSubset } from "../src/engines/cursor/frontmatter.ts";

const entry = fileURLToPath(new URL("../src/main.ts", import.meta.url));
const fake = fileURLToPath(new URL("./fakes/cursor-sdk.ts", import.meta.url));
const compact = { name: "compact", description: "Summarize the conversation and reduce context usage" };

async function skill(root: string, relative: string, contents: string) {
  await mkdir(join(root, relative), { recursive: true });
  await writeFile(join(root, relative, "SKILL.md"), contents);
}

async function probe(params: Record<string, unknown>): Promise<any> {
  const server = createServer((_req, res) => { res.statusCode = 401; res.end(); });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  assert.ok(address && typeof address !== "string");
  const env = { PATH: process.env.PATH, HOME: "/nonexistent", GOAT2_ENGINE_HELPER_SDK_CURSOR: fake, CURSOR_API_KEY: "bad", CURSOR_BACKEND_URL: `http://127.0.0.1:${address.port}` };
  const child = spawn(process.execPath, [entry], { env, stdio: ["pipe", "pipe", "pipe"] });
  try {
    const reply = new Promise<any>((resolve) => createInterface({ input: child.stdout }).on("line", (line) => { const parsed = JSON.parse(line); if (parsed.id === 1) resolve(parsed); }));
    child.stdin.write(JSON.stringify({ id: 1, method: "probe", params: { protocol: 1, engine: "cursor", launch: { env: { CURSOR_BACKEND_URL: env.CURSOR_BACKEND_URL, CURSOR_API_KEY: "bad", ...(params.home ? { HOME: params.home } : {}) } }, cwd: params.cwd } }) + "\n");
    return (await reply).result;
  } finally { child.kill(); await new Promise<void>((resolve) => server.close(() => resolve())); }
}

test("Cursor probe lists a folder's skills from project, user and system roots, and /compact", async () => {
  // v1 walks from the resolved root (skills.ts:139,223), so listed paths are real paths.
  const root = await realpath(await mkdtemp(join(tmpdir(), "goat2-cursor-skills-")));
  try {
    const project = join(root, "project");
    const home = join(root, "home");
    await skill(project, ".cursor/skills/alpha", "---\nname: Alpha Skill\ndescription: >\n  Folded\n  text\ndisable-model-invocation: true\n---\nbody\n");
    await skill(project, ".claude/skills/shared", "---\ndescription: 'from the project'\n---\n");
    await skill(project, ".cursor/skills/node_modules/dep", "no frontmatter\n");
    await skill(home, ".codex/skills/shared", "---\ndescription: from home\n---\n");
    await skill(home, ".agents/skills/group/beta", "no frontmatter\n");
    await skill(home, ".cursor/skills-cursor/builtin", "---\nuser-invocable: \"no\"\nmetadata:\n  surfaces:\n    - ide\n    - CLI\n---\n");
    await skill(home, ".claude/skills/ide-only", "---\nmetadata:\n  surfaces: [ide]\n---\n");
    await skill(home, ".claude/skills/malformed", "---\ndescription: a: b\n---\n");
    await skill(home, ".claude/skills/1/2/3/4/5/6/7/8/9/deep10", "x\n");
    await skill(home, ".claude/skills/1/2/3/4/5/6/7/8/9/10/deep11", "x\n");

    const result = await probe({ cwd: project, home });
    assert.equal(result.status, "error"); // the 401 backend; the lists do not depend on sign-in
    assert.deepEqual(result.slashCommands, [compact]);
    assert.deepEqual(result.skills, [
      { name: "alpha", path: join(project, ".cursor/skills/alpha/SKILL.md"), scope: "project", enabled: true, displayName: "Alpha Skill", description: "Folded text", userInvocationOnly: true },
      { name: "beta", path: join(home, ".agents/skills/group/beta/SKILL.md"), scope: "user", enabled: true },
      { name: "builtin", path: join(home, ".cursor/skills-cursor/builtin/SKILL.md"), scope: "system", enabled: true, userInvocable: false },
      { name: "deep10", path: join(home, ".claude/skills/1/2/3/4/5/6/7/8/9/deep10/SKILL.md"), scope: "user", enabled: true },
      { name: "shared", path: join(project, ".claude/skills/shared/SKILL.md"), scope: "project", enabled: true, description: "from the project" },
    ]);
    assert.equal(result.catalogError, undefined);

    // The machine probe (no folder) offers /compact and lists no skills, as v1's machine snapshot.
    const machine = await probe({ cwd: null, home });
    assert.deepEqual(machine.slashCommands, [compact]);
    assert.deepEqual(machine.skills, []);
  } finally { await rm(root, { recursive: true, force: true }); }
});

test("Cursor folder scan that cannot read a root reports catalogError instead of lists", { skip: process.getuid?.() === 0 }, async () => {
  const root = await mkdtemp(join(tmpdir(), "goat2-cursor-skills-"));
  const locked = join(root, "project/.cursor/skills/locked");
  try {
    await skill(root, "project/.cursor/skills/locked", "x\n");
    await chmod(locked, 0o000);
    assert.deepEqual(await cursorProbeCatalog(join(root, "project"), { HOME: join(root, "home") }), {
      catalogError: `Failed to discover Cursor skills for '${join(root, "project")}' (filesystem-error)`,
    });
  } finally { await chmod(locked, 0o700).catch(() => {}); await rm(root, { recursive: true, force: true }); }
});

test("SKILL.md frontmatter subset reads the YAML forms skills use and rejects what YAML rejects", () => {
  assert.deepEqual(parseYamlSubset("name: x\ndescription: |\n  one\n  two\n# comment\nflag: on\ncount: 1"), { name: "x", description: "one\ntwo\n", flag: "on", count: 1 });
  assert.deepEqual(parseYamlSubset('a: "q \\"x\\""\nb: \'it\'\'s\'\nc: plain # note\nd:\ne: [x, "y"]\nf: { k: v }'), { a: 'q "x"', b: "it's", c: "plain", d: null, e: ["x", "y"], f: "{ k: v }" });
  assert.deepEqual(parseYamlSubset("description: long\n  wrapped line"), { description: "long wrapped line" });
  for (const bad of ["description: a: b", "just text", "a: 1\n  b: 2", "a:\n\t- x", "", "a: [x"]) assert.equal(parseYamlSubset(bad), undefined, bad);
});
