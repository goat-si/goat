import { randomFillSync } from "node:crypto";
import { deflateSync } from "node:zlib";
import { afterEach, describe, expect, it, vi } from "vitest";
import { GhosttyTerminalCore } from "./core";
import type { GhosttyRuntime } from "./runtime";

vi.mock("./vendor/ghostty-vt.wasm?url", async () => ({
  default: (await import("./vendor/ghostty-vt.wasm?inline")).default,
}));
vi.mock("./vendor/ghostty-write-pty.wasm?url&no-inline", async () => ({
  default: (await import("./vendor/ghostty-write-pty.wasm?inline")).default,
}));
vi.stubGlobal(
  "ImageData",
  class {
    readonly data: Uint8ClampedArray;
    readonly width: number;
    readonly height: number;
    constructor(data: Uint8ClampedArray, width: number, height: number) {
      this.data = data;
      this.width = width;
      this.height = height;
    }
  },
);

const white = { r: 255, g: 255, b: 255 };
const cores: GhosttyTerminalCore[] = [];
const memoryMiB = (core: GhosttyTerminalCore) =>
  (core as unknown as { runtime: GhosttyRuntime }).runtime.memory.buffer.byteLength / 1024 / 1024;

async function create(cols = 20, rows = 5) {
  const replies: string[] = [];
  const core = await GhosttyTerminalCore.create(
    cols,
    rows,
    8,
    16,
    { foreground: white, background: { r: 0, g: 0, b: 0 }, cursor: white },
    (data) => replies.push(data),
  );
  cores.push(core);
  return { core, replies: () => replies.splice(0).join("") };
}

const command = (control: string, data: Uint8Array | string = "") =>
  "\x1b_G" + control + ";" + Buffer.from(data).toString("base64") + "\x1b\\";

/** An image as a program sends it, in chunks of 4096 characters. */
function image(control: string, pixels: Uint8Array, finished = true): string {
  const text = Buffer.from(pixels).toString("base64");
  let out = "";
  for (let at = 0; at < text.length; at += 4096) {
    const more = at + 4096 < text.length || !finished ? 1 : 0;
    out += "\x1b_G" + (at === 0 ? control + "," : "") + "m=" + more + ";" + text.slice(at, at + 4096) + "\x1b\\";
  }
  return out;
}

afterEach(() => {
  for (const core of cores.splice(0)) core.dispose();
});

describe("Kitty images", () => {
  it("places raw RGBA and RGB pixels at the cursor and answers the program", async () => {
    const { core, replies } = await create();
    expect(core.images().placements()).toEqual([]);
    core.write("ab" + command("a=T,f=32,s=2,v=1,i=7", new Uint8Array([1, 2, 3, 4, 5, 6, 7, 8])));
    expect(replies()).toBe("\x1b_Gi=7;OK\x1b\\");
    expect(core.images().placements()).toMatchObject([
      { imageId: 7, column: 2, row: 0, width: 2, height: 1, z: 0, source: { x: 0, y: 0, width: 2, height: 1 } },
    ]);
    expect([...core.images().pixels(7)!.data]).toEqual([1, 2, 3, 4, 5, 6, 7, 8]);
    core.write("\r\n" + command("a=T,f=24,s=1,v=1,i=8,c=3,r=2,z=-1,X=2,Y=3", new Uint8Array([9, 8, 7])));
    expect(core.images().placements()).toMatchObject([
      { imageId: 8, row: 1, width: 24, height: 32, xOffset: 2, yOffset: 3, z: -1 },
      { imageId: 7 },
    ]);
    expect([...core.images().pixels(8)!.data]).toEqual([9, 8, 7, 255]);
  });

  it("moves images with the text, gives a new generation to new pixels and forgets deleted ones", async () => {
    const { core } = await create();
    core.write(command("a=T,f=32,s=1,v=1,i=7,c=2,r=2", new Uint8Array(4)));
    const [first] = core.images().placements();
    core.write("\r\n\n\n\n");
    expect(core.images().placements()[0]!.row).toBeLessThan(first!.row);
    core.write(command("a=t,f=32,s=1,v=1,i=7", new Uint8Array([1, 1, 1, 1])));
    expect(core.images().placements()[0]?.generation ?? 0n).not.toBe(first!.generation);
    core.write("\x1b_Ga=d,d=A\x1b\\");
    expect(core.images().placements()).toEqual([]);
    expect(core.images().pixels(7)).toBeNull();
  });

  it("refuses files, shared memory and PNG", async () => {
    const { core, replies } = await create();
    for (const medium of ["f", "t", "s"]) core.write(command("a=T,f=32,s=1,v=1,i=3,t=" + medium, "/etc/hostname"));
    expect(replies().match(/unsupported medium/g)).toHaveLength(3);
    core.write(command("a=T,f=100,i=4", "not a picture"));
    expect(replies()).toContain("unsupported format");
    expect(core.images().placements()).toEqual([]);
  });

  it("returns at once from a size of billions of rows", async () => {
    const { core } = await create();
    const started = performance.now();
    for (const size of ["c=1,r=4294967295", "c=4294967295", "r=4294967295,Y=4294967295"])
      core.write(command("a=T,f=24,s=1,v=1,i=1," + size, new Uint8Array(3)));
    expect(performance.now() - started).toBeLessThan(2_000);
    expect(core.snapshot().cursorY).toBe(3);
  });

  it("refuses an image that is too large after a reset too, and reads the next one", async () => {
    const { core, replies } = await create();
    core.resetAndWrite("");
    core.write(image("a=T,f=32,s=3000,v=3000,i=5", new Uint8Array(20_000)));
    expect(replies()).toContain("dimensions too large");
    core.write(command("a=T,f=32,s=1,v=1,i=6", new Uint8Array(4)));
    expect(replies()).toContain("i=6;OK");
  });

  it("inflates compressed pixels and refuses data that is not exactly the image", async () => {
    const { core, replies } = await create();
    const pixels = new Uint8Array([1, 2, 3, 4, 5, 6, 7, 8]);
    core.write(command("a=T,f=32,o=z,s=2,v=1,i=7", deflateSync(pixels)));
    expect(replies()).toContain("OK");
    expect([...core.images().pixels(7)!.data]).toEqual([...pixels]);
    core.write(command("a=T,f=32,o=z,s=1,v=1,i=8", deflateSync(pixels)));
    core.write(command("a=T,f=32,o=z,s=3,v=1,i=8", deflateSync(pixels)));
    // Expands to 200 MB.
    core.write(image("a=T,f=32,o=z,s=2,v=1,i=8", deflateSync(new Uint8Array(200_000_000))));
    expect(replies().match(/invalid data/g)?.length).toBeGreaterThanOrEqual(3);
    expect(core.images().pixels(8)).toBeNull();
    core.write(command("a=T,f=32,s=1,v=1,i=9", new Uint8Array(4)));
    expect(replies()).toContain("i=9;OK");
  });

  it("makes room for a new image and still shows it when both screens are full", async () => {
    const { core, replies } = await create();
    const full = new Uint8Array(1920 * 1080 * 4).fill(3);
    for (const screen of ["\x1b[?1049l", "\x1b[?1049h", "\x1b[?1049l", "\x1b[?1049h"]) {
      core.write(screen + image("a=T,f=32,s=1920,v=1080,i=5", full, false));
      core.write("\x1b_Gm=0;\x1b\\");
      expect(replies()).toContain("i=5;OK");
      core.write(image("a=T,f=32,o=z,s=1920,v=1080,i=6", deflateSync(full)));
      expect(replies()).toContain("i=6;OK");
      expect(core.images().pixels(6)?.data[0]).toBe(3);
      // Never finished.
      core.write(image("a=T,f=32,o=z,s=1920,v=1080,i=7", full.subarray(0, 100_000), false));
    }
  });

  it("keeps its speed when thousands of tiny images fill the room, and still answers a query", async () => {
    const { core, replies } = await create();
    const tiny = (from: number, count: number) =>
      Array.from({ length: count }, (_, n) => command("a=T,f=32,s=1,v=1,C=1,q=2,i=" + (from + n), new Uint8Array(4))).join("");
    core.write(tiny(1, 4096) + "\x1b[?1049h" + tiny(1, 1024));
    const started = performance.now();
    core.write(tiny(10_000, 2_000));
    expect(performance.now() - started).toBeLessThan(2_000);
    replies();
    core.write(command("a=q,f=24,s=1,v=1,i=77", new Uint8Array(3)));
    expect(replies()).toContain("i=77;OK");
  }, 30_000);

  it("gives room to a large image at once when thousands of tiny ones hold it", async () => {
    const { core, replies } = await create();
    let tiny = "";
    for (let id = 1; id <= 4096; id += 1) tiny += command("a=T,f=32,s=1,v=1,C=1,q=2,i=" + id, new Uint8Array(4));
    core.write(tiny + "\x1b[?1049h" + tiny);
    replies();
    const started = performance.now();
    core.write(image("a=T,f=32,s=1920,v=1080,i=5000", new Uint8Array(1920 * 1080 * 4)));
    expect(replies()).toContain("i=5000;OK");
    expect(performance.now() - started).toBeLessThan(5_000);
  }, 30_000);

  const noise = randomFillSync(new Uint8Array(1400 * 1400 * 4));
  const packed = deflateSync(noise);
  const smooth = deflateSync(new Uint8Array(1920 * 1080 * 3).fill(7));
  const sizes = [40, 90, 180, 360, 720, 1000, 1400];
  const floods: Record<string, () => string> = {
    "three compressed full HD images": () =>
      [1, 2, 3].map((id) => image("a=T,f=24,o=z,s=1920,v=1080,q=2,i=" + id, smooth)).join(""),
    "one image that does not compress": () => image("a=T,f=32,o=z,s=1400,v=1400,q=2,i=1", packed),
    "a finished and an unfinished image on each screen": () =>
      ["\x1b[?1049h", "\x1b[?1049l"]
        .map(
          (screen) =>
            screen +
            image("a=T,f=32,o=z,s=1400,v=1400,q=2,i=1", packed) +
            image("a=T,f=32,o=z,s=1400,v=1400,q=2,i=2", packed.subarray(0, -9_000), false),
        )
        .join(""),
    "raw images of every size": () =>
      sizes.map((size) => image("a=T,f=32,s=" + size + ",v=" + size + ",q=2", noise.subarray(0, size * size * 4))).join(""),
    "text on both screens and no image": () => "\x1b[?1049h" + "x".repeat(20_000) + "\x1b[?1049l",
    "placements without end": () =>
      image("a=T,f=32,s=1000,v=1000,q=2,i=10", noise.subarray(0, 4_000_000)) + "\x1b_Ga=p,i=10,p=1,C=1,q=2\x1b\\".repeat(5_000),
  };

  // Links and colors make scrollback as large as it gets.
  const line = Array.from({ length: 12 }, (_, n) => "\x1b[3" + (n % 8) + "m\x1b]8;;https://example.com/" + n + "\x07link " + n + " \x1b]8;;\x07").join("");
  const text = (line + "\r\n").repeat(12_000);

  it("resizes a very large window with full scrollback and images", async () => {
    const { core } = await create(120, 30);
    const flood = floods["a finished and an unfinished image on each screen"]!();
    for (const [cols, rows] of [[400, 120], [120, 30], [480, 135], [120, 30]] as const) {
      core.write("\x1b_Gm=0;\x1b\\" + flood + "\x1b_Gm=0;\x1b\\" + text);
      core.resize(cols, rows, 8, 16);
      expect(core.snapshot().rowData).toHaveLength(rows);
    }
  }, 60_000);

  it.each(Object.keys(floods))("leaves the text its memory: %s", async (name) => {
    const flood = floods[name]!();
    const { core } = await create(120, 30);
    const used: number[] = [];
    for (let round = 0; round < 4; round += 1) {
      core.write(text);
      const before = memoryMiB(core);
      // An unfinished image takes the next command as its data.
      core.write("\x1b_Gm=0;\x1b\\" + flood);
      // The region of the images, and a little for the lists of images and placements.
      if (round === 0) expect(memoryMiB(core) - before).toBeLessThanOrEqual(21);
      for (const [cols, rows] of [[200, 60], [80, 24], [240, 70], [120, 30]] as const) {
        core.resize(cols, rows, 8, 16);
        core.snapshot();
      }
      used.push(memoryMiB(core));
    }
    expect(used[3]).toBe(used[2]);
    expect(used[3]).toBeLessThan(100);
    core.write("\r\nstill here");
    expect(core.snapshot().rowData.map((row) => row.text.trim())).toContain("still here");
  }, 60_000);
});
