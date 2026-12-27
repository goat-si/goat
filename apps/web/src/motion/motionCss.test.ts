import { readdirSync, readFileSync } from "node:fs";
import { relative, resolve } from "node:path";
import { describe, expect, it } from "vitest";

const cssPath = resolve(import.meta.dirname, "./motion.css");
const webSrc = resolve(import.meta.dirname, "..");

/** The selectors of the html[data-motion-rest="true"] block, without the html prefix. */
function restSelectors(css: string): string[] {
  const restStart = css.indexOf('html[data-motion-rest="true"]');
  const restBlock = css.slice(restStart, css.indexOf("{", restStart));
  return restBlock
    .split(",")
    .map((selector) => selector.replace('html[data-motion-rest="true"]', "").trim())
    .filter(Boolean);
}

/** The rule (selector and its own declarations) that holds the declaration at `index`. */
function enclosingRule(css: string, index: number): { selector: string; body: string } {
  let depth = 0;
  let open = index;
  for (; open >= 0; open -= 1) {
    const char = css[open];
    if (char === "}") depth += 1;
    if (char === "{") {
      if (depth === 0) break;
      depth -= 1;
    }
  }
  const selectorStart = Math.max(css.lastIndexOf("}", open - 1), css.lastIndexOf("{", open - 1), css.lastIndexOf(";", open - 1)) + 1;
  let close = open + 1;
  for (let nested = 0; close < css.length; close += 1) {
    if (css[close] === "{") nested += 1;
    if (css[close] === "}") {
      if (nested === 0) break;
      nested -= 1;
    }
  }
  return {
    selector: css.slice(selectorStart, open).replace(/\/\*[\s\S]*?\*\//g, "").trim(),
    body: css.slice(open + 1, close),
  };
}

// The running indicators the 2026-12 Nightly profile found looping forever past the 20 s rest (lane L6).
const AMBIENT_INDICATORS = [
  { file: "bot-home/botChatPolish.css", selector: ".bot-active-work-dot" },
  { file: "mux/mux.css", selector: ".goat-mux-spinner" },
  { file: "terminals/terminals.css", selector: '.goat-terminals-dot[data-status="working"]' },
  { file: "settings/memory/memoryStyles.css", selector: ".memory-dream-spinner" },
  { file: "settings/setup/setupChecklist.css", selector: ".goat2-setup-spinner" },
  { file: "onboarding/welcomeProviders.css", selector: ".welcome-provider-skeleton" },
  { file: "onboarding/welcomeProviders.css", selector: ".welcome-provider-progress-indeterminate" },
  { file: "speech/readAloud.css", selector: ".read-aloud-wave-bar" },
] as const;

// Loops the rest gate leaves alone on purpose: the live voice orb and panel follow the audio, not the page's idle
// time, and the Ghostty cursor blink is declared paused and started by its own focus logic.
const INTENTIONALLY_UNGATED = new Set(["voice/liveVoiceOrb.css", "voice/liveVoicePanel.css"]);

// Endless loops written in TypeScript (inline styles and shadow-root or frame stylesheets), each with the text in its
// file that lets the page's rest pause it. A new one needs a gate here, or a class of the motion.css rest list instead.
const repoRoot = resolve(webSrc, "../../..");
const SCRIPT_LOOPS: Readonly<Record<string, string>> = {
  "apps/web/src/pierre-tree-theme.ts": "animation-play-state: var(--goat-tree-loading-state, running)",
  "apps/web/src/lib/liveVisual/liveVisualShellDocument.ts": "html[data-goat-paused='true'] *",
  "packages/provider-icons/src/ProviderChip.tsx": "data-goat-ambient-motion",
};
const SCRIPT_ROOTS = ["apps/web/src", "packages/provider-icons/src", "packages/bot-face/src"];

function loopsForever(source: string): boolean {
  const code = source.replace(/\/\*[\s\S]*?\*\//g, "").replace(/(^|\s)\/\/.*$/gm, "");
  return /animat[^;\n]*\binfinite\b/i.test(code) || /iterations\s*:\s*Infinity\b/.test(code);
}

function cssFiles(dir: string): string[] {
  return readdirSync(dir, { recursive: true, encoding: "utf8" })
    .filter((file) => file.endsWith(".css"))
    .map((file) => resolve(dir, file));
}

describe("motion.css compositor & reduced-motion invariants", () => {
  it("keeps keyframes strictly compositor-only (transform and opacity only)", () => {
    const css = readFileSync(cssPath, "utf8");
    const keyframesBlocks = [...css.matchAll(/@keyframes\s+[\w-]+\s*\{([\s\S]*?)\n\}/g)];
    expect(keyframesBlocks.length).toBeGreaterThanOrEqual(2);

    for (const [, body = ""] of keyframesBlocks) {
      expect(body).not.toMatch(/\b(?:height|width|top|left|right|bottom|margin|padding|background-position|box-shadow|filter)\s*:/);
      expect(body).toMatch(/\b(?:transform|opacity)\s*:/);
    }
  });

  it("never declares standing will-change or @starting-style block opacity replay", () => {
    const css = readFileSync(cssPath, "utf8");
    // Only CSS-variable gated will-change or explicit auto reset is allowed.
    const willChangeDecls = [...css.matchAll(/will-change\s*:\s*([^;]+);/g)].map((m) => m[1]?.trim());
    for (const value of willChangeDecls) {
      expect(
        value === "auto" ||
          value === "auto !important" ||
          value?.startsWith("var(--visible-animation-will-change"),
      ).toBe(true);
    }
    expect(css).not.toContain("@starting-style");
  });

  it("defines 0fr <-> 1fr disclosure grid choreography, 20s idle freeze, and reduced-motion rules", () => {
    const css = readFileSync(cssPath, "utf8");
    expect(css).toContain("grid-template-rows: 0fr");
    expect(css).toContain("grid-template-rows: 1fr");
    expect(css).toContain('html[data-motion-rest="true"]');
    expect(css).toContain("@media (prefers-reduced-motion: reduce)");
    expect(css).toContain('html[data-reduced-motion="true"]');
  });

  it("pauses and disables motion-safe:animate-status-pulse under 20s idle rest and reduced motion", () => {
    const css = readFileSync(cssPath, "utf8");
    expect(css).toContain('html[data-motion-rest="true"] [class*="animate-status-pulse"]');
    expect(css).toContain('html[data-reduced-motion="true"] [class*="animate-status-pulse"]');
  });

  it("pauses infinite Tailwind and ambient animations under data-motion-rest for 0% idle GPU", () => {
    const css = readFileSync(cssPath, "utf8");
    const restStart = css.indexOf('html[data-motion-rest="true"]');
    const restEnd = css.indexOf("}", restStart);
    const restBlock = css.slice(restStart, restEnd + 1);
    for (const token of [
      ".animate-pulse",
      ".animate-spin",
      ".animate-ping",
      ".animate-skeleton",
      ".animate-status-ping",
      '[class*="animate-pulse"]',
      '[class*="animate-spin"]',
      '[class*="animate-ping"]',
      '[class*="animate-skeleton"]',
      '[class*="animate-status-ping"]',
    ]) {
      expect(restBlock).toContain(token);
    }
    expect(restBlock).toContain("animation-play-state: paused !important;");
    expect(restBlock).toContain("will-change: auto !important;");
  });

  it("rest-gates every running indicator and runs it only while observed on screen", () => {
    const rest = restSelectors(readFileSync(cssPath, "utf8"));
    for (const { file, selector } of AMBIENT_INDICATORS) {
      expect(rest, `${selector} in the motion.css rest list`).toContain(selector);
      const css = readFileSync(resolve(webSrc, file), "utf8");
      const declaration = /animation:[^;]*\binfinite\b[^;]*;/g;
      const rules = [...css.matchAll(declaration)]
        .map((match) => enclosingRule(css, match.index))
        .filter((rule) => rule.selector === selector);
      expect(rules, `${file} declares ${selector}'s loop`).toHaveLength(1);
      const body = rules[0]!.body;
      // The play state must come after the animation shorthand, which would reset it to running.
      expect(body.indexOf("animation-play-state: var(--visible-animation-state, paused);")).toBeGreaterThan(body.indexOf("animation:"));
    }
  });

  it("leaves no infinite CSS animation in apps/web outside the rest gate", () => {
    const rest = restSelectors(readFileSync(cssPath, "utf8")).map((selector) => selector.replace(/\s*\*$/, ""));
    const ungated: string[] = [];
    for (const path of cssFiles(webSrc)) {
      const file = relative(webSrc, path).split("\\").join("/");
      if (INTENTIONALLY_UNGATED.has(file)) continue;
      const css = readFileSync(path, "utf8");
      for (const match of css.matchAll(/(^|[;{\s])(animation(?:-iteration-count)?)\s*:([^;]*)\binfinite\b([^;]*);/g)) {
        if (/\bpaused\b/.test(match[3]! + match[4]!)) continue;
        const { selector, body } = enclosingRule(css, match.index);
        const gatedOnScreen = body.includes("animation-play-state: var(--visible-animation-state, paused)");
        const gatedAtRest = rest.some((restSelector) => selector.includes(restSelector));
        if (!gatedOnScreen && !gatedAtRest) ungated.push(`${file}: ${selector}`);
      }
    }
    expect(ungated).toEqual([]);
  });

  it("leaves no infinite animation in TypeScript outside the rest gate", () => {
    const found: string[] = [];
    for (const root of SCRIPT_ROOTS) {
      for (const name of readdirSync(resolve(repoRoot, root), { recursive: true, encoding: "utf8" })) {
        if (!/\.tsx?$/.test(name) || /\.test\.tsx?$/.test(name)) continue;
        const file = root + "/" + name.split("\\").join("/");
        const source = readFileSync(resolve(repoRoot, file), "utf8");
        if (!loopsForever(source)) continue;
        found.push(file);
        expect(source, file + " names its gate").toContain(SCRIPT_LOOPS[file] ?? "a gate in SCRIPT_LOOPS");
      }
    }
    expect(found.sort()).toEqual(Object.keys(SCRIPT_LOOPS).sort());
  });

  it("pauses the file tree's loading glyph through its shadow host at rest", () => {
    const css = readFileSync(cssPath, "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
    const { selector } = enclosingRule(css, css.indexOf("--goat-tree-loading-state: paused;"));
    expect(selector).toBe('html[data-motion-rest="true"] file-tree-container');
  });

  it("pauses the 4 previously ungated infinite CSS animations at rest and disables [data-spin] under reduced motion", () => {
    const liveVoicePanelCss = readFileSync(resolve(webSrc, "voice/liveVoicePanel.css"), "utf8");
    expect(liveVoicePanelCss).toContain('html[data-motion-rest="true"] .goat2-live-streaming-dot');
    expect(liveVoicePanelCss).toContain('html[data-motion-rest="true"] .goat2-live-utterance-waiting > i');
    expect(liveVoicePanelCss).toContain('html[data-motion-rest="true"] .goat2-live-act-state[data-spin] > svg');

    const contextUsageCss = readFileSync(resolve(webSrc, "threads/contextUsage.css"), "utf8");
    expect(contextUsageCss).toContain('html[data-motion-rest="true"] [data-context-busy]');
    expect(contextUsageCss).toContain('html[data-reduced-motion="true"] [data-context-busy]');

    const appCss = readFileSync(resolve(webSrc, "app.css"), "utf8");
    expect(appCss).toContain('html[data-reduced-motion="true"] [data-spin]');
  });
});

describe("microMotion.css view, hover card and placeholder invariants", () => {
  const css = readFileSync(resolve(import.meta.dirname, "./microMotion.css"), "utf8");
  it("animates only compositor properties, once, with no standing will-change", () => {
    const keyframes = [...css.matchAll(/@keyframes\s+[\w-]+\s*\{([\s\S]*?)\n\}/g)];
    expect(keyframes.length).toBeGreaterThanOrEqual(3);
    for (const [, body = ""] of keyframes) {
      expect(body).not.toMatch(/\b(?:height|width|top|left|right|bottom|margin|padding|box-shadow|filter|backdrop-filter)\s*:/);
      expect(body).toMatch(/\b(?:transform|opacity)\s*:/);
    }
    expect(css.replace(/\/\*[\s\S]*?\*\//g, "")).not.toMatch(/will-change|infinite|transition\s*:/);
  });
  it("turns every animated selector off under both reduced-motion switches", () => {
    for (const selector of ["[data-goat-view-enter]", "[data-thread-hover-preview-card]", "[data-goat-skeleton-delay]"]) {
      const media = css.slice(css.indexOf("@media (prefers-reduced-motion: reduce)"));
      expect(media).toContain(selector);
      expect(css).toContain('html[data-reduced-motion="true"] ' + selector);
    }
  });
});

