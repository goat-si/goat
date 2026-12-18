// @effect-diagnostics nodeBuiltinImport:off - reads real source and theme files on disk.
import * as NodeFS from "node:fs";
import * as NodeModule from "node:module";
import * as NodePath from "node:path";
import { describe, expect, it } from "vite-plus/test";

const mobileRoot = NodePath.resolve(__dirname, "..");
const requireFromMobile = NodeModule.createRequire(NodePath.join(mobileRoot, "package.json"));
const babel: {
  parseSync: (code: string, options: Record<string, unknown>) => unknown;
  traverse: (ast: unknown, visitors: Record<string, (path: BabelPath) => void>) => void;
} = requireFromMobile("@babel/core");
const tailwind: {
  __unstable__loadDesignSystem: (
    css: string,
    options: {
      base: string;
      loadStylesheet: (
        id: string,
        base: string,
      ) => Promise<{ path: string; base: string; content: string }>;
    },
  ) => Promise<{ candidatesToCss: (classes: string[]) => Array<string | null> }>;
} = requireFromMobile("tailwindcss");

interface BabelNode {
  readonly type?: string;
  readonly value?: unknown;
  readonly name?: { readonly name?: unknown } | string;
  readonly key?: { readonly name?: string; readonly value?: string };
  readonly quasis?: ReadonlyArray<{ readonly value: { readonly cooked?: string | null } }>;
}

interface BabelPath {
  readonly node: BabelNode;
  readonly parent: { readonly type: string; readonly name?: { readonly name?: unknown } };
}

const COLOR_UTILITY =
  /^(?:[\w-]+:)*!?(?:bg|text|border(?:-[trblxyse])?|fill|stroke|ring|outline|divide|placeholder|decoration|caret|accent|from|via|to|shadow)-[a-z]/;
// CSS declarations inside template documents look like utilities but are not classes.
const CLASS_TOKEN = /^[\w!:\-[\]/.%#()]*[\w\])%]$/;

const RAW_COLOR_LITERAL = /(#[0-9a-fA-F]{3,8}\b|rgba?\s*\(\s*\d)/;
const SIDE_ACCENT_CLASS = /(?:^|\s)border-[lr]-(?!0\b)\S+/;
const SMALL_TEXT_CLASS = /(?:^|\s)text-\[(?:[0-9]|1[01])px\]/;

// Explicit documented allowlists for the $dev-design CI ratchet.
// Every touched/new file outside these narrow categories MUST pass with zero violations.
const DISJOINT_LANE_PREFIX = "src/features/goat-bot/";

const RAW_COLOR_ALLOWLIST = new Set<string>([
  // Theme token definitions, native bridges, and generated syntax palettes
  "src/lib/mobileTheme.ts",
  "src/lib/mobileThemePaletteColors.ts",
  "src/lib/nativeTheme.ts",
  "src/lib/highlights.generated.ts",
  "src/lib/composerChipPresentation.ts",
  "src/native/enrichedMarkdownStyle.ts",
  "src/features/terminal/terminalTheme.ts",
  "src/features/usage/usageProviders.ts",
  "src/features/usage/fleet/UsageFleetGraph.tsx",
  // Brand logos, media-overlay scrims, webview HTML documents, and OS widgets
  "src/components/ProviderIcon.tsx",
  "src/components/ComposerAttachmentStrip.tsx",
  "src/components/MediaActionsMenu.tsx",
  "src/components/MediaImagePreview.tsx",
  "src/components/MediaVideoPlayer.tsx",
  "src/components/VideoAttachmentTile.tsx",
  "src/components/VideoPreviewModal.tsx",
  "src/components/ui/Button.android.tsx",
  "src/components/ui/Dialog.android.tsx",
  "src/components/ui/FrostedCutout.tsx",
  "src/components/ui/GlassSurface.tsx",
  "src/components/ui/Sheet.tsx",
  "src/components/ui/Toast.tsx",
  "src/features/browser/ThreadBrowserFloat.tsx",
  "src/features/browser/preview-stream-document.ts",
  "src/features/browser/preview-stream.browser.ts",
  "src/features/notes/live-editor/note-editor.browser.ts",
  "src/features/review/ReviewSheet.tsx",
  "src/features/review/nativeReviewDiffAdapter.ts",
  "src/features/review/reviewDiffRendering.tsx",
  "src/widgets/AgentActivity.tsx",
  "src/widgets/SubscriptionUsage.tsx",
  // Legacy untouched files ratcheted pending their dedicated slices
  "src/features/files/thread-file-navigator-pane.tsx",
  "src/features/pull-requests/PullRequestTimeline.tsx",
  "src/features/settings/appearance/sections/ThemeAppearanceSection.tsx",
  "src/features/showcase/mobilePreviewDemo.ts",
  "src/features/threads/ThreadAgentsSheet.tsx",
  "src/features/threads/ThreadBackgroundWorkSheet.tsx",
  "src/features/threads/ThreadQueueControl.tsx",
  "src/features/threads/git/GitOverviewSheet.tsx",
  "src/features/threads/thread-handoff-row.tsx",
  "src/features/threads/useLinkedPullRequestActions.ts",
]);

const GRADIENT_ALLOWLIST = new Set<string>([
  // Brand SVG marks, theme preview swatches & FE-GRADIENT-02 Live Orb velvet sphere exemption (DESIGN.md §1.2.4)
  "src/components/ProviderIcon.tsx",
  "src/features/projects/SourceControlIcon.tsx",
  "src/features/settings/appearance/sections/ThemeAppearanceSection.tsx",
  "src/features/voice-input/LivePresenceOrb.tsx",
  // Scroll-edge fade masks on truncated prose / toolbars
  "src/features/files/ThreadFilesRouteScreen.tsx",
  "src/features/pull-requests/PullRequestDescription.tsx",
  "src/features/pull-requests/PullRequestTimeline.tsx",
  "src/features/threads/CollapsibleUserMessageBody.tsx",
  "src/features/threads/thread-work-log.tsx",
]);

const SMALL_FONT_ALLOWLIST = new Set<string>([
  // Provider glyph micro-monogram inside 20px icon box
  "src/components/ProviderIcon.tsx",
  // Native Android Glance home-screen widget
  "src/widgets/SubscriptionUsage.android.tsx",
  // Dev-only demo preview fixture
  "src/features/workspace/ThreadsTabDemoView.tsx",
]);

const SPARKLES_ALLOWLIST = new Set<string>([]);
const BRAIN_ALLOWLIST = new Set<string>([]);

// Uniwind registers each theme as a variant and exposes the theme's --color-* variables as
// utilities during its Metro build; mirror both so Tailwind resolves classes as the app does.
async function loadMobileDesignSystem() {
  const themeCss = NodeFS.readFileSync(
    NodePath.join(mobileRoot, "generated-uniwind-themes.css"),
    "utf8",
  );
  const themeColors = new Set(
    Array.from(themeCss.matchAll(/(--color-[a-z0-9-]+)\s*:/g), (match) => match[1]),
  );
  const themeNames: ReadonlyArray<string> = JSON.parse(
    NodeFS.readFileSync(NodePath.join(mobileRoot, "generated-uniwind-theme-names.json"), "utf8"),
  );
  const prelude = [
    ...["light", "dark", ...themeNames].map(
      (theme) => `@custom-variant ${theme} (&:where(.${theme}, .${theme} *));`,
    ),
    `@theme { ${Array.from(themeColors, (name) => `${name}: currentColor;`).join(" ")} }`,
  ].join("\n");
  const resolveStylesheet = (id: string, base: string) =>
    id === "tailwindcss"
      ? requireFromMobile.resolve("tailwindcss/index.css")
      : id === "uniwind"
        ? NodePath.join(
            NodePath.dirname(requireFromMobile.resolve("uniwind/package.json")),
            "uniwind.css",
          )
        : NodePath.resolve(base, id);
  return tailwind.__unstable__loadDesignSystem(
    `${prelude}\n${NodeFS.readFileSync(NodePath.join(mobileRoot, "global.css"), "utf8")}`,
    {
      base: mobileRoot,
      loadStylesheet: async (id, base) => {
        const path = resolveStylesheet(id, base);
        return { path, base: NodePath.dirname(path), content: NodeFS.readFileSync(path, "utf8") };
      },
    },
  );
}

interface ParsedSourceInfo {
  readonly file: string;
  readonly strings: ReadonlyArray<{ readonly text: string; readonly className: boolean }>;
  readonly jsxText: ReadonlyArray<string>;
  readonly gradientElements: ReadonlyArray<string>;
  readonly smallFontSizes: ReadonlyArray<number>;
}

const sourceFiles = NodeFS.readdirSync(NodePath.join(mobileRoot, "src"), { recursive: true })
  .map(String)
  .filter((file) => /\.tsx?$/.test(file) && !/\.(test\.tsx?|d\.ts)$/.test(file))
  .map((file) => `src/${file.split(NodePath.sep).join("/")}`)
  .sort();

let parsedCache: ReadonlyArray<ParsedSourceInfo> | null = null;

function getParsedSources(): ReadonlyArray<ParsedSourceInfo> {
  if (parsedCache) return parsedCache;
  parsedCache = sourceFiles.map((file) => {
    const absolute = NodePath.join(mobileRoot, file);
    const ast = babel.parseSync(NodeFS.readFileSync(absolute, "utf8"), {
      filename: absolute,
      cwd: mobileRoot,
      root: mobileRoot,
      caller: { name: "metro", bundler: "metro", platform: "ios" },
    });
    const strings: Array<{ readonly text: string; readonly className: boolean }> = [];
    const jsxText: Array<string> = [];
    const gradientElements: Array<string> = [];
    const smallFontSizes: Array<number> = [];
    babel.traverse(ast, {
      StringLiteral: (path) => {
        strings.push({
          text: typeof path.node.value === "string" ? path.node.value : "",
          className: path.parent.type === "JSXAttribute" && path.parent.name?.name === "className",
        });
      },
      TemplateLiteral: (path) => {
        strings.push({
          text: (path.node.quasis ?? []).map((quasi) => quasi.value.cooked ?? "").join(" "),
          className: false,
        });
      },
      JSXText: (path) => {
        if (typeof path.node.value === "string" && path.node.value.trim().length > 0) {
          jsxText.push(path.node.value);
        }
      },
      JSXOpeningElement: (path) => {
        const elementName =
          typeof path.node.name === "object" && path.node.name !== null
            ? String(path.node.name.name ?? "")
            : "";
        if (elementName === "LinearGradient" || elementName === "RadialGradient") {
          gradientElements.push(elementName);
        }
      },
      ObjectProperty: (path) => {
        const propKey = path.node.key?.name ?? path.node.key?.value;
        const propVal = path.node.value as { readonly type?: string; readonly value?: unknown } | undefined;
        if (
          propKey === "fontSize" &&
          propVal?.type === "NumericLiteral" &&
          typeof propVal.value === "number" &&
          propVal.value < 12
        ) {
          smallFontSizes.push(propVal.value);
        }
      },
    });
    return { file, strings, jsxText, gradientElements, smallFontSizes };
  });
  return parsedCache;
}

describe("mobile colour classes and $dev-design lint gate", () => {
  it("every colour class in mobile source exists in the theme or Tailwind's palette", async () => {
    const designSystem = await loadMobileDesignSystem();
    const undefinedClasses: Array<string> = [];
    for (const { file, strings } of getParsedSources()) {
      for (const { text, className } of strings) {
        const tokens = text.split(/\s+/).filter((token) => CLASS_TOKEN.test(token));
        if (tokens.length === 0) continue;
        const css = designSystem.candidatesToCss(tokens);
        // A string is a class list when it sits in className or another of its tokens compiles.
        const classList = className || (tokens.length > 1 && css.some((rule) => rule !== null));
        if (!classList) continue;
        tokens.forEach((token, index) => {
          if (css[index] === null && COLOR_UTILITY.test(token))
            undefinedClasses.push(`${file}: ${token}`);
        });
      }
    }
    expect(undefinedClasses).toEqual([]);
  });

  it("blocks raw hex/rgba color literals outside mobileTheme.ts and documented allowlists (FE-COLOR-TOKEN-01)", () => {
    const violations: Array<string> = [];
    for (const { file, strings } of getParsedSources()) {
      if (file.startsWith(DISJOINT_LANE_PREFIX) || RAW_COLOR_ALLOWLIST.has(file)) continue;
      for (const { text } of strings) {
        const match = RAW_COLOR_LITERAL.exec(text);
        if (match) {
          violations.push(`${file}: ${match[0]}`);
          break;
        }
      }
    }
    expect(violations).toEqual([]);
  });

  it("blocks border-[lr]- one-sided accent bars outside diff/dividers (FE-SIDE-ACCENT-01)", () => {
    const violations: Array<string> = [];
    for (const { file, strings } of getParsedSources()) {
      if (file.startsWith(DISJOINT_LANE_PREFIX)) continue;
      for (const { text } of strings) {
        if (SIDE_ACCENT_CLASS.test(text)) {
          violations.push(`${file}: ${text}`);
        }
      }
    }
    expect(violations).toEqual([]);
  });

  it("blocks <LinearGradient> and <RadialGradient> in functional components (FE-GRADIENT-02)", () => {
    const violations: Array<string> = [];
    for (const { file, gradientElements } of getParsedSources()) {
      if (file.startsWith(DISJOINT_LANE_PREFIX) || GRADIENT_ALLOWLIST.has(file)) continue;
      if (gradientElements.length > 0) {
        violations.push(`${file}: ${gradientElements.join(", ")}`);
      }
    }
    expect(violations).toEqual([]);
  });

  it("enforces >= 12px typography floor across global.css, typography.ts, and components (FE-TYPO-FLOOR-01)", () => {
    const globalCss = NodeFS.readFileSync(NodePath.join(mobileRoot, "global.css"), "utf8");
    const text3xsMatch = /--text-3xs:\s*(\d+)px/.exec(globalCss);
    expect(Number(text3xsMatch?.[1] ?? 0)).toBeGreaterThanOrEqual(12);

    const violations: Array<string> = [];
    for (const { file, strings, smallFontSizes } of getParsedSources()) {
      if (file.startsWith(DISJOINT_LANE_PREFIX) || SMALL_FONT_ALLOWLIST.has(file)) continue;
      for (const size of smallFontSizes) {
        violations.push(`${file}: fontSize ${size}`);
      }
      for (const { text } of strings) {
        if (SMALL_TEXT_CLASS.test(text)) {
          violations.push(`${file}: ${text}`);
        }
      }
    }
    expect(violations).toEqual([]);
  });

  it("blocks sparkles icon slop in UI source", () => {
    const violations: Array<string> = [];
    for (const { file, strings } of getParsedSources()) {
      if (SPARKLES_ALLOWLIST.has(file)) continue;
      if (strings.some(({ text }) => text === "sparkles")) {
        violations.push(`${file}: sparkles`);
      }
    }
    expect(violations).toEqual([]);
  });

  it("blocks sparkles SF symbols and hardcoded systemBlue tint in iOS native Swift modules", () => {
    const modulesDir = NodePath.join(mobileRoot, "modules");
    const swiftFiles: Array<string> = [];
    const walkSwift = (dir: string) => {
      for (const entry of NodeFS.readdirSync(dir, { withFileTypes: true })) {
        const full = NodePath.join(dir, entry.name);
        if (entry.isDirectory()) {
          if (entry.name === "tests" || entry.name === "build" || entry.name === "Vendor") continue;
          walkSwift(full);
        } else if (entry.name.endsWith(".swift")) {
          swiftFiles.push(full);
        }
      }
    };
    walkSwift(modulesDir);
    expect(swiftFiles.length).toBeGreaterThan(10);

    const violations: Array<string> = [];
    for (const file of swiftFiles) {
      const source = NodeFS.readFileSync(file, "utf8");
      const rel = NodePath.relative(mobileRoot, file);
      if (/"sparkles"/.test(source)) {
        violations.push(`${rel}: hardcoded "sparkles" SF Symbol`);
      }
      if (/(?:UIColor)?\.systemBlue\b/.test(source)) {
        violations.push(`${rel}: hardcoded .systemBlue tint`);
      }
    }
    expect(violations).toEqual([]);
  });

  it("blocks anatomical brain icon slop in UI source", () => {
    const violations: Array<string> = [];
    for (const { file, strings } of getParsedSources()) {
      if (BRAIN_ALLOWLIST.has(file)) continue;
      if (strings.some(({ text }) => text === "brain")) {
        violations.push(`${file}: brain`);
      }
    }
    expect(violations).toEqual([]);
  });

  it("blocks em-dash (—) copy slop in UI string literals", () => {
    const violations: Array<string> = [];
    for (const { file, strings, jsxText } of getParsedSources()) {
      if (file.startsWith(DISJOINT_LANE_PREFIX)) continue;
      for (const { text } of strings) {
        if (text.includes("—")) {
          violations.push(`${file}: ${text.slice(0, 60)}`);
        }
      }
      for (const text of jsxText) {
        if (text.includes("—")) {
          violations.push(`${file}: ${text.trim().slice(0, 60)}`);
        }
      }
    }
    expect(violations).toEqual([]);
  });
});
