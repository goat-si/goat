import { readFileSync, readdirSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vite-plus/test";

import { resolveMarkdownFontSizes } from "../../src/lib/appearancePreferences.ts";
import {
  FEED_EVENT_NAMES,
  FEED_ROW_KINDS,
  TEXT_LANES_BY_KIND,
  WEBVIEW_ROW_KINDS,
  type RowBatch,
} from "./src/contract.ts";
import {
  PinnedTailAnchor,
  WebViewLru,
  classifyFeedLink,
  htmlRenderAllowsNavigation,
  mcpAppAllowsNavigation,
  type WebViewPressure,
} from "./src/policies.ts";
import { applyRowBatch, emptyFeedState, summarizeRows } from "./src/reducer.ts";
import {
  FEED_THEME_COLOR_VARIABLES,
  feedTypographyFromMarkdownSizes,
  threadFeedThemeFromVariables,
} from "./src/theme.ts";

const here = (path: string) => fileURLToPath(new URL(path, import.meta.url));
const readJson = (path: string): any => JSON.parse(readFileSync(here(path), "utf8"));
const rowBatches = readJson("./tests/fixtures/row-batches.json");
const policies = readJson("./tests/fixtures/policies.json");

describe("row batch reducer (shared fixture)", () => {
  for (const testCase of rowBatches.cases) {
    it(testCase.name, () => {
      let state = emptyFeedState();
      testCase.steps.forEach((step: { batch: RowBatch; expect: any }, index: number) => {
        const before = summarizeRows(state);
        const result = applyRowBatch(state, step.batch);
        if (step.expect.accepted) {
          expect(result.result, "step " + index).toEqual({
            accepted: true,
            revision: step.expect.revision,
            diff: step.expect.diff,
          });
          expect(summarizeRows(result.state), "step " + index).toEqual(step.expect.rows);
        } else {
          expect(result.result, "step " + index).toEqual({
            accepted: false,
            revision: step.expect.revision,
            reason: step.expect.reason,
            opIndex: step.expect.opIndex,
          });
          // A rejected batch never half-applies.
          expect(summarizeRows(result.state), "step " + index).toEqual(before);
          expect(result.state).toBe(state);
        }
        state = result.state;
      });
    });
  }

  it("covers every row kind and keeps lanes to the kinds that stream", () => {
    expect(FEED_ROW_KINDS).toHaveLength(15);
    expect(WEBVIEW_ROW_KINDS).toEqual(["htmlRender", "mcpApp"]);
    const inserted = new Set<string>();
    for (const testCase of rowBatches.cases) {
      for (const step of testCase.steps) {
        if (!step.expect.accepted) continue;
        for (const op of step.batch.ops) {
          for (const row of op.rows ?? []) inserted.add(row.kind);
        }
      }
    }
    expect(FEED_ROW_KINDS.filter((kind) => !inserted.has(kind))).toEqual([]);
    expect(TEXT_LANES_BY_KIND.tool).toEqual(["output"]);
  });
});

describe("WebView navigation policy (shared fixture)", () => {
  it("html renders load only their own URL", () => {
    for (const c of policies.htmlRenderNavigation.cases) {
      expect(htmlRenderAllowsNavigation(c.url, policies.htmlRenderNavigation.uri), c.url).toBe(c.allow);
    }
  });

  it("MCP apps keep the existing navigation rule", () => {
    const { appUri, frameDomains, cases } = policies.mcpAppNavigation;
    for (const c of cases) {
      expect(
        mcpAppAllowsNavigation({ url: c.url, isTopFrame: c.isTopFrame }, appUri, frameDomains, c.platform),
        JSON.stringify(c),
      ).toBe(c.allow);
    }
  });
});

describe("WebView LRU pool (shared fixture)", () => {
  it("routes tapped links like the shared markdown link rules and blocks unsafe schemes", () => {
    for (const c of policies.linkTargets) {
      expect(classifyFeedLink(c.href, c.image), JSON.stringify(c.href)).toEqual(c.target);
    }
  });

  it("caps live WebViews at 2, 1 after a memory warning and 0 in the background", () => {
    const pool = new WebViewLru();
    for (const step of policies.webViewLru.steps) {
      let evicted: ReadonlyArray<string>;
      if (step.op === "touch") {
        const result = pool.touch(step.id);
        expect(result.granted, JSON.stringify(step)).toBe(step.granted);
        evicted = result.evicted;
      } else if (step.op === "pressure") {
        evicted = pool.setPressure(step.level as WebViewPressure);
      } else {
        pool.remove(step.id);
        evicted = [];
      }
      expect(pool.live(), JSON.stringify(step)).toEqual(step.live);
      expect(evicted, JSON.stringify(step)).toEqual(step.evicted);
    }
  });
});

describe("pinned-tail anchor (shared fixture)", () => {
  it("follows the tail only while pinned and lets the user scroll away", () => {
    const anchor = new PinnedTailAnchor(policies.pinnedTailAnchor.threshold);
    for (const step of policies.pinnedTailAnchor.steps) {
      const label = JSON.stringify(step);
      if (step.op === "content") {
        expect(anchor.contentChanged(step.contentHeight, step.viewport), label).toBe(step.target);
      } else if (step.op === "scroll") {
        expect(anchor.scrolled(step.offset, step.contentHeight, step.viewport, step.user), label).toEqual(step.emit);
      } else if (step.op === "inset") {
        const result = anchor.insetChanged(step.contentHeight, step.viewport);
        expect(result.target, label).toBe(step.target);
        expect(result.emit, label).toEqual(step.emit);
      } else if (step.op === "repin") {
        const result = anchor.repin(step.contentHeight, step.viewport);
        expect(result.target, label).toBe(step.target);
        expect(result.emit, label).toEqual(step.emit);
      } else if (step.op === "unpin") {
        expect(anchor.unpin(), label).toEqual(step.emit);
      } else {
        anchor.setLiftMode(step.mode);
      }
      expect(anchor.pinned, label).toBe(step.pinned);
      expect(anchor.nearBottom, label).toBe(step.nearBottom);
    }
  });
});

describe("theme payload", () => {
  const variables = readJson("../../generated-uniwind-default-theme-variables.json");
  const status = { running: "#0284c7", done: "#059669", failed: "#e11d48" };

  for (const scheme of ["light", "dark"] as const) {
    it("maps the shipped " + scheme + " variables without inventing colors", () => {
      const typography = feedTypographyFromMarkdownSizes(resolveMarkdownFontSizes(16));
      const result = threadFeedThemeFromVariables(variables[scheme], status, typography);
      if (!result.ok) throw new Error(JSON.stringify(result));
      for (const [role, variable] of Object.entries(FEED_THEME_COLOR_VARIABLES)) {
        expect(result.theme.colors[role as keyof typeof FEED_THEME_COLOR_VARIABLES]).toBe(variables[scheme][variable]);
      }
      expect(result.theme.scheme).toBe(scheme);
    });
  }

  it("takes markdown sizes already scaled by the appearance preference", () => {
    expect(feedTypographyFromMarkdownSizes(resolveMarkdownFontSizes(16))).toMatchObject({
      body: { fontSize: 16, lineHeight: 23 },
      code: { fontSize: 13, lineHeight: 19 },
      headings: [21, 19, 17, 15, 15, 15],
    });
    expect(feedTypographyFromMarkdownSizes(resolveMarkdownFontSizes(20)).body.fontSize).toBe(20);
  });

  it("refuses colors the native side cannot draw instead of guessing", () => {
    const typography = feedTypographyFromMarkdownSizes(resolveMarkdownFontSizes(16));
    const broken = { ...variables.dark, "--color-thread-canvas": "oklch(0.2 0.01 250)" };
    delete broken["--color-md-link"];
    expect(threadFeedThemeFromVariables(broken, status, typography)).toEqual({
      ok: false,
      missing: ["--color-md-link"],
      invalid: ["--color-thread-canvas"],
    });
  });
});

describe("native sources", () => {
  const read = (dir: string) =>
    readdirSync(here(dir))
      .filter((name) => name.endsWith(".swift") || name.endsWith(".kt"))
      .map((name) => readFileSync(here(dir + "/" + name), "utf8"))
      .join("\n");
  const swiftSource = () => read("./ios");
  const kotlinSource = () =>
    read("./android/src/main/java/expo/modules/goatthreadfeed") +
    "\n" +
    read("../../../../native/android/libs/goat-thread-feed-core/src/main/java/si/goat/mobile/threadfeed");

  it("never reloads the whole list and keeps rows native", () => {
    const swift = swiftSource();
    const kotlin = kotlinSource();
    for (const source of [swift, kotlin]) {
      expect(source).not.toMatch(/reloadData\(|notifyDataSetChanged\(|UIHostingConfiguration|ReactRootView/);
      // Production Swift and Kotlin views are dumb views backed by the Rust SSOT (zero duplicated reducers or main-thread DiffUtil).
      expect(source).not.toMatch(
        /\bLinkedRows\b|\bfunc feedValidateRow\b|\bfun feedValidateRow\b|DiffUtil\.calculateDiff|import .*DiffUtil|\bSCHEMAS\b/,
      );
    }
    expect(swift).toContain("reconfigureItems");
    expect(kotlin).toContain("notifyItemChanged(");
    expect(kotlin).not.toContain("submitList(");
  });

  it("reduces batches off the main thread in Rust and exposes the contract functions and events", () => {
    const swift = swiftSource();
    const kotlin = kotlinSource();
    for (const source of [swift, kotlin]) {
      expect(source).toContain('AsyncFunction("applyRowBatch")');
      expect(source).toContain('Function("isBackendAvailable")');
      expect(source).toContain('"structuredBatch"');
      expect(source).toContain('AsyncFunction("evaluateInWebView")');
      expect(source).toContain('AsyncFunction("scrollToRow")');
      expect(source).toContain('Prop("contentPaddingLeft")');
      expect(source).toContain('Prop("contentPaddingRight")');
      for (const event of FEED_EVENT_NAMES) {
        expect(source).toContain('"' + event + '"');
      }
    }
    expect(FEED_EVENT_NAMES).toContain("onVisibleRangeChange");
    expect(FEED_EVENT_NAMES).toContain("onBackgroundTap");
    expect(swift).toContain("DispatchQueue(label:");
    expect(kotlin).toContain("Executors.newSingleThreadExecutor");
    // Android uses ReadableMap (not Map<String, Any?>) so nested nulls like afterId: null never crash Expo's JSI converter.
    expect(kotlin).toContain("Either<String, ReadableMap>");
    // Hot structural path in GoatThreadFeedView.tsx passes structured batches directly without JSON.stringify.
    const tsView = readFileSync(here("./src/GoatThreadFeedView.tsx"), "utf8");
    expect(tsView).toContain("shouldUseLegacyJsonBatch()");
    expect(tsView).toContain("shouldUseLegacyJsonBatch() ? JSON.stringify(batch) : batch");
  });

  it("keeps WebViews sandboxed and the existing bridge shim", () => {
    const swift = swiftSource();
    const kotlin = kotlinSource();
    expect(swift).toContain("WKWebsiteDataStore.nonPersistent()");
    expect(swift).toContain("ReactNativeWebView");
    expect(kotlin).toContain('addJavascriptInterface(');
    expect(kotlin).toContain('"ReactNativeWebView"');
    expect(kotlin).toContain("allowFileAccess = false");
    expect(kotlin).toContain("MIXED_CONTENT_NEVER_ALLOW");
    for (const source of [swift, kotlin]) {
      expect(source).toMatch(/NORMAL_CAP\s*=\s*2/);
      expect(source).toMatch(/MEMORY_WARNING_CAP\s*=\s*1/);
      expect(source).toMatch(/BACKGROUND_CAP\s*=\s*0/);
    }
  });
});
