// P4-C entry split: the production entry chunk is everything main.tsx reaches through static imports. The fake host and
// its demo world, and the deferred v1 surfaces (Settings screens, Fleet, Inbox, the thread right panel), must only be
// reachable through dynamic import() so a page talking to a real host neither downloads nor evaluates them on start.
// The build checks the same on the real bundle (vite-plugin-entry-isolation.ts); this test is the fast, build-free proof.
import { existsSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { ENTRY_FORBIDDEN_MODULES } from "../../entryIsolation.ts";

const src = resolve(dirname(fileURLToPath(import.meta.url)), "..");

// Static value imports and re-exports; "import type" / "export type" lines carry no runtime edge.
const STATIC_IMPORT = /^\s*(?:import|export)\s+(?!type\s)(?:[^"';]*?\sfrom\s+)?["']([^"']+)["']/gm;

function resolveSpecifier(from: string, spec: string): string | null {
  // "~/x" is apps/web/src/x for every importer (vite-resolve.ts webAlias).
  const base = spec.startsWith("~/") ? join(src, spec.slice(2)) : spec.startsWith(".") ? resolve(dirname(from), spec) : null;
  if (!base) return null;
  for (const candidate of [base, base + ".ts", base + ".tsx", join(base, "index.ts"), join(base, "index.tsx")]) {
    if (/\.(ts|tsx)$/.test(candidate) && existsSync(candidate)) return candidate;
  }
  return null;
}

function staticGraph(entry: string): Map<string, string> {
  const parent = new Map<string, string>([[entry, ""]]);
  const stack = [entry];
  while (stack.length > 0) {
    const file = stack.pop()!;
    const code = readFileSync(file, "utf8");
    for (const match of code.matchAll(STATIC_IMPORT)) {
      const next = resolveSpecifier(file, match[1]!);
      if (next && !parent.has(next)) {
        parent.set(next, file);
        stack.push(next);
      }
    }
  }
  return parent;
}

function chain(parent: Map<string, string>, file: string): string {
  const path: string[] = [];
  for (let at: string | undefined = file; at; at = parent.get(at)) path.unshift(at.slice(src.length + 1));
  return path.join(" -> ");
}

describe("web entry chunk isolation", () => {
  const graph = staticGraph(join(src, "main.tsx"));

  it("walks the real graph (sanity: HostClient, the shell seam and the right panel controls are in the entry)", () => {
    const files = [...graph.keys()].map((file) => file.slice(src.length + 1));
    expect(files).toContain("host/client/hostClient.ts");
    expect(files).toContain("surfaces.shell.ts");
    expect(files).toContain("rightPanel/rightPanelControls.ts");
    expect(graph.size).toBeGreaterThan(500);
  });

  it("keeps the fake host, demo fixtures and deferred surfaces out of the static entry graph", () => {
    const leaks = [...graph.keys()]
      .filter((file) => ENTRY_FORBIDDEN_MODULES.some((pattern) => pattern.test(file)))
      .map((file) => chain(graph, file));
    expect(leaks).toEqual([]);
  });

  it.each([
    ["app/Workspace.tsx", "bot-home/SplitThreadDialog.tsx"],
    ["app/BotChat.tsx", "bot-home/ProactiveBriefingCard.tsx"],
    ["app/BotChat.tsx", "composer/ComposerSecretTray.tsx"],
    ["app/BotChat.tsx", "lib/imageCompression.ts"],
    ["components/files/BrowserDocumentFrame.tsx", "components/chat/LiveVisualFrame.tsx"],
    ["components/chat/HtmlRenderFrame.tsx", "components/chat/HtmlRenderDialog.tsx"],
    ["components/chat/LiveVisualFrame.tsx", "components/chat/LiveVisualFullscreenDialog.tsx"],
    ["details/V1ThreadDetailsPopover.tsx", "preview-sessions/PreviewSessionStack.tsx"],
    ["slot-features/media-studio/feature.tsx", "slot-features/media-studio/MediaMaskPainter.tsx"],
  ])("keeps optional overlays out of the static graph of %s", (entry, overlay) => {
    const modules = staticGraph(join(src, entry));
    expect(modules.has(join(src, overlay))).toBe(false);
  });

  it("keeps voice model management out of the composer until it is requested", () => {
    const composer = staticGraph(join(src, "components/chat/ComposerVoiceButton.tsx"));
    expect(composer.has(join(src, "deferredDialog.ts"))).toBe(true);
    expect(composer.has(join(src, "speech/VoiceModelDialog.tsx"))).toBe(false);
  });

  it("keeps the Ghostty engine behind the terminal surface's presentation import", () => {
    const ghostty = join(src, "terminal/ghostty");
    const surface = staticGraph(join(ghostty, "surface.ts"));
    expect(surface.has(join(ghostty, "surfacePointer.ts"))).toBe(true);
    for (const name of ["core", "runtime", "renderer", "webglRenderer", "surfaceLinks"]) {
      const file = join(ghostty, name + ".ts");
      expect(surface.has(file), chain(surface, file)).toBe(false);
    }
  });
});

it("keeps the full thread sidebar out of a bot's split conversation", () => {
  const split = staticGraph(join(src, "bot-home/SplitThreadPane.tsx"));
  const sidebar = join(src, "sidebar/ThreadSidebarList.tsx");
  expect(split.has(sidebar), chain(split, sidebar)).toBe(false);
});
