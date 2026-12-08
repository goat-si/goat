import * as NodeFS from "node:fs";
import * as NodeModule from "node:module";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { afterEach, describe, expect, it } from "vite-plus/test";

const require = NodeModule.createRequire(import.meta.url);
const { compileModsAsync } = require("expo/config-plugins");
const withAndroidModernAlertDialog = require("./withAndroidModernAlertDialog.cjs");
const themeVariables = require("../generated-uniwind-default-theme-variables.json");

const projectRoots = [];

afterEach(() => {
  for (const root of projectRoots.splice(0)) NodeFS.rmSync(root, { recursive: true, force: true });
});

async function runAlertDialogPlugin() {
  const projectRoot = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "alert-dialog-plugin-"));
  projectRoots.push(projectRoot);
  const resDir = NodePath.join(projectRoot, "android/app/src/main/res");
  NodeFS.mkdirSync(NodePath.join(resDir, "values"), { recursive: true });
  NodeFS.mkdirSync(NodePath.join(resDir, "values-night"), { recursive: true });
  NodeFS.writeFileSync(
    NodePath.join(resDir, "values/styles.xml"),
    `<?xml version="1.0" encoding="utf-8"?>
<resources>
  <style name="AppTheme" parent="Theme.AppCompat.DayNight.NoActionBar" />
</resources>
`,
  );
  NodeFS.writeFileSync(
    NodePath.join(resDir, "values/colors.xml"),
    `<?xml version="1.0" encoding="utf-8"?><resources />`,
  );
  NodeFS.writeFileSync(
    NodePath.join(resDir, "values-night/colors.xml"),
    `<?xml version="1.0" encoding="utf-8"?><resources />`,
  );

  const config = withAndroidModernAlertDialog({ name: "GOAT", slug: "goat" });
  await compileModsAsync(config, { projectRoot, platforms: ["android"] });

  return {
    styles: NodeFS.readFileSync(NodePath.join(resDir, "values/styles.xml"), "utf8"),
    colorsLight: NodeFS.readFileSync(NodePath.join(resDir, "values/colors.xml"), "utf8"),
    colorsNight: NodeFS.readFileSync(NodePath.join(resDir, "values-night/colors.xml"), "utf8"),
    background: NodeFS.readFileSync(
      NodePath.join(resDir, "drawable/alert_dialog_background.xml"),
      "utf8",
    ),
  };
}

describe("withAndroidModernAlertDialog", () => {
  it("adds themed border stroke, monochrome accent, and list-item contrast for OLED dark mode", async () => {
    const { styles, colorsLight, colorsNight, background } = await runAlertDialogPlugin();

    expect(colorsLight).toContain(
      `<color name="alert_dialog_border">${themeVariables.light["--color-border"]}</color>`,
    );
    expect(colorsNight).toContain(
      `<color name="alert_dialog_border">${themeVariables.dark["--color-border"]}</color>`,
    );
    expect(background).toContain('android:color="@color/alert_dialog_border"');
    expect(styles).toContain('name="textColorAlertDialogListItem"');
    expect(styles).toContain('name="android:textColorAlertDialogListItem"');
    expect(styles).toContain('name="colorAccent"');
    expect(styles).toContain('name="android:colorAccent"');
  });
});
