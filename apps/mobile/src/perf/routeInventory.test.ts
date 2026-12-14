// @effect-diagnostics nodeBuiltinImport:off - parses real route sources and the app config on disk.
import * as NodeFS from "node:fs";
import * as NodeModule from "node:module";
import * as NodePath from "node:path";
import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("../lib/rootNavigation", () => ({ rootNavigationRef: {} }));
// Keep app config parsing independent of local env files and build credentials (as app.config.test.ts does).
vi.mock("../../../../scripts/lib/public-config.ts", () => ({
  loadRepoEnv: () => ({ APP_VARIANT: process.env.APP_VARIANT }),
}));

import { FORWARD_NAVIGATION_ACTIONS } from "./navigationTrace";
import { MOBILE_ROUTE_INVENTORY, navMarkForTransition, routeGroupOf } from "./routeInventory";

interface AstNode {
  readonly type: string;
  readonly [field: string]: unknown;
}
interface AstPath {
  readonly node: AstNode;
  readonly parentPath: AstPath | null;
}

const MOBILE_ROOT = NodePath.resolve(__dirname, "../..");
const babel = NodeModule.createRequire(NodePath.join(MOBILE_ROOT, "package.json"))("@babel/core") as {
  parseSync(code: string, options: Record<string, unknown>): AstNode | null;
  traverse(ast: AstNode, visitors: Record<string, (path: AstPath) => void>): void;
};

function read(relative: string): string {
  return NodeFS.readFileSync(NodePath.join(MOBILE_ROOT, relative), "utf8");
}

/** Every \`Name: createNativeStackScreen(...)\` property in a source file, and whether it sits under a __DEV__ test. */
function stackRoutes(relative: string): Array<{ readonly name: string; readonly devOnly: boolean }> {
  const ast = babel.parseSync(read(relative), {
    babelrc: false,
    configFile: false,
    filename: relative,
    sourceType: "module",
    parserOpts: { plugins: ["typescript", ...(relative.endsWith(".tsx") ? ["jsx"] : [])] },
  });
  if (ast === null) throw new Error(`could not parse ${relative}`);
  const routes: Array<{ name: string; devOnly: boolean }> = [];
  babel.traverse(ast, {
    ObjectProperty: (path) => {
      const value = path.node.value as AstNode;
      const callee = value.type === "CallExpression" ? (value.callee as AstNode) : null;
      if (callee?.type !== "Identifier" || callee.name !== "createNativeStackScreen") return;
      const key = path.node.key as AstNode;
      const name = key.type === "Identifier" ? String(key.name) : String(key.value);
      let devOnly = false;
      for (let parent = path.parentPath; parent !== null; parent = parent.parentPath) {
        const test = parent.node.type === "ConditionalExpression" ? (parent.node.test as AstNode) : null;
        if (test?.type === "Identifier" && test.name === "__DEV__") devOnly = true;
      }
      routes.push({ name, devOnly });
    },
  });
  return routes;
}

const ROUTES = [...stackRoutes("src/Stack.tsx"), ...stackRoutes("src/features/settings/goat-settings-screens.ts")];

describe("route inventory", () => {
  it("lists every root-stack route exactly once, and nothing else", () => {
    const names = ROUTES.map((route) => route.name);
    expect(new Set(names).size).toBe(names.length);
    expect([...names].sort()).toEqual([...MOBILE_ROUTE_INVENTORY.keys()].sort());
  });

  it("registers 102 routes in release builds plus the dev-only ones in the dev group", () => {
    const release = ROUTES.filter((route) => !route.devOnly);
    expect(release).toHaveLength(102);
    expect(routeGroupOf("SettingsConnectors")).toBe("settings");
    expect(release.every((route) => routeGroupOf(route.name) !== "dev")).toBe(true);
    expect(ROUTES.filter((route) => route.devOnly).map((route) => route.name)).toEqual(
      [...MOBILE_ROUTE_INVENTORY].filter(([, group]) => group === "dev").map(([name]) => name),
    );
  });

  it("parses routes that really reach the stack", () => {
    const stack = read("src/Stack.tsx");
    expect(stack).toMatch(/const SETTINGS_SCREENS = \{[\s\S]*?\.\.\.goatSettingsScreens\(SETTINGS_PAGE_OPTIONS\),\s*\};/);
    expect(stack).toMatch(/screens: \{[\s\S]*?\.\.\.SETTINGS_SCREENS,[\s\S]*?\}/);
    expect(read("src/features/settings/goat-settings-screens.ts")).toMatch(/export function goatSettingsScreens/);
  });

  it("maps the Part 12 navigation marks onto existing routes", () => {
    expect(navMarkForTransition("Home", "GoatBot")).toBe("NAV-02");
    expect(navMarkForTransition("Thread", "GoatBot")).toBe("NAV-02");
    expect(navMarkForTransition("GoatBot", "Thread")).toBe("NAV-03");
    expect(navMarkForTransition("Home", "Thread")).toBe("NAV-04");
    expect(navMarkForTransition("Thread", "Thread")).toBeNull();
    expect(navMarkForTransition("Settings", "Thread")).toBeNull();
    expect(navMarkForTransition("Home", "Settings")).toBeNull();
    for (const name of ["Home", "GoatBot", "Thread"]) expect(MOBILE_ROUTE_INVENTORY.has(name)).toBe(true);
    expect(routeGroupOf("NoSuchRoute")).toBe("unknown");
  });

  it("follows the workspace router's open-detail action by its real name", () => {
    expect(read("src/features/workspace/workspace-detail-selection.ts")).toContain(
      'const SELECT_WORKSPACE_DETAIL = "SELECT_WORKSPACE_DETAIL";',
    );
    expect(FORWARD_NAVIGATION_ACTIONS.has("SELECT_WORKSPACE_DETAIL")).toBe(true);
  });
});

describe("120 Hz on ProMotion iPhones", () => {
  // Expo's SDK 58 prebuild template (expo-template-bare-minimum, ios/HelloWorld/Info.plist) sets
  // CADisableMinimumFrameDurationOnPhone to true, and ios.infoPlist keys merge on top of it. These checks keep the
  // app on that template and stop any config or plugin from turning the key off.
  it.each([undefined, "development", "preview", "production"])(
    "never sets CADisableMinimumFrameDurationOnPhone to false (APP_VARIANT=%j)",
    async (variant) => {
      vi.resetModules();
      vi.stubEnv("APP_VARIANT", variant);
      const config = (await import("../../app.config.ts")).default;
      vi.unstubAllEnvs();
      const value = (config.ios?.infoPlist as Record<string, unknown> | undefined)?.CADisableMinimumFrameDurationOnPhone;
      expect(value === undefined || value === true).toBe(true);
    },
  );

  it("prebuilds from the default template and no plugin touches the key", () => {
    const scripts = (JSON.parse(read("package.json")) as { scripts: Record<string, string> }).scripts;
    const prebuilds = Object.values(scripts).filter((script) => script.includes("expo prebuild"));
    expect(prebuilds.length).toBeGreaterThan(0);
    expect(prebuilds.filter((script) => script.includes("--template"))).toEqual([]);
    const plugins = NodeFS.readdirSync(NodePath.join(MOBILE_ROOT, "plugins"), { recursive: true }).map(String);
    for (const file of plugins.filter((name) => /\.[cm]?[jt]s$/.test(name))) {
      expect(read(NodePath.join("plugins", file))).not.toContain("CADisableMinimumFrameDurationOnPhone");
    }
  });
});
