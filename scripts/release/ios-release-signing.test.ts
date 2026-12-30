import * as NodeAssert from "node:assert/strict";
import * as NodeChild from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { test } from "node:test";

test("ios-release-signing.sh leaves the user's keychains and profiles as they were", (t) => {
  const dir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-ios-signing-"));
  t.after(() => NodeFS.rmSync(dir, { recursive: true, force: true }));
  NodeFS.writeFileSync(NodePath.join(dir, "security"), '#!/bin/bash\necho "$*" >> "$HOME/log"\n' + 'case "$1 $4" in "list-keychains ") cat "$HOME/list" ;; "list-keychains -s") shift 4; printf \'    "%s"\\n\' "$@" > "$HOME/list" ;; "-i "*) read -r line; echo "$line" >> "$HOME/stdin"; case "$line" in import*) [ -z "$FAIL_IMPORT" ] ;; esac ;; esac', { mode: 0o755 });
  const env = { PATH: dir + ":" + process.env["PATH"], HOME: dir, RUNNER_TEMP: dir, GITHUB_ENV: NodePath.join(dir, "env"), GITHUB_RUN_ID: "7" };
  const list = NodePath.join(dir, "list"), profiles = NodePath.join(dir, "Library/MobileDevice/Provisioning Profiles");
  const mine = '    "/k/login.keychain-db"\n    "/k/My Keys.keychain-db"\n', ours = `    "${dir}/goat2-ios-release.keychain-db"\n`;
  NodeFS.mkdirSync(profiles, { recursive: true });
  NodeFS.writeFileSync(NodePath.join(profiles, "owner.mobileprovision"), "");
  NodeFS.writeFileSync(NodePath.join(profiles, "goat2-release-6.mobileprovision"), "left by a crashed job");
  NodeFS.writeFileSync(list, ours + mine);
  const secrets = Object.fromEntries(["CERTIFICATE_P12_B64", "CERTIFICATE_PASSWORD", "KEYCHAIN_PASSWORD"].map((name) => ["IOS_SIGNING_" + name, name.endsWith("PASSWORD") ? 'p"w' : "eA=="]));
  const signing = (command: string, more = {}) => NodeChild.spawnSync("bash", [NodePath.join(import.meta.dirname, "ios-release-signing.sh"), command], { encoding: "utf8", env: { ...env, ...secrets, IOS_PROVISIONING_PROFILE_B64: "eA==", ...more } });
  const left = () => [NodeFS.readFileSync(list, "utf8"), NodeFS.readdirSync(profiles).sort().join(), NodeFS.existsSync(NodePath.join(dir, "goat2-ios-release.p12"))];

  const installed = signing("install");
  NodeAssert.equal(installed.status, 0, installed.stderr);
  NodeAssert.deepEqual(left(), [ours + mine, "goat2-release-7.mobileprovision,owner.mobileprovision", false]);
  NodeAssert.match(NodeFS.readFileSync(NodePath.join(dir, "stdin"), "utf8"), /^create-keychain -p "p\\"w" [\s\S]*\nset-key-partition-list /u);
  NodeAssert.doesNotMatch(NodeFS.readFileSync(NodePath.join(dir, "log"), "utf8"), /p"w/u, "no password in argv");
  NodeAssert.equal(signing("cleanup").status, 0);
  NodeAssert.deepEqual(left(), [mine, "owner.mobileprovision", false]);
  NodeAssert.notEqual(signing("install", { FAIL_IMPORT: "1" }).status, 0);
  NodeAssert.deepEqual(left(), [mine, "owner.mobileprovision", false], "a failed install cleans up");
});
