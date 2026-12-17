import * as NodeFS from "node:fs";
import * as NodeModule from "node:module";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { afterEach, describe, expect, it } from "vite-plus/test";

const require = NodeModule.createRequire(import.meta.url);
const { compileModsAsync } = require("expo/config-plugins");
const withAndroidModernPopupMenu = require("./withAndroidModernPopupMenu.cjs");
const themeVariables = require("../generated-uniwind-default-theme-variables.json");

const projectRoots = [];

afterEach(() => {
  for (const root of projectRoots.splice(0)) NodeFS.rmSync(root, { recursive: true, force: true });
});

async function runPopupMenuPlugin() {
  const projectRoot = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "popup-menu-plugin-"));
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

  const config = withAndroidModernPopupMenu({ name: "GOAT", slug: "goat" });
  await compileModsAsync(config, { projectRoot, platforms: ["android"] });

  return {
    styles: NodeFS.readFileSync(NodePath.join(resDir, "values/styles.xml"), "utf8"),
    colorsLight: NodeFS.readFileSync(NodePath.join(resDir, "values/colors.xml"), "utf8"),
    colorsNight: NodeFS.readFileSync(NodePath.join(resDir, "values-night/colors.xml"), "utf8"),
    background: NodeFS.readFileSync(
      NodePath.join(resDir, "drawable/popup_menu_background.xml"),
      "utf8",
    ),
  };
}

describe("withAndroidModernPopupMenu", () => {
  it("sets framework android: textAppearance attributes for android.widget.PopupMenu dark mode readability", async () => {
    const { styles } = await runPopupMenuPlugin();

    expect(styles).toContain('name="textAppearanceLargePopupMenu"');
    expect(styles).toContain('name="android:textAppearanceLargePopupMenu"');
    expect(styles).toContain('name="textAppearanceSmallPopupMenu"');
    expect(styles).toContain('name="android:textAppearanceSmallPopupMenu"');
    expect(styles).toContain('name="textAppearancePopupMenuHeader"');
    expect(styles).toContain('name="android:textAppearancePopupMenuHeader"');
  });

  it("derives light/night popup surface, text, and border colors from the canonical theme tokens", async () => {
    const { colorsLight, colorsNight, background } = await runPopupMenuPlugin();

    expect(colorsLight).toContain(
      `<color name="popup_menu_background">${themeVariables.light["--color-popover"]}</color>`,
    );
    expect(colorsLight).toContain(
      `<color name="popup_menu_item_text">${themeVariables.light["--color-foreground"]}</color>`,
    );
    expect(colorsLight).toContain(
      `<color name="popup_menu_border">${themeVariables.light["--color-border"]}</color>`,
    );

    expect(colorsNight).toContain(
      `<color name="popup_menu_background">${themeVariables.dark["--color-popover"]}</color>`,
    );
    expect(colorsNight).toContain(
      `<color name="popup_menu_item_text">${themeVariables.dark["--color-foreground"]}</color>`,
    );
    expect(colorsNight).toContain(
      `<color name="popup_menu_border">${themeVariables.dark["--color-border"]}</color>`,
    );

    expect(background).toContain('android:color="@color/popup_menu_border"');
  });
});
