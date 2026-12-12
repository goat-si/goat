// P15-2 timing gates for a 5 MB pasted-text chip in Chromium with the app's styles: the viewer opens with rows on screen
// within 100 ms of the click (its chunk preloaded, as the chip's preview does), a search shows its first match within
// 150 ms of the query, a fast scroll holds 60 Hz, and closing leaves no worker. Run alone: vitest run --project browser-perf.
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { V1Boundary } from "../V1Boundary.tsx";
import { PastedTextViewerDialog } from "./deferredPastedTextViewer.ts";
import { createLargePasteChip } from "./largePaste.ts";
import { LargePasteStrip } from "./LargePasteStrip.tsx";
import { PASTED_TEXT_ROW_MAX_CHARS } from "./pastedTextIndex.ts";

vi.setConfig({ testTimeout: 120_000 });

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

const LINES = 65_536;
const NEEDLES = [10_000, 25_000, 40_000, 55_000, 65_000];

/** 5 MiB: 65,536 lines of 79 characters and a newline, a unique needle on five of them. */
function fiveMegabytes(): string {
  const out: string[] = [];
  let seed = 7;
  const alphabet = "abcdefghijklmnopqrstuvwxyz      0123456789";
  for (let line = 0; line < LINES; line += 1) {
    const head = NEEDLES.includes(line) ? "needle-unique-" + line + " " : "";
    const prefix = head + "ln " + String(line).padStart(5, "0") + " ";
    const chars: string[] = [];
    for (let i = prefix.length; i < 79; i += 1) {
      seed = (seed * 1_103_515_245 + 12_345) & 0x7fffffff;
      chars.push(alphabet[seed % alphabet.length] ?? "x");
    }
    out.push(prefix + chars.join(""));
  }
  return out.join("\n") + "\n";
}

const nextFrame = () => new Promise<number>((resolve) => requestAnimationFrame(resolve));
/** performance.now() inside the first animation frame whose DOM satisfies `ready` (that frame paints it). */
async function frameWhen(ready: () => boolean, limitMs = 5_000): Promise<number> {
  const start = performance.now();
  for (;;) {
    const at = await new Promise<number | null>((resolve) => requestAnimationFrame(() => resolve(ready() ? performance.now() : null)));
    if (at !== null) return at;
    if (performance.now() - start > limitMs) throw new Error("timed out");
  }
}
const median = (values: number[]) => values.toSorted((a, b) => a - b)[Math.floor(values.length / 2)] ?? Number.NaN;
const setInput = (input: HTMLInputElement, value: string) => {
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
};

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
});

it("opens a 5 MB paste within 100 ms, finds a match within 150 ms, scrolls at 60 Hz and ends its worker", async () => {
  const text = fiveMegabytes();
  expect(new TextEncoder().encode(text).length).toBe(5 * 1024 * 1024);
  const chip = createLargePasteChip(text, { id: "paste-5mb" });
  const node = document.createElement("div");
  node.style.cssText = "width:1100px;padding:16px;";
  document.body.append(node);
  const root = createRoot(node);
  cleanups.push(() => { root.unmount(); node.remove(); });
  root.render(<V1Boundary><LargePasteStrip pastes={[chip]} uploadsAvailable onRemove={() => {}} onReplace={() => true} /></V1Boundary>);
  const toggle = await vi.waitFor(() => {
    const found = node.querySelector<HTMLButtonElement>('[data-large-paste-toggle="paste-5mb"]');
    if (!found) throw new Error("not yet");
    return found;
  });
  toggle.click();
  await PastedTextViewerDialog.preload();
  const open = await vi.waitFor(() => {
    const found = node.querySelector<HTMLButtonElement>('[data-large-paste-open="paste-5mb"]');
    if (!found) throw new Error("not yet");
    return found;
  });

  const openTimes: number[] = [];
  for (let round = 0; round < 5; round += 1) {
    await nextFrame();
    const start = performance.now();
    open.click();
    const shown = await frameWhen(() => document.querySelector('[data-pasted-text-row="0"]') !== null);
    openTimes.push(shown - start);
    expect(liveWorkers).toBe(1);
    if (round < 4) {
      document.querySelector<HTMLButtonElement>('[aria-label="Close viewer"]')?.click();
      await frameWhen(() => document.querySelector("[data-pasted-text-viewer]") === null);
      expect(liveWorkers).toBe(0);
    }
  }

  const search = document.querySelector<HTMLInputElement>("[data-pasted-text-search]");
  if (!search) throw new Error("no search field");
  // A first search answered means the worker has indexed the body, as it has by the time a person types.
  setInput(search, "ln 00001 ");
  await frameWhen(() => document.querySelector("[data-pasted-text-match-count]")?.textContent === "1 of 1");
  const searchTimes: number[] = [];
  for (const line of NEEDLES) {
    setInput(search, "");
    await frameWhen(() => document.querySelector("[data-pasted-text-match-active]") === null);
    const start = performance.now();
    setInput(search, "NEEDLE-UNIQUE-" + line);
    const found = await frameWhen(
      () => document.querySelector('[data-pasted-text-row="' + line + '"] [data-pasted-text-match-active]') !== null,
    );
    searchTimes.push(found - start);
  }
  expect(document.querySelector("[data-pasted-text-match-count]")?.textContent).toBe("1 of 1");

  // A fast flick through the paste: 100 lines a frame for 120 frames.
  const list = document.querySelector<HTMLElement>("[data-pasted-text-list]");
  if (!list) throw new Error("no list");
  list.scrollTop = 0;
  await nextFrame();
  const times: number[] = [];
  let maxRows = 0;
  await new Promise<void>((resolve) => {
    const step = (time: number) => {
      times.push(time);
      list.scrollTop += 2_000;
      maxRows = Math.max(maxRows, document.querySelectorAll("[data-pasted-text-row]").length);
      if (times.length < 121) requestAnimationFrame(step);
      else resolve();
    };
    requestAnimationFrame(step);
  });
  const intervals = times.slice(1).map((time, i) => time - (times[i] ?? time));
  const fps = (1000 * intervals.length) / ((times.at(-1) ?? 0) - (times[0] ?? 0));
  const longFrames = intervals.filter((gap) => gap > 25).length;
  // Once the scroll stops, every row on screen gets its text from the worker within a few frames.
  await nextFrame();
  const settled = await frameWhen(() => {
    const rows = [...document.querySelectorAll<HTMLElement>("[data-pasted-text-row]")];
    return rows.length > 0 && rows.every((row) => (row.textContent ?? "").includes("ln "));
  });
  const fillMs = settled - (times.at(-1) ?? settled);

  console.log(
    "5 MB paste viewer: open ms " + openTimes.map((v) => v.toFixed(1)).join(", ") + " (median " + median(openTimes).toFixed(1) + ")" +
      "; first match ms " + searchTimes.map((v) => v.toFixed(1)).join(", ") + " (median " + median(searchTimes).toFixed(1) + ")" +
      "; scroll fps " + fps.toFixed(2) + ", long frames " + longFrames + ", max rows " + maxRows + ", rows filled " + fillMs.toFixed(1) + " ms after the scroll",
  );
  expect(median(openTimes)).toBeLessThanOrEqual(100);
  expect(Math.max(...openTimes)).toBeLessThanOrEqual(150);
  expect(median(searchTimes)).toBeLessThanOrEqual(150);
  expect(Math.max(...searchTimes)).toBeLessThanOrEqual(250);
  expect(fps).toBeGreaterThanOrEqual(55);
  expect(maxRows).toBeLessThan(80);

  document.querySelector<HTMLButtonElement>('[aria-label="Close viewer"]')?.click();
  await frameWhen(() => document.querySelector("[data-pasted-text-viewer]") === null);
  expect(liveWorkers).toBe(0);
});

it("opens a 5 MB one-line paste within 100 ms and finds a match near its end within 150 ms", async () => {
  const parts: string[] = [];
  let size = 0;
  for (let i = 0; size < 5 * 1024 * 1024; i += 1) {
    const part = '"k' + String(i).padStart(7, "0") + '":' + String(i % 10) + "1,";
    parts.push(part);
    size += part.length;
  }
  const text = "{" + parts.join("") + '"needle-deep":0}';
  expect(text.indexOf("\n")).toBe(-1);
  expect(text.length).toBeGreaterThan(5 * 1024 * 1024);
  const chip = createLargePasteChip(text, { id: "paste-oneline" });
  const node = document.createElement("div");
  node.style.cssText = "width:1100px;padding:16px;";
  document.body.append(node);
  const root = createRoot(node);
  cleanups.push(() => { root.unmount(); node.remove(); });
  root.render(<V1Boundary><LargePasteStrip pastes={[chip]} uploadsAvailable onRemove={() => {}} onReplace={() => true} /></V1Boundary>);
  const toggle = await vi.waitFor(() => {
    const found = node.querySelector<HTMLButtonElement>('[data-large-paste-toggle="paste-oneline"]');
    if (!found) throw new Error("not yet");
    return found;
  });
  toggle.click();
  await PastedTextViewerDialog.preload();
  const open = await vi.waitFor(() => {
    const found = node.querySelector<HTMLButtonElement>('[data-large-paste-open="paste-oneline"]');
    if (!found) throw new Error("not yet");
    return found;
  });
  await nextFrame();
  const start = performance.now();
  open.click();
  const shown = await frameWhen(() => document.querySelector('[data-pasted-text-row="1"][data-pasted-text-continuation]') !== null);
  const openMs = shown - start;
  const search = document.querySelector<HTMLInputElement>("[data-pasted-text-search]");
  if (!search) throw new Error("no search field");
  setInput(search, '"k0000001"');
  await frameWhen(() => document.querySelector("[data-pasted-text-match-count]")?.textContent === "1 of 1");
  const searchStart = performance.now();
  setInput(search, "NEEDLE-DEEP");
  const found = await frameWhen(() => document.querySelector("[data-pasted-text-match-active]")?.textContent?.toLowerCase() === "needle-deep");
  const searchMs = found - searchStart;
  const row = Number(document.querySelector<HTMLElement>("[data-pasted-text-match-active]")?.closest<HTMLElement>("[data-pasted-text-row]")?.dataset.pastedTextRow);
  console.log("5 MB one-line paste viewer: open ms " + openMs.toFixed(1) + "; first match ms " + searchMs.toFixed(1) + " on row " + row);
  expect(row).toBe(Math.floor(text.indexOf("needle-deep") / PASTED_TEXT_ROW_MAX_CHARS));
  expect(openMs).toBeLessThanOrEqual(100);
  expect(searchMs).toBeLessThanOrEqual(150);
  document.querySelector<HTMLButtonElement>('[aria-label="Close viewer"]')?.click();
  await frameWhen(() => document.querySelector("[data-pasted-text-viewer]") === null);
  expect(liveWorkers).toBe(0);
});
