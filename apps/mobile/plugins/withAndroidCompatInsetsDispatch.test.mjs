import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeModule from "node:module";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { afterEach, describe, expect, it } from "vite-plus/test";

const require = NodeModule.createRequire(import.meta.url);
const { compileModsAsync } = require("expo/config-plugins");
const { getConfig } = require("expo/config");
const template = NodeChildProcess.execFileSync(
  "tar",
  [
    "-xOf",
    NodePath.join(NodePath.dirname(require.resolve("expo/package.json")), "template.tgz"),
    "package/android/app/src/main/java/com/helloworld/MainActivity.kt",
  ],
  { encoding: "utf8" },
);

const projectRoots = [];

afterEach(() => {
  for (const root of projectRoots.splice(0)) NodeFS.rmSync(root, { recursive: true, force: true });
});

async function prebuildMainActivity(contents) {
  const projectRoot = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "compat-insets-plugin-"));
  projectRoots.push(projectRoot);
  const activityPath = NodePath.join(
    projectRoot,
    "android/app/src/main/java/com/helloworld/MainActivity.kt",
  );
  NodeFS.mkdirSync(NodePath.dirname(activityPath), { recursive: true });
  NodeFS.writeFileSync(activityPath, contents);
  const { exp } = getConfig(NodePath.resolve(import.meta.dirname, ".."), {
    isModdedConfig: true,
  });
  const mainActivity = exp.mods?.android?.mainActivity;
  await compileModsAsync(
    { ...exp, mods: { android: mainActivity ? { mainActivity } : {} } },
    { projectRoot, platforms: ["android"] },
  );
  return NodeFS.readFileSync(activityPath, "utf8");
}

describe("withAndroidCompatInsetsDispatch", () => {
  it("installs API <= 29 ViewGroupCompat.installCompatInsetsDispatch alongside existing MainActivity plugins", async () => {
    const result = await prebuildMainActivity(template);

    expect(result.match(/^import android\.os\.Build$/gm)).toHaveLength(1);
    expect(result.match(/^import androidx\.core\.view\.ViewGroupCompat$/gm)).toHaveLength(1);
    expect(result).toContain("if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {");
    expect(result).toContain("ViewGroupCompat.installCompatInsetsDispatch(window.decorView)");

    // All sibling onCreate hooks remain intact and non-duplicated.
    expect(result.match(/ViewGroupCompat\.installCompatInsetsDispatch\(window\.decorView\)/g)).toHaveLength(1);
    expect(result.match(/applyTabletOrientation\(\)/g)).toHaveLength(1);
    expect(result.match(/predictiveBackCompatCallback/g)?.length ?? 0).toBeGreaterThanOrEqual(2);
  });

  it("registers predictiveBackCompatCallback on Android 13-15 and Android 16 when targetSdk < 36 and re-enables in finally", async () => {
    const result = await prebuildMainActivity(template);

    expect(result).toContain(
      "!(Build.VERSION.SDK_INT >= Build.VERSION_CODES.BAKLAVA && applicationInfo.targetSdkVersion >= Build.VERSION_CODES.BAKLAVA)",
    );
    expect(result).toMatch(
      /override fun handleOnBackPressed\(\) \{\s*isEnabled = false\s*try \{\s*onBackPressed\(\)\s*\} finally \{\s*isEnabled = true\s*\}\s*\}/,
    );
  });

  it("is strictly idempotent when prebuild runs twice", async () => {
    const once = await prebuildMainActivity(template);
    const twice = await prebuildMainActivity(once);

    expect(twice).toBe(once);
  });
});
