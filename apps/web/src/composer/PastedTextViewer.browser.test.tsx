// P15-2: the pasted-text viewer in Chromium with the app's styles: open from the chip, Cmd/Ctrl+F searches in the worker
// and highlights the rows on screen, a line edit becomes a content-addressed revision of the chip in the composer, Cmd/Ctrl+Z
// and Shift+Cmd/Ctrl+Z walk the revisions, Copy streams the body, and closing leaves no worker running.
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { userEvent } from "vitest/browser";
import { createLargePasteChip, type LargePasteChip } from "./largePaste.ts";
import { LargePasteStrip } from "./LargePasteStrip.tsx";
import { V1Boundary } from "../V1Boundary.tsx";

vi.setConfig({ testTimeout: 60_000 });
const WAIT = { timeout: 10_000 };
const MOD = navigator.platform.startsWith("Mac") ? "Meta" : "Control";

let liveWorkers = 0;
const NativeWorker = globalThis.Worker;
class CountingWorker extends NativeWorker {
  #alive = true;
  constructor(url: string | URL, options?: WorkerOptions) {
    super(url, options);
    liveWorkers += 1;
  }
  override terminate(): void {
    if (this.#alive) liveWorkers -= 1;
    this.#alive = false;
    super.terminate();
  }
}
globalThis.Worker = CountingWorker;

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  vi.restoreAllMocks();
});

function body(): string {
  return Array.from({ length: 3_000 }, (_, i) => "row " + String(i).padStart(4, "0") + (i > 0 && i % 1_200 === 0 ? " needle here" : " filler text")).join("\n");
}

function mount(initial: LargePasteChip) {
  const replaced: Array<{ readonly from: string; readonly to: LargePasteChip }> = [];
  let current = initial;
  function Harness() {
    const [pastes, setPastes] = useState<ReadonlyArray<LargePasteChip>>([initial]);
    return (
      <LargePasteStrip
        pastes={pastes}
        uploadsAvailable
        onRemove={() => {}}
        onReplace={(id, next) => {
          replaced.push({ from: id, to: next });
          current = next;
          setPastes((list) => list.map((chip) => (chip.id === id ? next : chip)));
          return true;
        }}
      />
    );
  }
  const node = document.createElement("div");
  node.style.cssText = "width:900px;padding:16px;";
  document.body.append(node);
  const root = createRoot(node);
  root.render(<V1Boundary><Harness /></V1Boundary>);
  cleanups.push(() => { root.unmount(); node.remove(); });
  return { node, replaced, current: () => current };
}

/** The element once it is there (vi.waitFor retries only on a throw). */
async function find<T extends HTMLElement>(selector: string, root: ParentNode = document): Promise<T> {
  return vi.waitFor(() => {
    const found = root.querySelector<T>(selector);
    if (!found) throw new Error("not yet: " + selector);
    return found;
  }, WAIT);
}

const row = (line: number) => document.querySelector<HTMLElement>('[data-pasted-text-row="' + line + '"]');

/** Where the active match sits against the list's text area (right of the sticky line numbers), for messages. */
function activeMatchPlacement(): { readonly inView: boolean; readonly detail: string } {
  const mark = document.querySelector<HTMLElement>("[data-pasted-text-match-active]");
  const list = document.querySelector<HTMLElement>("[data-pasted-text-list]");
  const gutter = mark?.closest<HTMLElement>("[data-pasted-text-row]")?.firstElementChild;
  if (!mark || !list || !gutter) return { inView: false, detail: "no active match drawn" };
  const box = list.getBoundingClientRect();
  const rect = mark.getBoundingClientRect();
  const textLeft = gutter.getBoundingClientRect().right;
  const inView = rect.left >= textLeft - 0.5 && rect.right <= box.right + 0.5 && rect.top >= box.top - 0.5 && rect.bottom <= box.bottom + 0.5;
  return { inView, detail: JSON.stringify({ mark: [rect.left, rect.right, rect.top], text: [textLeft, box.right, box.top, box.bottom], scrollLeft: list.scrollLeft }) };
}

async function openViewer(chip: LargePasteChip): Promise<HTMLInputElement> {
  const { node } = mount(chip);
  await userEvent.click(await find('[data-large-paste-toggle="' + chip.id + '"]', node));
  await userEvent.click(await find('[data-large-paste-open="' + chip.id + '"]', node));
  await vi.waitFor(() => expect(row(0)).not.toBeNull(), WAIT);
  return find<HTMLInputElement>("[data-pasted-text-search]");
}

// #5629: wide glyphs (Hangul, CJK) are not one ASCII advance each, so a match far along such a line has to be scrolled
// to where it is drawn, not to where its column would be in "0000".
it("scrolls a match far along a long Korean line into view, and Escape in the search ends it without closing", async () => {
  const search = await openViewer(createLargePasteChip("가".repeat(750) + "찾을단어" + "나".repeat(1_100), { id: "paste-ko" }));
  await userEvent.fill(search, "찾을단어");
  await vi.waitFor(() => expect(document.querySelector("[data-pasted-text-match-count]")?.textContent).toBe("1 of 1"), WAIT);
  await vi.waitFor(() => {
    const placement = activeMatchPlacement();
    expect(placement.inView, placement.detail).toBe(true);
  }, WAIT);
  expect(document.querySelector("[data-pasted-text-match-active]")?.textContent).toBe("찾을단어");

  // Escape in the search clears it and puts focus on the list; the viewer stays. Escape again closes it.
  search.focus();
  await userEvent.keyboard("{Escape}");
  expect(search.value).toBe("");
  expect(document.activeElement).toBe(document.querySelector("[data-pasted-text-list]"));
  expect(document.querySelector("[data-pasted-text-viewer]")).not.toBeNull();
  await vi.waitFor(() => expect(document.querySelector("[data-pasted-text-match-active]")).toBeNull(), WAIT);
  await userEvent.keyboard("{Escape}");
  await vi.waitFor(() => expect(document.querySelector("[data-pasted-text-viewer]")).toBeNull(), WAIT);
  await vi.waitFor(() => expect(liveWorkers).toBe(0), WAIT);
});

it("scrolls to a Korean match on a row that was not drawn yet when the search landed", async () => {
  const lines = Array.from({ length: 2_000 }, (_, i) => "row " + String(i));
  const search = await openViewer(createLargePasteChip(lines.join("\n") + "\n" + "가".repeat(750) + "찾을단어" + "나".repeat(1_100), { id: "paste-ko-far" }));
  expect(row(2_000)).toBeNull();
  await userEvent.fill(search, "찾을단어");
  await vi.waitFor(() => expect(row(2_000)?.querySelector("[data-pasted-text-match-active]")?.textContent).toBe("찾을단어"), WAIT);
  await vi.waitFor(() => {
    const placement = activeMatchPlacement();
    expect(placement.inView, placement.detail).toBe(true);
  }, WAIT);
});

it("opens a chip, finds in it, edits a line into a revision, undoes and redoes it, copies it, and ends its worker on close", async () => {
  const chip = createLargePasteChip(body(), { id: "paste-original" });
  const { node, replaced, current } = mount(chip);
  await userEvent.click(await find('[data-large-paste-toggle="paste-original"]', node));
  await userEvent.click(await find('[data-large-paste-open="paste-original"]', node));
  await vi.waitFor(() => expect(row(0)?.textContent).toBe("1row 0000 filler text"), WAIT);
  expect(liveWorkers).toBe(1);
  // Only the rows on screen are in the DOM.
  expect(document.querySelectorAll("[data-pasted-text-row]").length).toBeLessThan(60);

  // Cmd/Ctrl+F: the viewer's own find takes the key.
  const list = document.querySelector<HTMLElement>("[data-pasted-text-list]")!;
  list.focus();
  await userEvent.keyboard("{" + MOD + ">}f{/" + MOD + "}");
  const search = document.querySelector<HTMLInputElement>("[data-pasted-text-search]")!;
  expect(document.activeElement).toBe(search);
  await userEvent.keyboard("NEEDLE");
  await vi.waitFor(() => expect(document.querySelector("[data-pasted-text-match-count]")?.textContent).toBe("1 of 2"), WAIT);
  await vi.waitFor(() => expect(row(1_200)?.querySelector("[data-pasted-text-match-active]")?.textContent).toBe("needle"), WAIT);
  await userEvent.keyboard("{Enter}");
  await vi.waitFor(() => expect(row(2_400)?.querySelector("[data-pasted-text-match-active]")).not.toBeNull(), WAIT);
  expect(document.querySelector("[data-pasted-text-match-count]")?.textContent).toBe("2 of 2");
  expect(row(0)).toBeNull();

  // Edit line 2,401 into a new revision.
  await userEvent.dblClick(row(2_400)!);
  const editor = await find<HTMLTextAreaElement>("[data-pasted-text-editor]");
  expect(editor.value).toBe("row 2400 needle here");
  await userEvent.clear(editor);
  await userEvent.type(editor, "row 2400 EDITED");
  await userEvent.keyboard("{Enter}");
  await vi.waitFor(() => expect(replaced).toHaveLength(1), WAIT);
  const revision = replaced[0]!.to;
  expect(replaced[0]!.from).toBe("paste-original");
  expect(revision.id).toBe("paste-rev-" + revision.contentHash);
  expect(revision.text).toBe(chip.text.replace("row 2400 needle here", "row 2400 EDITED"));
  expect(revision.lineCount).toBe(3_000);
  expect(revision.fileName).toBe(chip.fileName);
  await vi.waitFor(() => expect(row(2_400)?.textContent).toBe("2401row 2400 EDITED"), WAIT);
  await vi.waitFor(() => expect(document.querySelector("[data-pasted-text-match-count]")?.textContent).toBe("1 of 1"), WAIT);
  expect(document.querySelector("[data-pasted-text-edited]")).not.toBeNull();

  // Cmd/Ctrl+Z on the list puts the previous revision back, Shift+Cmd/Ctrl+Z the edited one again.
  expect(document.activeElement).toBe(list);
  await userEvent.keyboard("{" + MOD + ">}z{/" + MOD + "}");
  await vi.waitFor(() => expect(replaced).toHaveLength(2), WAIT);
  expect(replaced[1]).toEqual({ from: revision.id, to: chip });
  await vi.waitFor(() => expect(row(2_400)?.textContent).toBe("2401row 2400 needle here"), WAIT);
  await userEvent.keyboard("{" + MOD + ">}{Shift>}z{/Shift}{/" + MOD + "}");
  await vi.waitFor(() => expect(replaced).toHaveLength(3), WAIT);
  expect(replaced[2]).toEqual({ from: chip.id, to: revision });
  await vi.waitFor(() => expect(row(2_400)?.textContent).toBe("2401row 2400 EDITED"), WAIT);

  // Escape in the line editor cancels the edit and keeps the viewer open.
  await userEvent.dblClick(row(2_400)!);
  await vi.waitFor(() => expect(document.querySelector("[data-pasted-text-editor]")).not.toBeNull(), WAIT);
  await userEvent.keyboard("{Escape}");
  await vi.waitFor(() => expect(document.querySelector("[data-pasted-text-editor]")).toBeNull(), WAIT);
  expect(document.querySelector("[data-pasted-text-viewer]")).not.toBeNull();
  expect(replaced).toHaveLength(3);

  // Copy writes the current revision through a ClipboardItem whose Blob the worker builds.
  let written: ClipboardItems = [];
  vi.spyOn(navigator.clipboard, "write").mockImplementation(async (items) => { written = items; });
  await userEvent.click(document.querySelector<HTMLElement>("[data-pasted-text-copy]")!);
  await vi.waitFor(() => expect(written).toHaveLength(1), WAIT);
  expect(await (await written[0]!.getType("text/plain")).text()).toBe(current().text);
  await vi.waitFor(() => expect(document.querySelector("[data-pasted-text-copy]")?.textContent).toBe("Copied"), WAIT);

  await userEvent.click(document.querySelector<HTMLElement>('[aria-label="Close viewer"]')!);
  await vi.waitFor(() => expect(document.querySelector("[data-pasted-text-viewer]")).toBeNull(), WAIT);
  expect(liveWorkers).toBe(0);
});

it("keeps an edit made right before Close: the revision still reaches the composer and the worker ends", async () => {
  // End to end in Chromium; the case where the viewer is gone before the worker answers (a slow edit on a big body) is
  // pastedTextViewerModel.test.ts "hands an edit sent just before the close to the composer".
  const chip = createLargePasteChip(body(), { id: "paste-close" });
  const { node, replaced } = mount(chip);
  await userEvent.click(await find('[data-large-paste-toggle="paste-close"]', node));
  await userEvent.click(await find('[data-large-paste-open="paste-close"]', node));
  await vi.waitFor(() => expect(row(5)?.textContent).toBe("6row 0005 filler text"), WAIT);
  await userEvent.dblClick(row(5)!);
  const editor = await find<HTMLTextAreaElement>("[data-pasted-text-editor]");
  await userEvent.clear(editor);
  await userEvent.type(editor, "row 0005 edited at close");
  // Close straight from the editor: its blur commits the row while the viewer goes away.
  await userEvent.click(await find('[aria-label="Close viewer"]'));
  await vi.waitFor(() => expect(replaced).toHaveLength(1), WAIT);
  expect(replaced[0]?.to.text).toBe(chip.text.replace("row 0005 filler text", "row 0005 edited at close"));
  await vi.waitFor(() => expect(document.querySelector("[data-pasted-text-viewer]")).toBeNull(), WAIT);
  await vi.waitFor(() => expect(liveWorkers).toBe(0), WAIT);
});

it("is read-only without onReplace: no line editor and no revision controls", async () => {
  const chip = createLargePasteChip(body(), { id: "paste-readonly" });
  const node = document.createElement("div");
  document.body.append(node);
  const root = createRoot(node);
  cleanups.push(() => { root.unmount(); node.remove(); });
  root.render(<V1Boundary><LargePasteStrip pastes={[chip]} onRemove={() => {}} /></V1Boundary>);
  await userEvent.click(await find('[data-large-paste-toggle="paste-readonly"]', node));
  await userEvent.click(await find('[data-large-paste-open="paste-readonly"]', node));
  await vi.waitFor(() => expect(row(3)).not.toBeNull(), WAIT);
  await userEvent.dblClick(row(3)!);
  expect(document.querySelector("[data-pasted-text-editor]")).toBeNull();
  expect(document.querySelector("[data-pasted-text-undo]")).toBeNull();
  await userEvent.keyboard("{Escape}");
  await vi.waitFor(() => expect(document.querySelector("[data-pasted-text-viewer]")).toBeNull(), WAIT);
  await vi.waitFor(() => expect(liveWorkers).toBe(0), WAIT);
});

it("shows a long one-line paste on continuation rows to its last character and finds a match near its end", async () => {
  const json = "{" + Array.from({ length: 20_000 }, (_, i) => '"k' + i + '":' + i).join(",") + ',"needle":"here"}';
  const chip = createLargePasteChip(json, { id: "paste-json" });
  const { node } = mount(chip);
  await userEvent.click(await find('[data-large-paste-toggle="paste-json"]', node));
  await userEvent.click(await find('[data-large-paste-open="paste-json"]', node));
  await vi.waitFor(() => expect(row(1)?.hasAttribute("data-pasted-text-continuation")).toBe(true), WAIT);
  expect(row(0)?.textContent?.startsWith("1{")).toBe(true);
  expect(row(1)?.textContent?.startsWith("↳")).toBe(true);
  const list = await find("[data-pasted-text-list]");
  list.focus();
  await userEvent.keyboard("{" + MOD + ">}f{/" + MOD + "}");
  await userEvent.keyboard("needle");
  const active = await find("[data-pasted-text-match-active]");
  expect(active.textContent).toBe("needle");
  const holder = active.closest<HTMLElement>("[data-pasted-text-row]");
  const from = Number(holder?.dataset.pastedTextRow);
  expect(from).toBeGreaterThan(100);
  // The rows from the match to the end hold the body's last characters, cut only between rows.
  const tail = [...document.querySelectorAll<HTMLElement>("[data-pasted-text-row]")]
    .filter((element) => Number(element.dataset.pastedTextRow) >= from)
    .map((element) => element.children[1]?.textContent ?? "")
    .join("");
  expect(tail).toContain("needle");
  expect(json.endsWith(tail)).toBe(true);
  // #5629: Escape in the search ends the search (focus goes to the list); the next Escape closes the viewer.
  await userEvent.keyboard("{Escape}");
  expect(document.querySelector("[data-pasted-text-viewer]")).not.toBeNull();
  await userEvent.keyboard("{Escape}");
  await vi.waitFor(() => expect(document.querySelector("[data-pasted-text-viewer]")).toBeNull(), WAIT);
  await vi.waitFor(() => expect(liveWorkers).toBe(0), WAIT);
});
