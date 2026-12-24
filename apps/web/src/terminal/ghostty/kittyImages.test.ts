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

async function create() {
  const replies: string[] = [];
  const core = await GhosttyTerminalCore.create(
    20,
    5,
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

  it("keeps its limits over a reset and reads the next image after a refused one", async () => {
    const { core, replies } = await create();
    core.resetAndWrite("");
    core.write(image("a=T,f=32,s=3000,v=3000,i=5", new Uint8Array(20_000)));
    expect(replies()).toContain("dimensions too large");
    core.write(command("a=T,f=32,s=1,v=1,i=6", new Uint8Array(4)));
    expect(replies()).toContain("i=6;OK");
  });

  it("stays below its memory maximum under floods of images and text, and still works", async () => {
    const { core } = await create();
    const pixels = new Uint8Array(1000 * 1000 * 4);
    const text = ("x".repeat(19) + "\r\n").repeat(20_000);
    const flood = () => {
      for (const screen of ["\x1b[?1049l", "\x1b[?1049h"]) {
        core.write(screen);
        for (let index = 0; index < 4; index += 1) core.write(image("a=T,f=32,s=1000,v=1000,q=2,i=" + (index + 10), pixels));
        core.write("\x1b_Ga=p,i=10,p=1,C=1,q=2\x1b\\".repeat(5_000));
        core.write(image("a=T,f=32,s=1000,v=1000,q=2,i=99", pixels.subarray(0, 100_000), false));
        core.write("\x1b_Gm=0;\x1b\\");
      }
      core.write("\x1b[?1049l" + text);
    };
    flood();
    flood();
    const settled = memoryMiB(core);
    flood();
    flood();
    expect(memoryMiB(core)).toBe(settled);
    expect(settled).toBeLessThan(60);
    core.write("\r\nstill here");
    expect(core.snapshot().rowData.map((row) => row.text)).toContain("still here");
  }, 60_000);
});
