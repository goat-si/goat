// The pane chrome contract that lives in CSS: the bar heights come from the shared tokens, a pane never becomes a layer of its
// own (its terminal draws on a WebGL canvas), and the standing status animations step instead of repainting every frame.
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const src = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const css = (file: string) => readFileSync(resolve(src, file), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
const mux = css("mux/mux.css");
const terminals = css("terminals/terminals.css");
const app = css("app.css");

/** The declarations of every rule whose selector list has a selector ending in `element` (its states included). */
function rulesOf(sheet: string, element: string): string {
  const ends = new RegExp(element.replace(".", "\\.") + "(?:\\[[^\\]]*\\]|:[a-z-]+(?:\\([^)]*\\))?)*$");
  return [...sheet.matchAll(/([^{}]+)\{([^{}]*)\}/g)]
    .filter(([, selectors]) => selectors!.split(",").some((selector) => ends.test(selector.trim())))
    .map(([, , body]) => body!)
    .join("\n");
}

describe("pane chrome CSS", () => {
  it("takes the 40 / 36 / 28 px bars from one set of tokens", () => {
    for (const token of ["--chrome-topbar-h: 40px", "--chrome-tabbar-h: 36px", "--chrome-pane-bar-h: 28px", "--chrome-btn-topbar: 28px", "--chrome-btn-pane: 24px", "--chrome-btn-micro: 20px"]) expect(app).toContain(token);
    expect(rulesOf(mux, ".goat-mux-pane-header")).toContain("height: var(--chrome-pane-bar-h)");
    expect(rulesOf(mux, ".goat-mux-strip")).toContain("height: var(--chrome-tabbar-h)");
    expect(rulesOf(terminals, ".goat-terminals-pane-header")).toContain("height: var(--chrome-pane-bar-h)");
    expect(rulesOf(terminals, ".goat-terminals-tabbar")).toContain("height: var(--chrome-tabbar-h)");
    expect(rulesOf(css("bot-home/splitThread.css"), ".split-thread-header")).toContain("height: var(--chrome-tabbar-h)");
    expect(rulesOf(css("bot-home/botChatTabs.css"), ".bct-bar")).toContain("height: var(--chrome-tabbar-h)");
  });

  it("never makes a pane a compositing or containing layer", () => {
    for (const rules of [rulesOf(mux, ".goat-mux-pane"), rulesOf(terminals, ".goat-terminals-pane")]) {
      expect(rules).toContain("display: flex");
      expect(rules).not.toMatch(/(?:^|[;\s])(?:transform|opacity|filter|backdrop-filter|isolation|contain|will-change)\s*:/);
    }
  });

  it("steps the standing animations and stops them for reduced motion", () => {
    expect(mux).toContain("animation: goat-mux-spin 1.2s steps(12, end) infinite");
    expect(terminals).toContain("animation: goat-terminals-pulse 1.6s steps(2, jump-none) infinite");
    for (const sheet of [mux, terminals]) {
      expect(sheet.match(/animation: [^;]*infinite/g)!.every((rule) => rule.includes("steps("))).toBe(true);
      expect(sheet).toMatch(/prefers-reduced-motion: reduce\)[\s\S]*animation: none/);
    }
  });
});
