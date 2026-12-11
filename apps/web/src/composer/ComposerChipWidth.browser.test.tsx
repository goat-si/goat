// Owner report 2026-12-07: a long thread mention in the composer shows its title cut with an ellipsis, but the chip's box
// (border, selection ring, click area) still spans the full title, leaving an empty outlined stretch that pushes the
// typed text far right. Every inline chip's box hugs its visible content up to its max width, and text follows it.
import { createRef } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { V1Boundary } from "../V1Boundary.tsx";
import { V1I18n } from "../i18n.tsx";
import { ComposerPromptEditor, type ComposerEditorHandle as V1ComposerEditorHandle } from "./ComposerPromptEditor.tsx";
import { createAppChipAttrs, createMentionChipAttrs, createTabChipAttrs, createThreadChipAttrs, type ComposerChipInsertion } from "./composerChipNodes.tsx";

const LONG_TITLE = "한번 전체 리포지토리를 조망해봐 지금 prd랑 병목지점이 있는지에 대해서 자세하게 정리하고 우선순위를 매겨서 보고해줘 그리고 다음 단계도 제안해줘";
const TYPED = "여기서 수정중이긴해";
let cleanup: (() => void) | null = null;
afterEach(() => { cleanup?.(); cleanup = null; document.body.innerHTML = ""; });

async function flushFrames(): Promise<void> {
  await document.fonts.ready;
  await new Promise<void>((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve())));
}

async function mountWith(chip: ComposerChipInsertion) {
  const host = document.createElement("div");
  host.style.width = "900px";
  host.style.padding = "24px";
  document.body.appendChild(host);
  const root = createRoot(host);
  cleanup = () => { root.unmount(); host.remove(); };
  const editorRef = createRef<V1ComposerEditorHandle>();
  root.render(
    <V1I18n><V1Boundary><div data-test-composer="">
      <ComposerPromptEditor ref={editorRef} value="" onChange={vi.fn()} onSubmit={vi.fn()} placeholder="Write a message" />
    </div></V1Boundary></V1I18n>,
  );
  await expect.poll(() => editorRef.current !== null).toBe(true);
  await flushFrames();
  editorRef.current!.insertChips([chip]);
  editorRef.current!.insertTextAtCursor(TYPED);
  await expect.poll(() => host.querySelector("[data-composer-chip] [data-slot='context-chip']") !== null).toBe(true);
  await flushFrames();
  return host;
}

/** Left edge of the first typed character. */
function typedLeft(host: HTMLElement): number {
  const walker = document.createTreeWalker(host.querySelector(".ProseMirror")!, NodeFilter.SHOW_TEXT);
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    const at = node.textContent!.indexOf(TYPED[0]!);
    if (at >= 0 && node.textContent!.includes(TYPED)) {
      const range = document.createRange();
      range.setStart(node, at); range.setEnd(node, at + 1);
      return range.getBoundingClientRect().left;
    }
  }
  throw new Error("typed text not found");
}

const LONG_FILE = `docs/${"very-long-file-name-".repeat(8)}.md`;
/** Each chip kind, and the full text its tooltip keeps while the label is cut. */
const cases: ReadonlyArray<readonly [string, ComposerChipInsertion, string]> = [
  ["thread", { type: "composer-thread", attrs: createThreadChipAttrs("thread-long", LONG_TITLE) }, LONG_TITLE],
  ["mention", { type: "composer-mention", attrs: createMentionChipAttrs(LONG_FILE, "file") }, LONG_FILE],
  ["tab", { type: "composer-tab", attrs: createTabChipAttrs("tab-1", LONG_TITLE, "https://example.com/long") }, LONG_TITLE],
  ["app", { type: "composer-app", attrs: createAppChipAttrs("com.example.app", "Example", { windowId: "w1", title: LONG_TITLE }) }, LONG_TITLE],
];

for (const [kind, chip, fullText] of cases) it(`a long ${kind} chip hugs its truncated text, no wider than its max, and typed text follows it`, async () => {
  const host = await mountWith(chip);
  const wrapper = host.querySelector<HTMLElement>(`[data-composer-chip="${kind}"]`)!;
  const box = wrapper.querySelector<HTMLElement>("[data-slot='context-chip']")!;
  const label = box.querySelector<HTMLElement>("[data-slot='context-chip-label']")!;
  const w = wrapper.getBoundingClientRect(), b = box.getBoundingClientRect(), l = label.getBoundingClientRect();
  const measured = { wrapper: Math.round(w.width), box: Math.round(b.width), label: Math.round(l.width), labelScroll: label.scrollWidth, typedGap: Math.round(typedLeft(host) - w.right) };
  // The title is cut: the label is narrower than its text.
  expect(label.scrollWidth, JSON.stringify(measured)).toBeGreaterThan(label.clientWidth);
  // No wider than the chips' max width (24rem, as the thread chip's max-w-[min(24rem,100%)]).
  expect(b.width, JSON.stringify(measured)).toBeLessThanOrEqual(24 * 16 + 1);
  // The wrapper that carries the selection ring and the click area is the chip's box.
  expect(Math.abs(w.right - b.right), JSON.stringify(measured)).toBeLessThanOrEqual(1);
  expect(Math.abs(w.left - b.left), JSON.stringify(measured)).toBeLessThanOrEqual(1);
  // The box ends at its visible content plus its padding: the ellipsis, or what follows it (a thread chip's remove
  // button, #4872), with no empty stretch between the label and that content.
  const parts = Array.from(box.children).map((child) => child.getBoundingClientRect()).filter((r) => r.width > 0);
  const after = parts.filter((r) => r.left >= l.right - 1);
  for (const [i, r] of after.entries()) expect(r.left - (i === 0 ? l.right : after[i - 1]!.right), JSON.stringify(measured)).toBeLessThanOrEqual(8);
  expect(b.right - Math.max(l.right, ...after.map((r) => r.right)), JSON.stringify(measured)).toBeLessThanOrEqual(10);
  // Typed text starts right after the chip.
  expect(measured.typedGap, JSON.stringify(measured)).toBeLessThanOrEqual(8);
  // The full text stays available: a tooltip, or for a thread chip its accessible name (INLINE-THREAD-REF-01 keeps
  // thread pills free of a native title tooltip).
  expect(box.getAttribute("title") ?? box.getAttribute("aria-label")).toContain(fullText);
});

