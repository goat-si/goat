// Hangul documents in a real browser. rhwp writes every sample here, so no document from anywhere else is needed.
import init, { HwpDocument } from "@rhwp/core";
import wasmUrl from "@rhwp/core/rhwp_bg.wasm?url";
import JSZip from "jszip";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest";
import { commands } from "vitest/browser";
import "../app.css";
import "../index.css";
import { OfficeFilePreview } from "../components/files/OfficeFilePreview.tsx";
import { V1I18n } from "../i18n.tsx";
import { officePackFiles } from "../office-pack/officePacks.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

type Kind = "hwp" | "hwpx";
const KINDS: readonly Kind[] = ["hwp", "hwpx"];
const RED = [220, 38, 38] as const;
const GREEN = [22, 163, 74] as const;
const BLUE = [29, 78, 216] as const;
const encoder = new TextEncoder();
const urls: string[] = [];
let cleanup: (() => void) | null = null;
let trap = "";

beforeAll(async () => {
  const ports = await commands.startOfficeExfilTrap();
  trap = `http://127.0.0.1:${ports.tcpPort}`;
  const context = new OffscreenCanvas(1, 1).getContext("2d")!;
  (globalThis as Record<string, unknown>).measureTextWidth = (font: string, text: string) => {
    context.font = font;
    return context.measureText(text).width;
  };
  await init({ module_or_path: wasmUrl });
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  for (const url of urls.splice(0)) URL.revokeObjectURL(url);
});

afterAll(() => commands.stopOfficeExfilTrap());

function sample(text: string, edit: (document: HwpDocument) => void = () => undefined): HwpDocument {
  const document = HwpDocument.createEmpty();
  document.createBlankDocument();
  document.insertText(0, 0, 0, text);
  edit(document);
  return document;
}

function blank(): HwpDocument {
  const document = HwpDocument.createEmpty();
  document.createBlankDocument();
  return document;
}

/** Where a compound file names a small stream, and where the stream itself starts. */
function directoryEntry(file: Uint8Array, name: string): { readonly at: number; readonly offset: number } {
  const view = new DataView(file.buffer, file.byteOffset, file.byteLength);
  const directory = (view.getUint32(48, true) + 1) * 512;
  const letters = [...name].flatMap((letter) => [letter.charCodeAt(0), 0]);
  for (let at = directory; at + 128 <= file.length; at += 128) {
    if (!letters.every((byte, index) => file[at + index] === byte)) continue;
    if (view.getUint32(at + 120, true) >= 4096) throw new Error(name + " is not a small stream");
    return { at, offset: (view.getUint32(directory + 116, true) + 1) * 512 + view.getUint32(at + 116, true) * 64 };
  }
  throw new Error(name + " is missing");
}

const save = (document: HwpDocument, kind: Kind) => (kind === "hwp" ? document.exportHwp() : document.exportHwpx());

function addPicture(document: HwpDocument, bytes: Uint8Array, extension: string, paraIdx = 0, width = 24_000) {
  document.insertPictureEx(
    JSON.stringify({ sectionIdx: 0, paraIdx, charOffset: 0, width, height: (width * 2) / 3, naturalWidthPx: 120, naturalHeightPx: 80, extension }),
    bytes,
  );
}

async function redPng(): Promise<Uint8Array> {
  const canvas = new OffscreenCanvas(120, 80);
  const context = canvas.getContext("2d")!;
  context.fillStyle = `rgb(${RED.join(",")})`;
  context.fillRect(0, 0, 120, 80);
  return new Uint8Array(await (await canvas.convertToBlob()).arrayBuffer());
}

const svg = (body: string, color: readonly number[] = GREEN) =>
  encoder.encode(
    `<svg xmlns="http://www.w3.org/2000/svg" width="120" height="80"><rect width="120" height="80" fill="rgb(${color.join(",")})"/>${body}</svg>`,
  );

function open(bytes: Uint8Array, kind: Kind, onSave?: () => void): HTMLElement {
  cleanup?.();
  const src = URL.createObjectURL(new Blob([new Uint8Array(bytes)]));
  urls.push(src);
  const container = document.createElement("div");
  container.style.cssText = "display:flex;flex-direction:column;width:800px;height:700px";
  document.body.append(container);
  const root = createRoot(container);
  act(() =>
    root.render(
      <V1I18n>
        <OfficeFilePreview src={src} name={`sample.${kind}`} kind={kind} onSave={onSave} />
      </V1I18n>,
    ),
  );
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  return container;
}

const text = (container: HTMLElement) => container.textContent ?? "";

/** How many pixels of a page, the first by default, have about this colour. */
function pixels(container: HTMLElement, [red, green, blue]: readonly [number, number, number], index = 0): number {
  const page = container.querySelectorAll<HTMLCanvasElement>("[data-office-pages] canvas")[index];
  if (!page || page.width < 2) return 0;
  const copy = new OffscreenCanvas(page.width, page.height);
  const context = copy.getContext("2d")!;
  context.drawImage(page, 0, 0);
  const { data } = context.getImageData(0, 0, page.width, page.height);
  let count = 0;
  for (let index = 0; index < data.length; index += 4) {
    if (Math.abs(data[index]! - red) < 12 && Math.abs(data[index + 1]! - green) < 12 && Math.abs(data[index + 2]! - blue) < 12 && data[index + 3]! > 200) count++;
  }
  return count;
}

async function storedPackFiles(): Promise<string[]> {
  const folder = await (await navigator.storage.getDirectory()).getDirectoryHandle("office-packs", { create: true });
  const names: string[] = [];
  for await (const name of (folder as unknown as { keys(): AsyncIterable<string> }).keys()) names.push(name);
  return names.sort();
}

function submitPassword(container: HTMLElement, value: string) {
  const input = container.querySelector<HTMLInputElement>('input[name="password"]');
  const form = container.querySelector<HTMLFormElement>("form");
  if (!input || !form) throw new Error("password form missing");
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
    form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
  });
}

describe("Hangul documents in the Office viewer", () => {
  it("refuses a renamed file and half a file before any download", async () => {
    const whole = save(sample("half"), "hwpx");
    for (const [bytes, kind] of [
      [encoder.encode("just text, renamed"), "hwp"],
      [encoder.encode("just text, renamed"), "hwpx"],
      [new Uint8Array(await new JSZip().file("word/document.xml", "<x/>").generateAsync({ type: "uint8array" })), "hwpx"],
      [whole.slice(0, whole.length >> 1), "hwpx"],
    ] as const) {
      const container = open(bytes, kind);
      await expect.poll(() => text(container), { timeout: 15_000 }).toContain("No preview for this file");
    }
    expect(await storedPackFiles()).toEqual([]);
  }, 60_000);

  it("draws text, a table and an equation, and downloads only the Hangul pack", async () => {
    const document = sample("분기 보고서 Quarterly report", (it) => {
      it.insertEquation(0, 0, 3, "x = {-b +- sqrt {b^2 -4ac}} over {2a}", 1000, 0);
      it.createTable(0, 0, 5, 3, 3);
    });
    for (const kind of KINDS) {
      const container = open(save(document, kind), kind);
      await expect.poll(() => text(container), { timeout: 60_000 }).toContain("분기");
      expect(text(container)).toContain("1 page · Fit to width");
      await expect.poll(() => pixels(container, [0, 0, 0]), { timeout: 10_000 }).toBeGreaterThan(500);
    }
    expect(await storedPackFiles()).toEqual(officePackFiles("hangul").map((file) => file.sha256).sort());
  }, 120_000);

  it("draws bitmap and SVG pictures", async () => {
    const png = await redPng();
    for (const kind of KINDS) {
      const bitmap = open(save(sample("그림", (it) => addPicture(it, png, "png")), kind), kind);
      await expect.poll(() => pixels(bitmap, RED), { timeout: 30_000 }).toBeGreaterThan(5_000);
      const vector = open(save(sample("그림", (it) => addPicture(it, svg(""), "svg")), kind), kind);
      await expect.poll(() => pixels(vector, GREEN), { timeout: 30_000 }).toBeGreaterThan(5_000);
    }
  }, 120_000);

  it("asks for a password, says when it is wrong, and opens with the right one", async () => {
    const document = sample("비밀 문서 Secret");
    for (const [kind, bytes] of [["hwp", document.exportHwpWithPassword("goat")], ["hwpx", document.exportHwpxWithPassword("goat")]] as const) {
      const container = open(bytes, kind);
      await expect.poll(() => text(container), { timeout: 30_000 }).toContain("This file requires a password.");
      submitPassword(container, "wrong");
      await expect.poll(() => text(container), { timeout: 30_000 }).toContain("Incorrect password. Try again.");
      submitPassword(container, "goat");
      await expect.poll(() => text(container), { timeout: 30_000 }).toContain("비밀");
    }
  }, 120_000);

  it("reports a document the engine cannot read", async () => {
    const damaged = save(sample("broken"), "hwp");
    damaged.fill(0xff, damaged.length >> 1);
    const change = async (name: string, value: string) =>
      (await JSZip.loadAsync(save(sample("broken"), "hwpx"))).file(name, value).generateAsync({ type: "uint8array" });
    for (const [bytes, kind] of [
      [damaged, "hwp"],
      // The engine alone would show this one as a blank page.
      [await change("Contents/section0.xml", "<not-a-section"), "hwpx"],
      // This one passes the check before the download, so only the engine finds out.
      [await change("Contents/header.xml", "<not-a-header"), "hwpx"],
    ] as const) {
      const container = open(bytes, kind);
      await expect.poll(() => text(container), { timeout: 30_000 }).toContain("This file could not be read as a Hangul document.");
    }
  }, 60_000);

  it("says that a .hwp file may be damaged when its content is lost, and offers to save it", async () => {
    const notice = "This file may be damaged.";
    const sound = save(sample("lost words"), "hwp");
    const entry = directoryEntry(sound, "Section0");
    const missing = sound.slice();
    missing[entry.at + 12] = 0x78;
    const unreadable = sound.slice();
    // A stored block with one record that claims more bytes than there are.
    unreadable.set([1, 4, 0, 0xfb, 0xff, 0x42, 0, 0xe0, 0x7f], entry.offset);
    let saved = 0;
    for (const bytes of [missing, unreadable]) {
      const container = open(bytes, "hwp", () => saved++);
      await expect.poll(() => text(container), { timeout: 30_000 }).toContain(notice);
      expect(text(container)).not.toContain("lost words");
      const button = [...container.querySelectorAll("button")].find((it) => it.textContent === "Save file");
      act(() => button?.click());
    }
    expect(saved).toBe(2);

    for (const document of [sample("lost words"), blank()]) {
      for (const kind of KINDS) {
        const container = open(save(document, kind), kind);
        await expect.poll(() => container.querySelectorAll("[data-office-pages] canvas").length, { timeout: 30_000 }).toBe(1);
        await expect.poll(() => text(container), { timeout: 30_000 }).toContain("1 page");
        expect(text(container)).not.toContain(notice);
      }
    }
  }, 120_000);

  it("keeps the pictures of pages that are drawn together apart", async () => {
    const document = sample("첫 쪽 둘째 쪽", (it) => {
      it.insertPageBreak(0, 0, 4);
      addPicture(it, svg("", GREEN), "svg", 0);
      addPicture(it, svg("", BLUE), "svg", 1);
    });
    const container = open(save(document, "hwpx"), "hwpx");
    await expect.poll(() => text(container), { timeout: 30_000 }).toContain("2 pages");
    await expect
      .poll(() => [pixels(container, GREEN) > 5_000, pixels(container, BLUE, 1) > 5_000], { timeout: 30_000 })
      .toEqual([true, true]);
    expect([pixels(container, BLUE), pixels(container, GREEN, 1)]).toEqual([0, 0]);
    expect(text(container)).not.toContain("Preview limited.");
  }, 60_000);

  it("draws a page with too many pictures and says that it is limited", async () => {
    const document = sample("그림이 많은 문서", (it) => {
      for (let index = 0; index < 140; index++) addPicture(it, svg(`<text>${index}</text>`), "svg", 0, 600);
    });
    const container = open(save(document, "hwpx"), "hwpx");
    await expect.poll(() => text(container), { timeout: 30_000 }).toContain("Preview limited.");
    await expect.poll(() => pixels(container, GREEN), { timeout: 30_000 }).toBeGreaterThan(0);
  }, 60_000);

  it("fetches nothing a document names: linked pictures, SVG references or scripts", async () => {
    // The trap has to catch a request, or finding none below would prove nothing.
    await fetch(`${trap}/control`);
    expect((await commands.readOfficeExfilTrap()).tcp).toBe(1);
    const hostile = svg(
      `<image href="${trap}/svg-img.png" width="40" height="40"/><style>@import url(${trap}/svg.css);</style><script>fetch("${trap}/svg-script")</script>`,
      BLUE,
    );
    // Both pictures are handled in one turn. Once the harmless one shows, the hostile one was handled too.
    const both = (document: HwpDocument) => {
      addPicture(document, svg(""), "svg");
      addPicture(document, hostile, "svg");
    };
    const linked = await JSZip.loadAsync(save(sample("연결 그림", (document) => addPicture(document, encoder.encode("not a picture"), "png")), "hwpx"));
    const manifest = await linked.file("Contents/content.hpf")!.async("string");
    const outside = manifest.replace(/href="BinData\/[^"]+"( media-type="[^"]*") isEmbeded="1"/, `href="${trap}/linked.png"$1 isEmbeded="0"`);
    expect(outside).not.toBe(manifest);
    linked.file("Contents/content.hpf", outside);

    const cases: readonly (readonly [string, Uint8Array, Kind])[] = [
      ["svg hwp", save(sample("그림 문서", both), "hwp"), "hwp"],
      ["svg hwpx", save(sample("그림 문서", both), "hwpx"), "hwpx"],
      ["linked hwpx", await linked.generateAsync({ type: "uint8array" }), "hwpx"],
    ];
    for (const [name, bytes, kind] of cases) {
      await commands.resetOfficeExfilTrap();
      const container = open(bytes, kind);
      await expect.poll(() => text(container), { timeout: 30_000 }).toContain("그림");
      if (name === "linked hwpx") {
        await expect.poll(() => text(container)).toContain("This document links to pictures stored elsewhere. They are not shown.");
      } else {
        await expect.poll(() => pixels(container, GREEN), { timeout: 30_000 }).toBeGreaterThan(5_000);
        await expect.poll(() => text(container)).toContain("Preview limited.");
      }
      // discipline-allow: test-fixed-sleep proving absence: any outbound fetch would hit the loopback trap within 600ms.
      await new Promise((resolve) => setTimeout(resolve, 600));
      expect(await commands.readOfficeExfilTrap(), name).toEqual({ tcp: 0, udp: 0, lines: [] });
      expect(pixels(container, BLUE), name).toBe(0);
    }
  }, 120_000);
});
