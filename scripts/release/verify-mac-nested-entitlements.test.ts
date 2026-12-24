import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { afterEach, beforeEach, describe, it } from "node:test";
import type { CommandResult } from "./release-types.ts";
import { type SignedCtx, verifyNestedEntitlements } from "./verify-mac-signing.ts";

const CAMERA = "com.apple.security.device.camera";
const HOST = "Contents/Resources/bin/goat2-host";
const HELPER = "Contents/Frameworks/GOAT Helper.app/Contents/MacOS/GOAT Helper";
const plist = (key: string): string => `<plist version="1.0"><dict><key>${key}</key><true/></dict></plist>`;
const answer = (stdout: string, exitCode = 0, stderr = ""): CommandResult => ({ exitCode, stdout, stderr });

describe("verifyNestedEntitlements", () => {
  let app = "";

  beforeEach(() => {
    app = join(mkdtempSync(join(tmpdir(), "goat2-nested-ent-")), "GOAT.app");
    for (const file of ["Contents/MacOS/GOAT", HOST, HELPER]) {
      mkdirSync(dirname(join(app, file)), { recursive: true });
      writeFileSync(join(app, file), Buffer.from([0xcf, 0xfa, 0xed, 0xfe]));
    }
  });
  afterEach(() => rmSync(dirname(app), { recursive: true, force: true }));

  async function verify(answers: Readonly<Record<string, CommandResult>>, requireSigning = true) {
    const read: string[] = [];
    const ctx: SignedCtx = {
      channel: "nightly", version: "1.0.0", sha: "0", team: "TEAM", requireSigning, problems: [], checks: [],
      runner: async (_program, args) => {
        const file = (args.at(-1) ?? "").slice(app.length + 1);
        read.push(file);
        return answers[file] ?? answer("");
      },
    };
    await verifyNestedEntitlements(ctx, app, { CFBundleExecutable: "GOAT" }, "app");
    return { problems: ctx.problems, checks: ctx.checks, read };
  }

  it("reads every file but the main executable and passes when none claims the camera", async () => {
    const result = await verify({ [HELPER]: answer(plist("com.apple.security.cs.allow-jit")) });
    assert.deepEqual(result.read, [HELPER, HOST]);
    assert.deepEqual(result.problems, []);
    assert.deepEqual(result.checks, ["app: no camera entitlement outside the main executable (2 files)"]);
  });

  it("names the helper or binary that claims the camera", async () => {
    for (const file of [HELPER, HOST]) {
      const result = await verify({ [file]: answer(plist(CAMERA)) });
      assert.deepEqual(result.problems, [`app: ${file}: entitlements: claims forbidden ${CAMERA}`]);
      assert.deepEqual(result.checks, []);
    }
  });

  it("fails when a release signature or its entitlements cannot be read", async () => {
    const unsigned = { [HOST]: answer("", 1, "code object is not signed at all") };
    assert.equal((await verify(unsigned)).problems.length, 1);
    assert.deepEqual((await verify(unsigned, false)).problems, []);
    assert.equal((await verify({ [HOST]: answer("not a plist") })).problems.length, 1);
  });
});
