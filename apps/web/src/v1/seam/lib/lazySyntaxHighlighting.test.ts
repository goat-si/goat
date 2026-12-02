import path from "node:path";
import { fileURLToPath } from "node:url";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { DiffsHighlighter, ThemedToken, TokensResult } from "@pierre/diffs";
import { v1Aliases } from "../../../../vite-plugin-v1.ts";

const diffsMock = vi.hoisted(() => {
  const setCustomExtension = vi.fn();
  const registerCustomTheme = vi.fn();
  const getResolvedOrResolveTheme = vi.fn();
  const getSharedHighlighter = vi.fn();
  const renderTokenLines = vi.fn((lines: ThemedToken[][]) =>
    lines.map((line) => ({
      type: "element" as const,
      tagName: "span" as const,
      properties: { class: "line", "data-pierre-bound": "true" },
      children: line.map((token) => ({
        type: "element" as const,
        tagName: "span" as const,
        properties: token.color ? { style: `color:${token.color}` } : {},
        children: [{ type: "text" as const, value: token.content }],
      })),
    })),
  );
  return {
    setCustomExtension,
    registerCustomTheme,
    getResolvedOrResolveTheme,
    getSharedHighlighter,
    renderTokenLines,
  };
});

vi.mock("@pierre/diffs", () => ({
  setCustomExtension: diffsMock.setCustomExtension,
  registerCustomTheme: diffsMock.registerCustomTheme,
  getResolvedOrResolveTheme: diffsMock.getResolvedOrResolveTheme,
  getSharedHighlighter: diffsMock.getSharedHighlighter,
  renderTokenLines: diffsMock.renderTokenLines,
}));

vi.mock("@goat/client-runtime/assembly-highlighting", () => ({}));

function makeFakeHighlighter(): DiffsHighlighter {
  const dispose = vi.fn();
  const enqueue = vi.fn((chunk: string) => {
    const parts = chunk.split("\n");
    const stable: ThemedToken[] = [];
    for (let i = 0; i < parts.length - 1; i += 1) {
      stable.push({ content: parts[i] ?? "", offset: 0, color: "#112233" });
      stable.push({ content: "\n", offset: 0 });
    }
    const last = parts[parts.length - 1] ?? "";
    const unstable: ThemedToken[] = last ? [{ content: last, offset: 0, color: "#445566" }] : [];
    return { stable, unstable };
  });
  return {
    codeToTokens: vi.fn((code: string): TokensResult => ({
      fg: "#111111",
      bg: "#ffffff",
      tokens: code
        ? code.split("\n").map((line) => [{ content: line, offset: 0, color: "#112233" }])
        : [],
    })),
    createStreamTokenizer: vi.fn(() => ({ enqueue, dispose })),
  } as unknown as DiffsHighlighter;
}

describe("lazySyntaxHighlighting & lazyIncrementalHighlighting", () => {
  beforeEach(() => {
    vi.resetModules();
    diffsMock.setCustomExtension.mockReset();
    diffsMock.registerCustomTheme.mockReset();
    diffsMock.getResolvedOrResolveTheme.mockReset();
    diffsMock.getSharedHighlighter.mockReset();
    diffsMock.renderTokenLines.mockClear();
  });

  it("exports PREFERRED_HIGHLIGHTER without eagerly calling @pierre/diffs", async () => {
    const mod = await import("./lazySyntaxHighlighting.ts");
    expect(mod.PREFERRED_HIGHLIGHTER).toBe("highlights");
    expect(diffsMock.setCustomExtension).not.toHaveBeenCalled();
    expect(diffsMock.getSharedHighlighter).not.toHaveBeenCalled();
    expect(diffsMock.registerCustomTheme).not.toHaveBeenCalled();
  });

  it("loads requested languages on demand, registers custom extensions once, and caches promises", async () => {
    const fakeTs = makeFakeHighlighter();
    const fakeRust = makeFakeHighlighter();
    diffsMock.getSharedHighlighter
      .mockResolvedValueOnce(fakeTs)
      .mockResolvedValueOnce(fakeRust);

    const mod = await import("./lazySyntaxHighlighting.ts");
    const first = mod.getSyntaxHighlighterPromise("typescript");
    const cached = mod.getSyntaxHighlighterPromise("typescript");
    expect(cached).toBe(first);
    expect(await first).toBe(fakeTs);

    expect(diffsMock.setCustomExtension).toHaveBeenCalledTimes(3);
    expect(diffsMock.setCustomExtension).toHaveBeenCalledWith("luau", "lua");
    expect(diffsMock.setCustomExtension).toHaveBeenCalledWith("xsl", "xml");
    expect(diffsMock.setCustomExtension).toHaveBeenCalledWith("xslt", "xml");

    expect(diffsMock.registerCustomTheme).toHaveBeenCalledTimes(2);
    expect(diffsMock.registerCustomTheme).toHaveBeenCalledWith("goat-light", expect.any(Function), "zed");
    expect(diffsMock.registerCustomTheme).toHaveBeenCalledWith("goat-dark", expect.any(Function), "zed");

    expect(diffsMock.getSharedHighlighter).toHaveBeenNthCalledWith(1, {
      themes: ["pierre-light", "goat-dark", "goat-light"],
      langs: ["typescript"],
      preferredHighlighter: "highlights",
    });

    const second = await mod.getSyntaxHighlighterPromise("rust");
    expect(second).toBe(fakeRust);
    expect(diffsMock.setCustomExtension).toHaveBeenCalledTimes(3);
    expect(diffsMock.registerCustomTheme).toHaveBeenCalledTimes(2);
    expect(diffsMock.getSharedHighlighter).toHaveBeenNthCalledWith(2, {
      themes: ["pierre-light", "goat-dark", "goat-light"],
      langs: ["rust"],
      preferredHighlighter: "highlights",
    });
  });

  it("registers readableSyntaxTheme at most once across both lazy and static import paths", async () => {
    const fakeTs = makeFakeHighlighter();
    diffsMock.getSharedHighlighter.mockResolvedValue(fakeTs);

    // Order 1: lazy path first, then static v1/lib/readableSyntaxTheme.ts import.
    const lazyMod = await import("./lazySyntaxHighlighting.ts");
    await lazyMod.getSyntaxHighlighterPromise("typescript");
    expect(diffsMock.registerCustomTheme).toHaveBeenCalledTimes(2);

    await import("../../lib/readableSyntaxTheme.ts");
    expect(diffsMock.registerCustomTheme).toHaveBeenCalledTimes(2);

    // Order 2: static v1/lib/readableSyntaxTheme.ts import first, then lazy path.
    vi.resetModules();
    diffsMock.registerCustomTheme.mockReset();
    diffsMock.getSharedHighlighter.mockResolvedValue(fakeTs);

    await import("../../lib/readableSyntaxTheme.ts");
    expect(diffsMock.registerCustomTheme).toHaveBeenCalledTimes(2);

    const freshLazyMod = await import("./lazySyntaxHighlighting.ts");
    await freshLazyMod.getSyntaxHighlighterPromise("typescript");
    expect(diffsMock.registerCustomTheme).toHaveBeenCalledTimes(2);
  });

  it("does not fall back to 'text' or poison the cache on transient loadDiffsModule() failure", async () => {
    const fakeTs = makeFakeHighlighter();
    diffsMock.getSharedHighlighter.mockResolvedValueOnce(fakeTs);

    const mod = await import("./lazySyntaxHighlighting.ts");
    const transientError = new Error("transient chunk load failure");
    let attempts = 0;
    mod.__setDiffsModuleLoaderForTests(async () => {
      attempts += 1;
      if (attempts === 1) {
        throw transientError;
      }
      const [diffsMod] = await Promise.all([
        import("@pierre/diffs"),
        import("@goat/client-runtime/assembly-highlighting"),
        import("../../lib/readableSyntaxTheme.ts"),
      ]);
      return diffsMod;
    });

    await expect(mod.getSyntaxHighlighterPromise("typescript")).rejects.toThrow(
      "transient chunk load failure",
    );
    // Must not attempt a "text" fallback when module loading itself failed.
    expect(attempts).toBe(1);
    expect(diffsMock.getSharedHighlighter).not.toHaveBeenCalled();

    // Retry for the same language must not hit a poisoned rejection or a cached "text" fallback.
    const retryPromise = mod.getSyntaxHighlighterPromise("typescript");
    await expect(retryPromise).resolves.toBe(fakeTs);
    expect(attempts).toBe(2);
    expect(diffsMock.getSharedHighlighter).toHaveBeenCalledTimes(1);
    expect(diffsMock.getSharedHighlighter).toHaveBeenCalledWith({
      themes: ["pierre-light", "goat-dark", "goat-light"],
      langs: ["typescript"],
      preferredHighlighter: "highlights",
    });
    expect(diffsMock.registerCustomTheme).toHaveBeenCalledTimes(2);

    mod.__setDiffsModuleLoaderForTests(null);
  });

  it("falls back to 'text' when getSharedHighlighter fails and evicts rejected entries so retries succeed", async () => {
    const fakeText = makeFakeHighlighter();
    diffsMock.getSharedHighlighter
      .mockRejectedValueOnce(new Error("unknown language"))
      .mockResolvedValueOnce(fakeText);

    const mod = await import("./lazySyntaxHighlighting.ts");
    const resolved = await mod.getSyntaxHighlighterPromise("nonexistent-lang");
    expect(resolved).toBe(fakeText);
    expect(diffsMock.getSharedHighlighter).toHaveBeenNthCalledWith(2, {
      themes: ["pierre-light", "goat-dark", "goat-light"],
      langs: ["text"],
      preferredHighlighter: "highlights",
    });

    // When both the requested language and the 'text' fallback fail, evict BOTH cache entries.
    vi.resetModules();
    diffsMock.getSharedHighlighter
      .mockRejectedValueOnce(new Error("unknown language"))
      .mockRejectedValueOnce(new Error("text load failed"))
      .mockResolvedValueOnce(fakeText);
    const freshMod = await import("./lazySyntaxHighlighting.ts");
    await expect(freshMod.getSyntaxHighlighterPromise("bad-lang")).rejects.toThrow("text load failed");
    await expect(freshMod.getSyntaxHighlighterPromise("bad-lang")).resolves.toBe(fakeText);
  });

  it("supports highlightCodeToHast and createIncrementalHighlightedDocument with fallback and bound renderTokenLines", async () => {
    const fakeHighlighter = makeFakeHighlighter();
    const inc = await import("./lazyIncrementalHighlighting.ts");

    // Works standalone via plain-token fallback before getSyntaxHighlighterPromise binds renderTokenLines.
    const fallbackRoot = inc.highlightCodeToHast(fakeHighlighter, "const x = 1;", "typescript", "pierre-light");
    expect(fallbackRoot.type).toBe("root");
    expect(diffsMock.renderTokenLines).not.toHaveBeenCalled();

    // Once getSyntaxHighlighterPromise resolves, bound renderTokenLines from @pierre/diffs is used.
    diffsMock.getSharedHighlighter.mockResolvedValueOnce(fakeHighlighter);
    const syntax = await import("./lazySyntaxHighlighting.ts");
    const loaded = await syntax.getSyntaxHighlighterPromise("typescript");

    const boundRoot = inc.highlightCodeToHast(loaded, "let a = 1;\nlet b = 2;", "typescript", "goat-dark");
    expect(boundRoot.type).toBe("root");
    expect(diffsMock.renderTokenLines).toHaveBeenCalled();

    const doc = inc.createIncrementalHighlightedDocument(loaded, "typescript", "goat-dark");
    const step1 = doc("line1\npart");
    const step2 = doc("line1\npart2\nfinal");
    expect(step1.type).toBe("root");
    expect(step2.type).toBe("root");

    // CRLF resets tokenizer and falls back to full highlightCodeToHast path.
    const crlf = doc("a\r\nb");
    expect(crlf.type).toBe("root");
    doc.dispose();
  });

  it("redirects only cold-boot syntaxHighlighting importers while keeping real v1 syntaxHighlighting for lazy diff consumers", async () => {
    const webRoot = fileURLToPath(new URL("../../../../", import.meta.url));
    const plugin = v1Aliases(webRoot);
    const resolveId = typeof plugin.resolveId === "function" ? plugin.resolveId : plugin.resolveId?.handler;
    expect(resolveId).toBeTypeOf("function");

    const resolvedTargets: string[] = [];
    const ctx = {
      resolve: async (target: string) => {
        resolvedTargets.push(target);
        return { id: target };
      },
    };

    const markdownCodeBlock = path.join(webRoot, "src", "v1", "components", "chat", "MarkdownCodeBlock.tsx");
    const highlightedTokens = path.join(webRoot, "src", "v1", "components", "chat", "HighlightedTokens.tsx");
    const v2ItemInspector = path.join(webRoot, "src", "v1", "components", "chat", "V2ItemInspector.tsx");
    const chatMarkdown = path.join(webRoot, "src", "v1", "components", "ChatMarkdown.tsx");
    const fileSurfaceChrome = path.join(webRoot, "src", "v1", "components", "files", "fileSurfaceChrome.tsx");
    const diffPanel = path.join(webRoot, "src", "v1", "components", "DiffPanel.tsx");
    const diffWorkerPool = path.join(webRoot, "src", "v1", "components", "DiffWorkerPoolProvider.tsx");
    const filePreviewPanel = path.join(webRoot, "src", "v1", "components", "files", "FilePreviewPanel.tsx");
    const readOnlySourcePreview = path.join(webRoot, "src", "v1", "components", "files", "ReadOnlySourcePreview.tsx");
    const settingsFontPreviews = path.join(webRoot, "src", "v1", "components", "settings", "SettingsFontPreviews.tsx");
    const inlineDiffCode = path.join(webRoot, "src", "v1", "seam", "components", "chat", "FileChangeInlineDiffCode.tsx");

    // Cold-boot importers redirect to lazySyntaxHighlighting.ts (including query-suffixed & non-normalized paths).
    await resolveId?.call(ctx as never, "../../lib/syntaxHighlighting", `${markdownCodeBlock}?import`, {} as never);
    await resolveId?.call(ctx as never, "../../lib/syntaxHighlighting", highlightedTokens, {} as never);
    await resolveId?.call(ctx as never, "../../lib/syntaxHighlighting", v2ItemInspector, {} as never);
    await resolveId?.call(ctx as never, "../../lib/incrementalHighlighting", markdownCodeBlock, {} as never);
    await resolveId?.call(ctx as never, "../lib/diffRendering", chatMarkdown, {} as never);
    await resolveId?.call(ctx as never, "~/lib/diffRendering", fileSurfaceChrome, {} as never);

    expect(resolvedTargets).toEqual([
      path.join(webRoot, "src", "v1", "seam", "lib", "lazySyntaxHighlighting.ts"),
      path.join(webRoot, "src", "v1", "seam", "lib", "lazySyntaxHighlighting.ts"),
      path.join(webRoot, "src", "v1", "seam", "lib", "lazySyntaxHighlighting.ts"),
      path.join(webRoot, "src", "v1", "seam", "lib", "lazyIncrementalHighlighting.ts"),
      path.join(webRoot, "src", "v1", "seam", "lib", "lazyDiffTheme.ts"),
      path.join(webRoot, "src", "v1", "seam", "lib", "lazyDiffTheme.ts"),
    ]);

    // Already-lazy @pierre/diffs consumers keep real v1/lib/syntaxHighlighting.ts (never redirected to lazySyntaxHighlighting.ts).
    const lazySyntaxPath = path.join(webRoot, "src", "v1", "seam", "lib", "lazySyntaxHighlighting.ts");
    const realSyntaxPath = path.join(webRoot, "src", "v1", "lib", "syntaxHighlighting");
    for (const [spec, importer, expected] of [
      ["../lib/syntaxHighlighting", diffPanel, null],
      ["../lib/syntaxHighlighting", diffWorkerPool, null],
      ["~/lib/syntaxHighlighting", filePreviewPanel, { id: realSyntaxPath }],
      ["~/lib/syntaxHighlighting", readOnlySourcePreview, { id: realSyntaxPath }],
      ["../../lib/syntaxHighlighting", settingsFontPreviews, null],
      ["../../../lib/syntaxHighlighting.ts", inlineDiffCode, null],
    ] as const) {
      const res = await resolveId?.call(ctx as never, spec, importer, {} as never);
      expect(res).toEqual(expected);
      expect(res).not.toEqual({ id: lazySyntaxPath });
    }

    // DiffPanel keeps the real diffRendering.ts (which needs parseDiffFromFile / getRenderablePatch).
    const diffPanelRes = await resolveId?.call(ctx as never, "../lib/diffRendering", diffPanel, {} as never);
    expect(diffPanelRes).toBeNull();

    // All @v1/surfaces/* subpath barrels resolve cleanly.
    for (const [spec, file] of [
      ["@v1/surfaces", "surfaces.ts"],
      ["@v1/surfaces/settings", "surfaces-settings.ts"],
      ["@v1/surfaces/fleet", "surfaces-fleet.ts"],
      ["@v1/surfaces/usage", "surfaces-usage.ts"],
      ["@v1/surfaces/inbox", "surfaces-inbox.ts"],
      ["@v1/surfaces/right-panel", "surfaces-right-panel.ts"],
      ["@v1/surfaces/terminal", "surfaces-terminal.ts"],
      ["@v1/surfaces/fixture", "surfaces-fixture.ts"],
    ] as const) {
      const result = await resolveId?.call(ctx as never, spec, path.join(webRoot, "src", "App.tsx"), {} as never);
      expect(result).toBe(path.join(webRoot, "src", "v1", "seam", "goat2", file));
    }
  });
});
