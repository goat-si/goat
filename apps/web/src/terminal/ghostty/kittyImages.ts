import type { GhosttyRuntime } from "./runtime";

const SUCCESS = 0;
const TERMINAL_DATA_KITTY_GRAPHICS = 30;
const TERMINAL_OPTION_STORAGE_LIMIT = 15;
const TERMINAL_OPTION_APC_MAX_BYTES_KITTY = 20;
const GRAPHICS_DATA = { placements: 1, generation: 2 } as const;
const PLACEMENT_DATA = { imageId: 1, xOffset: 4, yOffset: 5, z: 12 } as const;
const IMAGE_DATA = { width: 3, height: 4, format: 5, pointer: 7, length: 8, generation: 9 } as const;
const FORMAT = { rgb: 0, rgba: 1 } as const;

/** Per screen. One image is at most this large too (native/libghostty-vt/patches/0005). */
const STORAGE_BYTES = 8 * 1024 * 1024;
/** A program sends an image in chunks of at most 4 KiB. */
const COMMAND_BYTES = 1024 * 1024;

// GhosttyKittyGraphicsPlacementRenderInfo on wasm32 (kitty_graphics.h). The type JSON of the library leaves it out.
const RENDER_INFO = {
  pixelWidth: 4,
  pixelHeight: 8,
  column: 20,
  row: 24,
  visible: 28,
  sourceX: 32,
  sourceY: 36,
  sourceWidth: 40,
  sourceHeight: 44,
  size: 48,
} as const;
const SCRATCH_BYTES = 16;

export interface KittyPlacement {
  readonly imageId: number;
  /** Another value means other pixels, also for the same image id. */
  readonly generation: bigint;
  /** The cell of its top left corner in the viewport. The row is negative when its top has scrolled away. */
  readonly column: number;
  readonly row: number;
  /** Pixels of the terminal, whose cells have the size of the last resize. */
  readonly xOffset: number;
  readonly yOffset: number;
  readonly width: number;
  readonly height: number;
  readonly source: { readonly x: number; readonly y: number; readonly width: number; readonly height: number };
  /** Below 0 the image is behind the text. */
  readonly z: number;
}

/**
 * Reads the images a program sent with the Kitty graphics protocol. The library decodes and stores them, answers the
 * program and moves them with the text. Only raw pixels sent in the terminal itself are accepted: no files, no PNG.
 */
export class KittyImages {
  private readonly runtime: GhosttyRuntime;
  private readonly terminal: number;
  private readonly scratch: number;
  private readonly info: number;
  private readonly iteratorSlot: number;

  constructor(runtime: GhosttyRuntime, terminal: number) {
    this.runtime = runtime;
    this.terminal = terminal;
    this.scratch = runtime.alloc(SCRATCH_BYTES);
    this.info = runtime.alloc(RENDER_INFO.size);
    this.iteratorSlot = runtime.allocOpaque();
    if (runtime.call("ghostty_kitty_graphics_placement_iterator_new", 0, this.iteratorSlot) !== SUCCESS)
      throw new Error("libghostty-vt failed to create an image iterator");
    runtime.memoryDataView().setBigUint64(this.scratch, BigInt(STORAGE_BYTES), true);
    runtime.call("ghostty_terminal_set", terminal, TERMINAL_OPTION_STORAGE_LIMIT, this.scratch);
    runtime.memoryDataView().setUint32(this.scratch, COMMAND_BYTES, true);
    runtime.call("ghostty_terminal_set", terminal, TERMINAL_OPTION_APC_MAX_BYTES_KITTY, this.scratch);
  }

  /** The visible placements, lowest first. Empty at almost no cost while the program has sent no image. */
  placements(): KittyPlacement[] {
    const graphics = this.graphics();
    if (graphics === 0) return [];
    const { runtime, scratch, info } = this;
    if (this.read64("ghostty_kitty_graphics_get", graphics, GRAPHICS_DATA.generation) === 0n) return [];
    if (runtime.call("ghostty_kitty_graphics_get", graphics, GRAPHICS_DATA.placements, this.iteratorSlot) !== SUCCESS)
      return [];
    const iterator = runtime.readPointer(this.iteratorSlot);
    const found: KittyPlacement[] = [];
    const field = (data: number) => {
      runtime.memoryDataView().setUint32(scratch, 0, true);
      runtime.call("ghostty_kitty_graphics_placement_get", iterator, data, scratch);
      return runtime.memoryDataView();
    };
    while (runtime.call("ghostty_kitty_graphics_placement_next", iterator) !== 0) {
      const imageId = field(PLACEMENT_DATA.imageId).getUint32(scratch, true);
      const image = runtime.call("ghostty_kitty_graphics_image", graphics, imageId);
      if (image === 0) continue;
      runtime.memoryDataView().setUint32(info, RENDER_INFO.size, true);
      const result = runtime.call("ghostty_kitty_graphics_placement_render_info", iterator, image, this.terminal, info);
      const view = runtime.memoryDataView();
      if (result !== SUCCESS || view.getUint8(info + RENDER_INFO.visible) === 0) continue;
      const u32 = (offset: number) => view.getUint32(info + offset, true);
      const geometry = {
        column: view.getInt32(info + RENDER_INFO.column, true),
        row: view.getInt32(info + RENDER_INFO.row, true),
        width: u32(RENDER_INFO.pixelWidth),
        height: u32(RENDER_INFO.pixelHeight),
        source: {
          x: u32(RENDER_INFO.sourceX),
          y: u32(RENDER_INFO.sourceY),
          width: u32(RENDER_INFO.sourceWidth),
          height: u32(RENDER_INFO.sourceHeight),
        },
      };
      if (geometry.source.width === 0 || geometry.source.height === 0) continue;
      found.push({
        imageId,
        generation: this.read64("ghostty_kitty_graphics_image_get", image, IMAGE_DATA.generation),
        ...geometry,
        xOffset: field(PLACEMENT_DATA.xOffset).getUint32(scratch, true),
        yOffset: field(PLACEMENT_DATA.yOffset).getUint32(scratch, true),
        z: field(PLACEMENT_DATA.z).getInt32(scratch, true),
      });
    }
    return found.sort((a, b) => a.z - b.z || a.imageId - b.imageId);
  }

  /** A copy of an image's pixels as RGBA, null when it is gone or in a format we do not draw. */
  pixels(imageId: number): ImageData | null {
    const graphics = this.graphics();
    const image = graphics === 0 ? 0 : this.runtime.call("ghostty_kitty_graphics_image", graphics, imageId);
    if (image === 0) return null;
    const field = (data: number) => Number(this.read64("ghostty_kitty_graphics_image_get", image, data) & 0xffffffffn);
    const width = field(IMAGE_DATA.width);
    const height = field(IMAGE_DATA.height);
    const format = field(IMAGE_DATA.format);
    const bytes = this.runtime.bytes(field(IMAGE_DATA.pointer), field(IMAGE_DATA.length));
    const step = format === FORMAT.rgba ? 4 : format === FORMAT.rgb ? 3 : 0;
    if (step === 0 || width === 0 || height === 0 || bytes.length !== width * height * step) return null;
    const rgba = new Uint8ClampedArray(width * height * 4);
    if (step === 4) rgba.set(bytes);
    else {
      for (let from = 0, to = 0; from < bytes.length; from += 3, to += 4) {
        rgba[to] = bytes[from] ?? 0;
        rgba[to + 1] = bytes[from + 1] ?? 0;
        rgba[to + 2] = bytes[from + 2] ?? 0;
        rgba[to + 3] = 255;
      }
    }
    return new ImageData(rgba, width, height);
  }

  dispose(): void {
    const iterator = this.runtime.readPointer(this.iteratorSlot);
    if (iterator) this.runtime.call("ghostty_kitty_graphics_placement_iterator_free", iterator);
    this.runtime.freeOpaque(this.iteratorSlot);
    this.runtime.free(this.info, RENDER_INFO.size);
    this.runtime.free(this.scratch, SCRATCH_BYTES);
  }

  /** The image storage of the active screen, valid until the next write. */
  private graphics(): number {
    const { runtime, scratch } = this;
    runtime.memoryDataView().setUint32(scratch, 0, true);
    const result = runtime.call("ghostty_terminal_get", this.terminal, TERMINAL_DATA_KITTY_GRAPHICS, scratch);
    return result === SUCCESS ? runtime.memoryDataView().getUint32(scratch, true) : 0;
  }

  private read64(name: string, handle: number, data: number): bigint {
    this.runtime.memoryDataView().setBigUint64(this.scratch, 0n, true);
    this.runtime.call(name, handle, data, this.scratch);
    return this.runtime.memoryDataView().getBigUint64(this.scratch, true);
  }
}
