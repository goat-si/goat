// Browser and hub doubles for the device stream outage tests (stream.tickets, stream.snapshots and stream.mjpeg).
import { vi } from "vitest";
import { createDeviceStreamClient, type DeviceStreamTarget } from "../stream.ts";
import { packAvcc } from "../stream.testkit.ts";

export interface FakeStreamRequest {
  readonly kind: "avcc" | "mjpeg" | "screenshot" | "api" | "webrtc";
  readonly url: string;
  readonly at: number;
  readonly signal: AbortSignal | undefined;
}

type FakeStreamAnswer = Response | "hang" | "offline";

export class FakeStreamSocket {
  static readonly OPEN = 1;
  readonly url: string;
  readonly at = Date.now();
  readonly sent: unknown[] = [];
  readyState = 0;
  binaryType = "";
  onopen: (() => void) | null = null;
  onmessage: ((event: { data: unknown }) => void) | null = null;
  onclose: ((event: { code: number; reason: string }) => void) | null = null;
  onerror: (() => void) | null = null;
  constructor(url: string) {
    this.url = url;
  }
  open() {
    this.readyState = 1;
    this.onopen?.();
  }
  drop(code: number) {
    this.readyState = 3;
    this.onclose?.({ code, reason: "" });
  }
  send(data: unknown) {
    this.sent.push(data);
  }
  close() {
    this.readyState = 3;
  }
}

/** An `<img>` that loads the blob it was given when the test says so, or at once with `autoLoad`. */
export class FakeMjpegImage {
  readonly sources: string[] = [];
  naturalWidth = 0;
  naturalHeight = 0;
  autoLoad: boolean;
  private readonly listeners = new Map<string, Set<() => void>>();
  constructor(autoLoad = true) {
    this.autoLoad = autoLoad;
  }
  set src(value: string) {
    this.sources.push(value);
    if (this.autoLoad) queueMicrotask(() => this.load());
  }
  load() {
    this.naturalWidth = 390;
    this.naturalHeight = 844;
    this.emit("load");
  }
  emit(name: "load" | "error") {
    for (const listener of [...(this.listeners.get(name) ?? [])]) listener();
  }
  addEventListener(name: string, listener: () => void) {
    this.listeners.set(name, (this.listeners.get(name) ?? new Set()).add(listener));
  }
  removeEventListener(name: string, listener: () => void) {
    this.listeners.get(name)?.delete(listener);
  }
  removeAttribute() {
    this.naturalWidth = 0;
    this.naturalHeight = 0;
  }
}

const encodeText = (text: string) => new TextEncoder().encode(text);

export function mjpegPart(name: string): Uint8Array {
  const body = new Uint8Array([0xff, 0xd8, ...encodeText(name), 0xff, 0xd9]);
  const head = encodeText(`--frame\r\nContent-Type: image/jpeg\r\nContent-Length: ${body.length}\r\n\r\n`);
  return new Uint8Array([...head, ...body, 13, 10]);
}

/** An MJPEG answer the test feeds and ends itself. */
export function mjpegResponse(...names: string[]) {
  let feed: ReadableStreamDefaultController<Uint8Array> | null = null;
  const body = new ReadableStream<Uint8Array>({
    start(controller) {
      feed = controller;
      for (const name of names) controller.enqueue(mjpegPart(name));
    },
  });
  return {
    response: new Response(body, {
      status: 200,
      headers: { "content-type": "multipart/x-mixed-replace; boundary=frame" },
    }),
    push: (name: string) => feed?.enqueue(mjpegPart(name)),
    end: () => feed?.close(),
    fail: () => feed?.error(new Error("connection reset")),
  };
}

export const snapshotResponse = (name: string) =>
  new Response(name, { status: 200, headers: { "content-type": "image/png" } });

export const refusalResponse = (status: number, body: Record<string, unknown>) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });

export const AVCC_PICTURE = packAvcc([
  { type: 1, payload: new Uint8Array([0x01, 0x64, 0x00, 0x33]) },
  { type: 2, payload: new Uint8Array([0x02]) },
]);

/**
 * Browser and hub doubles for the outage tests. `answers` decides each request, `decodes` whether the video decoder
 * gives pictures back, and `drawn` lists every picture that reached the screen. Undo with `vi.unstubAllGlobals()`.
 */
export function installStreamHarness(options: { readonly webCodecs?: boolean } = {}) {
  const harness = {
    answers: {
      avcc: () => "hang",
      mjpeg: () => "hang",
      screenshot: () => snapshotResponse("shot"),
      api: () => new Response("{}", { status: 200 }),
      webrtc: () => "hang",
    } as Record<FakeStreamRequest["kind"], (request: FakeStreamRequest) => FakeStreamAnswer>,
    requests: [] as FakeStreamRequest[],
    sockets: [] as FakeStreamSocket[],
    onSocket: (_socket: FakeStreamSocket) => {},
    decodes: true,
    drawn: [] as string[],
    /** Holds snapshot decodes back while set. */
    decodeGate: null as Promise<void> | null,
    events: [] as string[],
    curtains: [] as (string | null)[],
    hidden: false,
    setHidden(hidden: boolean) {
      harness.hidden = hidden;
      for (const listener of [...visibilityListeners]) listener();
    },
    of: (kind: FakeStreamRequest["kind"]) => harness.requests.filter((request) => request.kind === kind),
    sink: {
      present(source: unknown) {
        harness.drawn.push((source as { name: string }).name);
        return true;
      },
      reclaim() {
        harness.drawn.push("cleared");
      },
    },
  };
  const visibilityListeners = new Set<() => void>();
  vi.stubGlobal("document", {
    get hidden() {
      return harness.hidden;
    },
    addEventListener: (_name: string, listener: () => void) => visibilityListeners.add(listener),
    removeEventListener: (_name: string, listener: () => void) => visibilityListeners.delete(listener),
  });
  vi.stubGlobal("requestAnimationFrame", undefined);
  vi.stubGlobal(
    "WebSocket",
    class extends FakeStreamSocket {
      constructor(url: string) {
        super(url);
        harness.sockets.push(this);
        queueMicrotask(() => harness.onSocket(this));
      }
    },
  );
  vi.stubGlobal("fetch", (input: string, init?: RequestInit) => {
    const kind = input.includes("/stream.avcc")
      ? "avcc"
      : input.includes("/stream.mjpeg")
        ? "mjpeg"
        : input.includes("/api/screenshot")
          ? "screenshot"
          : input.includes("/webrtc/")
            ? "webrtc"
            : "api";
    const signal = init?.signal ?? undefined;
    const request = { kind, url: input, at: Date.now(), signal } as const;
    harness.requests.push(request);
    return new Promise<Response>((resolve, reject) => {
      signal?.addEventListener("abort", () => reject(new DOMException("Aborted", "AbortError")), { once: true });
      const answer = harness.answers[kind](request);
      if (answer === "offline") reject(new TypeError("Failed to fetch"));
      else if (answer !== "hang") resolve(answer);
    });
  });
  vi.stubGlobal("createImageBitmap", async (blob: Blob) => {
    const name = await blob.text();
    await harness.decodeGate;
    return { name, width: 390, height: 844, close: () => {} };
  });
  if (options.webCodecs !== false) {
    vi.stubGlobal(
      "EncodedVideoChunk",
      class {
        readonly init: unknown;
        constructor(init: unknown) {
          this.init = init;
        }
      },
    );
    vi.stubGlobal(
      "VideoDecoder",
      class {
        static isConfigSupported = async () => ({ supported: true });
        state = "unconfigured";
        decodeQueueSize = 0;
        private readonly output: (frame: unknown) => void;
        constructor(init: { output: (frame: unknown) => void }) {
          this.output = init.output;
        }
        configure() {
          this.state = "configured";
        }
        decode() {
          if (harness.decodes) this.output({ name: "live", displayWidth: 390, displayHeight: 844, close: () => {} });
        }
        close() {
          this.state = "closed";
        }
      },
    );
  }
  return harness;
}

/** A stream client on the harness; everything it reports lands in `harness.events` in order. */
export function openStream(
  harness: ReturnType<typeof installStreamHarness>,
  target: Pick<DeviceStreamTarget, "platform" | "deviceId"> & Partial<DeviceStreamTarget> & { readonly ticket?: string },
  onUnauthorized: () => void = () => {},
) {
  const { ticket, ...rest } = target;
  return createDeviceStreamClient(
    {
      access: {
        httpBase: "http://hub.test/api/device-hub",
        wsBase: "ws://hub.test/api/device-hub",
        query: ticket ? { wsTicket: ticket, hostId: "local" } : {},
        credentials: false,
      },
      ...rest,
    },
    harness.sink,
    {
      onStatus: (status) => {
        if (harness.events.at(-1) !== status) harness.events.push(status);
      },
      onScreen: () => {},
      onUnauthorized: () => {
        harness.events.push("unauthorized");
        onUnauthorized();
      },
      onMjpegFallback: () => harness.events.push("mjpeg"),
      onCanvasVideo: () => harness.events.push("canvas"),
      onSnapshotFallback: (active) => harness.events.push(active ? "snapshots on" : "snapshots off"),
      onCurtain: (curtain) => harness.curtains.push(curtain),
      onPictureCleared: () => harness.events.push("cleared"),
      onInputConnected: () => {},
    },
  );
}
