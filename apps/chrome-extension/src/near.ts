// The ways to a paired host: the local port, and the person's own Pen relay when nothing here proves to be that host.
import { concatBytes } from "@goat2/pen-protocol/client/bytes";
import { Kind, MAX_CIPHERTEXT } from "@goat2/pen-protocol/client/noise";
import { openSession } from "@goat2/pen-protocol/client/race";
import type { RelaySocketLike } from "@goat2/pen-protocol/client/relay-client";
import { openStream } from "@goat2/pen-protocol/client/stream";
import { relayOrigin } from "@goat2/pen-protocol/wire";
import { base64UrlDecode } from "./auth.ts";
import type { LineOptions, Messages } from "./line.ts";
import type { ClockAdapter } from "./nativePort.ts";
import { isRecord, MAX_CLIENT_FRAME_BYTES } from "./protocol.ts";

/** How long the local port has before Pen is dialed too. */
export const LOCAL_HEAD_START_MS = 1_500;
/** Pen gives a browser key two sessions at once, and each relay raced takes one. */
const MAX_RELAYS = 2;
/** Two of the largest frames. More than that is waiting only when the other side stopped reading. */
const MAX_QUEUED_BYTES = 2 * MAX_CLIENT_FRAME_BYTES;

export interface Connection extends Messages {
  /** Why the host ended it: its close code, or null. Over Pen never the relay's own code. */
  readonly code: () => number | null;
  close(): void;
}

/** Where the host is on Pen. It sends this itself, once it is proved. */
export interface Route {
  readonly nodeId: string;
  readonly noisePub: string;
  readonly relays: readonly string[];
}

export function readRoute(value: unknown): Route | null {
  if (!isRecord(value)) return null;
  const { nodeId, noisePub, relays } = value;
  if (typeof nodeId !== "string" || !/^[a-z2-7]{26}$/.test(nodeId)) return null;
  if (typeof noisePub !== "string" || !/^[A-Za-z0-9_-]{43}$/.test(noisePub)) return null;
  if (!Array.isArray(relays)) return null;
  // Pen's settings write a relay as https:// or wss://.
  const known = relays.flatMap((relay) => {
    const origin = typeof relay === "string" && URL.canParse(relay) ? relayOrigin(relay) : "";
    return /^wss:\/\/[a-z0-9.-]+$/.test(origin) ? [origin] : [];
  });
  return known.length === 0 ? null : { nodeId, noisePub, relays: [...new Set(known)].slice(0, MAX_RELAYS) };
}

/**
 * A stream to the host's `goat2-chrome` service (crates/goat2-host-ws/src/chrome_bridge_ws/relay.rs). A message is its
 * length (4 bytes, big-endian) and its bytes. Length 0 ends the stream, with the close code (2 bytes) after it.
 */
export async function dialPen(
  route: Route,
  options: Pick<LineOptions, "browserKey" | "proto" | "random">,
  clock: ClockAdapter,
  createSocket: (url: string) => WebSocket,
): Promise<Connection> {
  const { session } = await openSession({
    relays: route.relays,
    nodeId: route.nodeId,
    serverNoisePub: base64UrlDecode(route.noisePub),
    kind: Kind.Session,
    payload: { v: 1, stream: "service", name: "goat2-chrome" },
    proto: options.proto,
    localStatic: options.browserKey,
    random: options.random,
    clock: {
      now: () => clock.wallNow(),
      setTimer(ms, fn) {
        const timer = clock.setTimeout(fn, ms);
        return { cancel: () => clock.clearTimeout(timer) };
      },
    },
    factory: (url) => createSocket(url) as RelaySocketLike,
  });
  const stream = openStream(session);
  let code: number | null = null;
  let held = new Uint8Array(0);
  let written = Promise.resolve();
  let queued = 0;
  const take = async (length: number) => {
    while (held.length < length) {
      const more = await stream.read();
      if (more === null) throw new Error("The connection to GOAT ended.");
      held = new Uint8Array(concatBytes(held, more));
    }
    const taken = held.slice(0, length);
    held = held.slice(length);
    return taken;
  };
  const close = () => stream.close(1000);
  return {
    code: () => code,
    close,
    send(message) {
      const length = new Uint8Array(4);
      new DataView(length.buffer).setUint32(0, message.length);
      queued += message.length;
      if (queued > MAX_QUEUED_BYTES) return close();
      written = written
        .then(() => stream.write(concatBytes(length, message)))
        .then(() => void (queued -= message.length), close);
    },
    async next() {
      const length = new DataView((await take(4)).buffer).getUint32(0);
      if (length === 0) code = new DataView((await take(2)).buffer).getUint16(0);
      if (length === 0 || length > MAX_CIPHERTEXT) throw new Error("The connection to GOAT ended.");
      return take(length);
    },
  };
}

/** The first of the two to succeed. `relayed` starts after the head start, or once `local` failed. */
export async function nearest<T>(local: Promise<T>, relayed: () => Promise<T>, clock: ClockAdapter): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const wait = new Promise<void>((resolve) => {
    timer = clock.setTimeout(resolve, LOCAL_HEAD_START_MS);
    local.catch(() => resolve());
  });
  let decided = false;
  const second = wait.then(() => (decided ? local : relayed()));
  try {
    return await Promise.any([local, second]);
  } finally {
    decided = true;
    clock.clearTimeout(timer!);
  }
}
