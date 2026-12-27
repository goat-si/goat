// The pictures rhwp asks the browser to decode, kept per page and inside one budget. rhwp's memory ceiling does not cover canvases,
// bitmaps and blobs, so a page with many or huge pictures is limited here, before anything is decoded.

export const MAX_PICTURE_PIXELS = 64 * 1024 * 1024;
export const MAX_PAGE_PICTURES = 128;
export const MAX_PAGE_PICTURE_BYTES = 64 * 1024 * 1024;
/** Pages whose pictures are on their way. The viewer paints a few pages around the visible one. */
const MAX_PAGES = 8;

interface PageClaim<Placement> {
  readonly scale: number;
  readonly pictures: Map<string, { readonly pixels: number; readonly placement: Placement }>;
  bytes: number;
}

/** `release` takes a supplied picture back from rhwp. A key stands for one picture at one place and size. */
export function createPictureLedger<Placement>(release: (key: string) => void) {
  /** Oldest first. */
  const pages = new Map<number, PageClaim<Placement>>();
  /** Pictures that will not be shown: over the budget by themselves, or refused by the decoder. */
  const skipped = new Set<string>();

  const pixelsInUse = () => {
    let total = 0;
    for (const page of pages.values()) for (const { pixels } of page.pictures.values()) total += pixels;
    return total;
  };

  const finish = (index: number) => {
    const page = pages.get(index);
    if (!page) return;
    pages.delete(index);
    for (const key of page.pictures.keys()) {
      if (![...pages.values()].some((other) => other.pictures.has(key))) release(key);
    }
  };

  return {
    /** Starts or continues a page. Another scale means other pictures, so the earlier ones go. */
    begin(index: number, scale: number) {
      const known = pages.get(index);
      if (known && known.scale !== scale) finish(index);
      const page = pages.get(index) ?? { scale, pictures: new Map(), bytes: 0 };
      pages.delete(index);
      pages.set(index, page);
      for (const oldest of pages.keys()) {
        if (pages.size <= MAX_PAGES) break;
        finish(oldest);
      }
    },
    /** Whether a picture of this page may be decoded. Other pages give way first. */
    claim(index: number, key: string, placement: Placement, pixels: number, bytes: number): boolean {
      const page = pages.get(index);
      if (!page || skipped.has(key)) return false;
      if (page.pictures.has(key)) return true;
      if (page.pictures.size >= MAX_PAGE_PICTURES || page.bytes + bytes > MAX_PAGE_PICTURE_BYTES) {
        skipped.add(key);
        return false;
      }
      while (pixelsInUse() + pixels > MAX_PICTURE_PIXELS) {
        const other = [...pages.keys()].find((candidate) => candidate !== index);
        if (other === undefined) {
          skipped.add(key);
          return false;
        }
        finish(other);
      }
      page.pictures.set(key, { pixels, placement });
      page.bytes += bytes;
      return true;
    },
    /** Where a picture goes, or undefined when its page gave way in the meantime. */
    placement(key: string): Placement | undefined {
      for (const page of pages.values()) {
        const found = page.pictures.get(key);
        if (found) return found.placement;
      }
      return undefined;
    },
    skip: (key: string) => void skipped.add(key),
    finish,
    /** True once any picture was left out. */
    limited: () => skipped.size > 0,
    pixelsInUse,
  };
}
