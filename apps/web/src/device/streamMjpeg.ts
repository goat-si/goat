// @effect-diagnostics globalFetch:off globalTimers:off - This browser transport runs without an Effect runtime.
// The MJPEG feed of an iOS Simulator (stream.ts). An `<img>` pointed at the stream never says that it ended or which
// status refused it, so the feed is read with fetch and the `<img>` gets one picture at a time.

export const MJPEG_FIRST_FRAME_TIMEOUT_MS = 8_000;
// A still screen sends nothing, and so does a dead helper: a new subscription tells them apart.
const MJPEG_QUIET_MS = 30_000;

const HEADER_LIMIT_BYTES = 16 * 1024;
// The host proxy follows parts up to the same size (crates/goat2-host-device/src/device/mjpeg.rs).
const PART_LIMIT_BYTES = 16 * 1024 * 1024;
const headerDecoder = new TextDecoder();

/** Cuts `--boundary\r\nContent-Length: N\r\n\r\n<N bytes>\r\n` parts out of a byte stream. */
export class MjpegPartParser {
  private buffer = new Uint8Array(256 * 1024);
  private length = 0;

  /** The newest whole picture in the bytes so far; older ones are skipped. Throws when the framing is unreadable. */
  push(bytes: Uint8Array): Blob | null {
    this.append(bytes);
    let offset = 0;
    let newest: Uint8Array<ArrayBuffer> | null = null;
    for (;;) {
      const headerEnd = this.findHeaderEnd(offset);
      if (headerEnd === -1) {
        if (this.length - offset > HEADER_LIMIT_BYTES) throw new Error("MJPEG part has no header");
        break;
      }
      const header = headerDecoder.decode(this.buffer.subarray(offset, headerEnd));
      const size = Number(/^content-length:[ \t]*(\d+)[ \t]*$/im.exec(header)?.[1]);
      if (!(size <= PART_LIMIT_BYTES)) throw new Error("MJPEG part has no usable length");
      const start = headerEnd + 4;
      if (this.length < start + size) break;
      newest = this.buffer.subarray(start, start + size);
      offset = start + size;
    }
    const picture = newest && new Blob([newest], { type: "image/jpeg" });
    this.buffer.copyWithin(0, offset, this.length);
    this.length -= offset;
    return picture;
  }

  private append(bytes: Uint8Array) {
    const needed = this.length + bytes.length;
    if (needed > this.buffer.length) {
      const grown = new Uint8Array(Math.max(needed, this.buffer.length * 2));
      grown.set(this.buffer.subarray(0, this.length));
      this.buffer = grown;
    }
    this.buffer.set(bytes, this.length);
    this.length = needed;
  }

  private findHeaderEnd(from: number): number {
    const last = Math.min(this.length - 4, from + HEADER_LIMIT_BYTES);
    for (let index = from; index <= last; index++) {
      if (
        this.buffer[index] === 13 &&
        this.buffer[index + 1] === 10 &&
        this.buffer[index + 2] === 13 &&
        this.buffer[index + 3] === 10
      )
        return index;
    }
    return -1;
  }
}

export type MjpegFeedEnd =
  | { readonly reason: "refused"; readonly status: number; readonly body: unknown }
  /** Pictures came and then stopped; the connection itself did not end. */
  | { readonly reason: "quiet" }
  | { readonly reason: "ended" };

/** Reads one MJPEG response until it ends, and reports that once. The returned function closes it silently. */
export function openMjpegFeed(options: {
  readonly url: string;
  readonly credentials: RequestCredentials;
  readonly isHidden: () => boolean;
  readonly onAnswer: (status: number) => void;
  readonly onFrame: (picture: Blob) => void;
  readonly onEnd: (end: MjpegFeedEnd) => void;
}): () => void {
  const controller = new AbortController();
  let closed = false;
  let hadFrame = false;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let reader: ReadableStreamDefaultReader<Uint8Array> | null = null;

  const close = () => {
    closed = true;
    if (timer !== null) clearTimeout(timer);
    timer = null;
    controller.abort();
    void reader?.cancel().catch(() => {});
  };
  const finish = (end: MjpegFeedEnd) => {
    if (closed) return;
    close();
    options.onEnd(end);
  };
  const watch = () => {
    if (timer !== null) clearTimeout(timer);
    timer = setTimeout(
      () => {
        if (options.isHidden()) watch();
        else finish({ reason: hadFrame ? "quiet" : "ended" });
      },
      hadFrame ? MJPEG_QUIET_MS : MJPEG_FIRST_FRAME_TIMEOUT_MS,
    );
  };

  const read = async () => {
    const response = await fetch(options.url, { signal: controller.signal, credentials: options.credentials });
    if (closed) return void response.body?.cancel().catch(() => {});
    options.onAnswer(response.status);
    if (!response.ok) {
      const body: unknown = await response.json().catch(() => null);
      return finish({ reason: "refused", status: response.status, body });
    }
    reader = response.body?.getReader() ?? null;
    const parser = new MjpegPartParser();
    while (reader !== null && !closed) {
      const { done, value } = await reader.read();
      if (done || closed) break;
      const picture = parser.push(value);
      if (picture === null) continue;
      hadFrame = true;
      watch();
      options.onFrame(picture);
    }
  };

  watch();
  void read()
    .catch(() => {})
    .then(() => finish({ reason: "ended" }));
  return close;
}

export interface MjpegPainter {
  readonly attach: (image: HTMLImageElement | null) => void;
  readonly push: (picture: Blob) => void;
  /** Lets go of the image and the last picture. */
  readonly reset: () => void;
}

/** Shows pictures in an `<img>`: one decode at a time, and only the newest picture waits. */
export function createMjpegPainter(events: {
  readonly onShown: () => void;
  readonly onBroken: () => void;
}): MjpegPainter {
  let image: HTMLImageElement | null = null;
  let newest: Blob | null = null;
  let waiting = false;
  let loading: string | null = null;

  const release = () => {
    if (loading !== null) URL.revokeObjectURL(loading);
    loading = null;
  };
  const show = () => {
    if (image === null || newest === null || !waiting || loading !== null) return;
    waiting = false;
    loading = URL.createObjectURL(newest);
    image.src = loading;
  };
  const onLoad = () => {
    if (loading === null) return;
    release();
    events.onShown();
    show();
  };
  const onError = () => {
    if (loading === null) return;
    release();
    events.onBroken();
  };
  const attach = (next: HTMLImageElement | null) => {
    if (image === next) return;
    image?.removeEventListener("load", onLoad);
    image?.removeEventListener("error", onError);
    image?.removeAttribute("src");
    release();
    image = next;
    image?.addEventListener("load", onLoad);
    image?.addEventListener("error", onError);
    // A still screen may send no other picture, so a new image starts from the last one.
    waiting = newest !== null;
    show();
  };

  return {
    attach,
    push(picture) {
      newest = picture;
      waiting = true;
      show();
    },
    reset() {
      newest = null;
      attach(null);
    },
  };
}
