import { execFileSync } from "node:child_process";
import { chmodSync, copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vite-plus/test";

const SCRIPT = fileURLToPath(new URL("./build-pen-mobile.sh", import.meta.url));
const CHANNEL_FLAG = "-X github.com/goat-si/goat/apps/pen/internal/state.Channel=dev";
const ANDROID_LINKER_FLAGS = "-extldflags=-Wl,-z,max-page-size=16384,-z,common-page-size=16384";

const scratchRoots: string[] = [];

afterEach(() => {
  for (const root of scratchRoots.splice(0)) rmSync(root, { recursive: true, force: true });
});

/**
 * Runs the real script from a scratch copy of the repository layout with fake go, gomobile and uname on PATH, and
 * returns each fake call as one JSON argv line. The environment is built from scratch, so nothing of the parent
 * shell (host variables, JAVA_HOME) reaches the script.
 */
function run(target: "android" | "ios", channel: "release" | "dev"): { go: string[][]; gomobile: string[][] } {
  const root = mkdtempSync(join(tmpdir(), "build-pen-mobile-"));
  scratchRoots.push(root);
  const moduleRoot = join(root, "apps/mobile/modules/goat-pen");
  mkdirSync(join(moduleRoot, "scripts"), { recursive: true });
  mkdirSync(join(moduleRoot, "go"));
  mkdirSync(join(root, "pen"));
  copyFileSync(SCRIPT, join(moduleRoot, "scripts/build-pen-mobile.sh"));
  const bin = join(root, "bin");
  mkdirSync(bin);
  const log = join(root, "calls.log");
  for (const tool of ["go", "gomobile"]) {
    writeFileSync(
      join(bin, tool),
      "#!/usr/bin/env node\n" +
        "require('node:fs').appendFileSync(process.env.FAKE_LOG, JSON.stringify([" + JSON.stringify(tool) + ", ...process.argv.slice(2)]) + '\\n');\n",
    );
    chmodSync(join(bin, tool), 0o755);
  }
  writeFileSync(join(bin, "uname"), "#!/bin/sh\necho Darwin\n");
  chmodSync(join(bin, "uname"), 0o755);

  execFileSync("/bin/sh", [join(moduleRoot, "scripts/build-pen-mobile.sh"), target], {
    env: {
      NODE_ENV: "test",
      PATH: [bin, join(process.execPath, ".."), "/usr/bin", "/bin"].join(":"),
      HOME: root,
      FAKE_LOG: log,
      PEN_CHANNEL: channel,
    },
    stdio: "pipe",
  });
  const calls = readFileSync(log, "utf8").trim().split("\n").map((line) => JSON.parse(line) as string[]);
  return {
    go: calls.filter((call) => call[0] === "go").map((call) => call.slice(1)),
    gomobile: calls.filter((call) => call[0] === "gomobile").map((call) => call.slice(1)),
  };
}

function ldflags(argv: string[]): string {
  const index = argv.indexOf("-ldflags");
  expect(index, argv.join(" ")).toBeGreaterThanOrEqual(0);
  return argv[index + 1]!;
}

describe("build-pen-mobile.sh", () => {
  it("strips the Android bind, supports 16 KiB pages and targets the app's minSdkVersion", () => {
    const { go, gomobile } = run("android", "release");
    expect(gomobile).toHaveLength(1);
    expect(gomobile[0]).toContain("bind");
    expect(gomobile[0]).toContain("-target=android");
    expect(gomobile[0]).toContain("-androidapi=24");
    expect(ldflags(gomobile[0]!)).toBe("-s -w " + ANDROID_LINKER_FLAGS);
    expect(ldflags(go[0]!)).toBe("");
  });

  it("strips the iOS bind", () => {
    const { gomobile } = run("ios", "release");
    expect(gomobile[0]).toContain("-target=ios,iossimulator");
    expect(ldflags(gomobile[0]!)).toBe("-s -w");
  });

  it("keeps the Dev channel flag in the stripped bind and links the go test with the channel flag only", () => {
    for (const target of ["android", "ios"] as const) {
      const { go, gomobile } = run(target, "dev");
      const expectedFlags = ["-s -w", CHANNEL_FLAG];
      if (target === "android") expectedFlags.push(ANDROID_LINKER_FLAGS);
      expect(ldflags(gomobile[0]!)).toBe(expectedFlags.join(" "));
      expect(go[0]).toContain("test");
      expect(ldflags(go[0]!)).toBe(CHANNEL_FLAG);
    }
  });
});
