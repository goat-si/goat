import assert from "node:assert/strict";
import { chmodSync, mkdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import {
  buildSafeHelperEnv,
  probeMacHelperGrant,
  resolveHelperExecutable,
} from "./probeHelperGrant.ts";

function makeInfoPlist(executableName: string): string {
  return `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key>
  <string>${executableName}</string>
</dict>
</plist>
`;
}

function createFakeHelperBundle(
  root: string,
  bundleName: string,
  executableName: string,
  scriptBody: string,
): string {
  const bundle = join(root, bundleName);
  const macos = join(bundle, "Contents", "MacOS");
  mkdirSync(macos, { recursive: true });
  writeFileSync(join(bundle, "Contents", "Info.plist"), makeInfoPlist(executableName), "utf8");
  if (!executableName.includes("/") && !executableName.includes("..")) {
    const execPath = join(macos, executableName);
    writeFileSync(execPath, scriptBody, "utf8");
    chmodSync(execPath, 0o755);
  }
  return bundle;
}

describe("probeHelperGrant", { skip: process.platform !== "darwin" }, () => {
  it("probes protocol-1 helper for accessibility and screen-recording grants with a cleared safe environment", async () => {
    const root = join(homedir(), ".cache/goat2/scratch/w2d", `probe-ok-${process.pid}-${Date.now()}`);
    const envDumpFile = join(root, "env-keys.txt");
    mkdirSync(root, { recursive: true });
    try {
      const bundle = createFakeHelperBundle(
        root,
        "GOAT Computer Use.app",
        "goat-helper",
        `#!/bin/sh
printf '%s\\n' "\${SECRET_TEST_TOKEN:-UNSET}" > "${envDumpFile}"
printf '{"type":"hello","protocol":1,"pid":123}\\n'
while IFS= read -r line; do
  case "$line" in
    *'"id":"grants"'*'"method":"permissions"'*'"prompt":false'*)
      printf '{"id":"grants","result":{"accessibility":true,"screenRecording":false}}\\n'
      exit 0
      ;;
  esac
done
`,
      );

      const envWithSecret: NodeJS.ProcessEnv = {
        ...process.env,
        SECRET_TEST_TOKEN: "must-not-leak",
      };
      assert.equal(buildSafeHelperEnv(envWithSecret)["SECRET_TEST_TOKEN"], undefined);

      const ax = await probeMacHelperGrant(bundle, "accessibility", {
        timeoutMs: 5_000,
        env: envWithSecret,
      });
      assert.equal(ax, true);
      assert.equal(readFileSync(envDumpFile, "utf8").trim(), "UNSET");

      const sr = await probeMacHelperGrant(bundle, "screen-recording", {
        timeoutMs: 5_000,
        env: envWithSecret,
      });
      assert.equal(sr, false);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("rejects symlinked bundles, symlinked executables, and CFBundleExecutable path traversal", async () => {
    const root = join(homedir(), ".cache/goat2/scratch/w2d", `probe-sec-${process.pid}-${Date.now()}`);
    mkdirSync(root, { recursive: true });
    try {
      const realBundle = createFakeHelperBundle(root, "Real.app", "helper", "#!/bin/sh\nexit 0\n");
      const linkedBundle = join(root, "Linked.app");
      symlinkSync(realBundle, linkedBundle);
      await assert.rejects(() => resolveHelperExecutable(linkedBundle), /non-symlink directory/i);

      const traversalBundle = createFakeHelperBundle(root, "Traversal.app", "../../evil", "");
      await assert.rejects(() => resolveHelperExecutable(traversalBundle), /CFBundleExecutable is invalid/i);

      const symlinkExecBundle = join(root, "SymExec.app");
      mkdirSync(join(symlinkExecBundle, "Contents", "MacOS"), { recursive: true });
      writeFileSync(
        join(symlinkExecBundle, "Contents", "Info.plist"),
        makeInfoPlist("linked-helper"),
        "utf8",
      );
      symlinkSync("/bin/sh", join(symlinkExecBundle, "Contents", "MacOS", "linked-helper"));
      await assert.rejects(() => resolveHelperExecutable(symlinkExecBundle), /regular non-symlink file/i);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("rejects with stderr diagnostics on refusal, invalid grant payload, and timeout", async () => {
    const root = join(homedir(), ".cache/goat2/scratch/w2d", `probe-err-${process.pid}-${Date.now()}`);
    mkdirSync(root, { recursive: true });
    try {
      const refusedBundle = createFakeHelperBundle(
        root,
        "Refused.app",
        "helper",
        `#!/bin/sh
echo "untrusted caller diagnostic" >&2
printf '{"type":"error","code":"untrusted_parent","message":"Untrusted parent."}\\n'
exit 77
`,
      );
      await assert.rejects(
        () => probeMacHelperGrant(refusedBundle, "accessibility", { timeoutMs: 5_000 }),
        /Helper refused connection: Untrusted parent\..*untrusted caller diagnostic/,
      );

      const badReplyBundle = createFakeHelperBundle(
        root,
        "BadReply.app",
        "helper",
        `#!/bin/sh
printf '{"type":"hello","protocol":1}\\n'
read -r _
printf '{"id":"grants","result":{"accessibility":"yes"}}\\n'
`,
      );
      await assert.rejects(
        () => probeMacHelperGrant(badReplyBundle, "accessibility", { timeoutMs: 5_000 }),
        /missing boolean grant fields/i,
      );

      const hangingBundle = createFakeHelperBundle(
        root,
        "Hanging.app",
        "helper",
        `#!/bin/sh
trap 'exit 0' TERM INT
printf '{"type":"hello","protocol":1}\\n'
while IFS= read -r _; do :; done
`,
      );
      await assert.rejects(
        () => probeMacHelperGrant(hangingBundle, "screen-recording", { timeoutMs: 300 }),
        /timed out/i,
      );
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
});
