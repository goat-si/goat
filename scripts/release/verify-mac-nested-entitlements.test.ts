import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { afterEach, beforeEach, describe, it } from "node:test";
import { type CommandResult, parseXmlPlist } from "./release-types.ts";
import { checkEntitlementsProblems, checkInfoPlistProblems } from "./verify-binary-format.ts";
import { type SignedCtx, verifyNestedEntitlements } from "./verify-mac-signing.ts";

const CAMERA = "com.apple.security.device.camera";
const APPLE_EVENTS = "com.apple.security.automation.apple-events";
const CU_HELPER = "Contents/Helpers/GOAT 2 Computer Use (Nightly).app/Contents/MacOS/GOAT 2 Computer Use (Nightly)";
const HOST = "Contents/Resources/bin/goat2-host";
const HELPER = "Contents/Frameworks/GOAT Helper.app/Contents/MacOS/GOAT Helper";
const plist = (key: string): string => `<plist version="1.0"><dict><key>${key}</key><true/></dict></plist>`;
const answer = (stdout: string, exitCode = 0, stderr = ""): CommandResult => ({ exitCode, stdout, stderr });

describe("verifyNestedEntitlements", () => {
  let app = "";

  beforeEach(() => {
    app = join(mkdtempSync(join(tmpdir(), "goat2-nested-ent-")), "GOAT.app");
    for (const file of ["Contents/MacOS/GOAT", HOST, HELPER, CU_HELPER]) {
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

  it("reads every file but the main executable and passes when only the computer use helper claims Apple Events", async () => {
    const result = await verify({ [HELPER]: answer(plist("com.apple.security.cs.allow-jit")), [CU_HELPER]: answer(plist(APPLE_EVENTS)) });
    assert.deepEqual(result.read, [HELPER, CU_HELPER, HOST]);
    assert.deepEqual(result.problems, []);
    assert.deepEqual(result.checks, ["app: no camera or Apple Events entitlement where it does not belong (3 files)"]);
  });

  it("names the helper or binary that claims the camera or Apple Events", async () => {
    for (const [file, key] of [[HELPER, CAMERA], [HOST, CAMERA], [CU_HELPER, CAMERA], [HELPER, APPLE_EVENTS], [HOST, APPLE_EVENTS]] as const) {
      const result = await verify({ [file]: answer(plist(key)) });
      assert.deepEqual(result.problems, [`app: ${file}: entitlements: claims forbidden ${key}`]);
      assert.deepEqual(result.checks, []);
    }
  });

  it("ships the Apple Events entitlement and usage text the release check asks for", () => {
    const repo = join(import.meta.dirname, "..", "..");
    const main = parseXmlPlist(readFileSync(join(repo, "apps/desktop/resources/entitlements.mac.plist"), "utf8")) as Record<string, unknown>;
    assert.deepEqual(checkEntitlementsProblems(main), []);
    const { [APPLE_EVENTS]: _claimed, ...without } = main;
    assert.deepEqual(checkEntitlementsProblems(without), [`missing or false ${APPLE_EVENTS}`]);

    const script = readFileSync(join(repo, "scripts/build-dev-app.sh"), "utf8");
    const usage = Object.fromEntries([...script.matchAll(/^plist_set (NS\w+UsageDescription) "([^"]+)" "\$INFO"$/gmu)].map((m) => [m[1], m[2]]));
    const problems = (info: Record<string, unknown>) =>
      checkInfoPlistProblems(info, { version: "1", sha: "0" }).filter((problem) => problem.includes("UsageDescription"));
    assert.deepEqual(problems(usage), []);
    assert.deepEqual(problems({ ...usage, NSAppleEventsUsageDescription: " " }), ["NSAppleEventsUsageDescription must say commands may control other apps"]);
  });

  it("allows the helper names the helper build uses", async () => {
    const script = readFileSync(join(import.meta.dirname, "..", "build-computer-use-helper.sh"), "utf8");
    const names = [...script.matchAll(/^ {2}(?:dev|nightly|stable)\) NAME="([^"]+)"/gmu)].map((m) => m[1]);
    assert.equal(names.length, 3);
    for (const name of names) {
      const file = `Contents/Helpers/${name}.app/Contents/MacOS/${name}`;
      mkdirSync(dirname(join(app, file)), { recursive: true });
      writeFileSync(join(app, file), Buffer.from([0xcf, 0xfa, 0xed, 0xfe]));
      assert.deepEqual((await verify({ [file]: answer(plist(APPLE_EVENTS)) })).problems, [], name);
    }
  });

  it("fails when a release signature or its entitlements cannot be read", async () => {
    const unsigned = { [HOST]: answer("", 1, "code object is not signed at all") };
    assert.equal((await verify(unsigned)).problems.length, 1);
    assert.deepEqual((await verify(unsigned, false)).problems, []);
    assert.equal((await verify({ [HOST]: answer("not a plist") })).problems.length, 1);
  });
});
