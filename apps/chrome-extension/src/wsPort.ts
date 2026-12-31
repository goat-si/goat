// The host over an encrypted WebSocket, with the interface of a Native Messaging port, so NativePortManager runs the same
// protocol over either.
import { GOAT2_NOISE_PROTO, MAX_CIPHERTEXT } from "@goat2/pen-protocol/client/noise";
import { rejectDuplicateJsonObjectKeys } from "./framing.ts";
import { LINE_PROTOCOL, openLine, pairLine, type Line, type LineOptions } from "./line.ts";
import { SYSTEM_CLOCK, type ClockAdapter } from "./nativePort.ts";
import { dialPen, LOCAL_HEAD_START_MS, nearest, readRoute, type Connection, type Route } from "./near.ts";

/** The release GOAT's listener (crates/goat2-host-ws/src/chrome_bridge_ws.rs), the GOAT Native Messaging reaches too. */
export const LOCAL_HOST = { url: "ws://127.0.0.1:17831/chrome-bridge", proto: GOAT2_NOISE_PROTO };

/** The host allows as long from accepting the connection to the first frame. */
const OPEN_TIMEOUT_MS = 10_000;
/** While on Pen: how often the local port is tried. */
const LOCAL_PROBE_MS = 5 * 60_000;

export interface WsPortOptions extends LineOptions {
  readonly url: string;
  /** The paired host's key, or a code to pair with. A caller gives a code to one port only. */
  readonly trust: Uint8Array | string;
  /** Where the paired host is on Pen, when it allows that. */
  readonly route: Route | null;
  /** The host is proved and accepts this browser. After a pairing, from now on `trust` is `hostKey`. */
  readonly onOpen: (hostKey: Uint8Array) => void;
  /** The proved host told its address on Pen, or null once a person took that way away. */
  readonly onRoute: (route: Route | null) => void;
  /** Whether ending the connection now would interrupt nothing. */
  readonly isIdle: () => boolean;
  /**
   * An end this side did not ask for, with the close code if one came. Anything that holds the port can send one, so it
   * never removes a pairing.
   */
  readonly onClosed: (code: number | null) => void;
  readonly createSocket?: (url: string, protocol?: string) => WebSocket;
  readonly clock?: ClockAdapter;
}

type Listener<T extends readonly unknown[]> = (...args: T) => void;

function event<T extends readonly unknown[]>() {
  const listeners = new Set<Listener<T>>();
  return {
    emit: (...args: T) => listeners.forEach((listener) => listener(...args)),
    addListener: (listener: Listener<T>) => void listeners.add(listener),
    removeListener: (listener: Listener<T>) => void listeners.delete(listener),
  };
}

/** The socket's messages in order, and its end. */
function readSocket(socket: WebSocket): Connection & { readonly opened: Promise<void> } {
  const inbox: Uint8Array[] = [];
  let closing = false;
  let ended: Error | null = null;
  let code: number | null = null;
  let wake: () => void = () => {};
  socket.binaryType = "arraybuffer";
  const end = (message: string) => {
    ended ??= new Error(message);
    wake();
  };
  const opened = new Promise<void>((resolve, reject) => {
    socket.addEventListener("open", () => resolve());
    socket.addEventListener("close", (closed) => {
      code = closed.code;
      end("The connection to GOAT ended.");
      reject(ended);
    });
  });
  socket.addEventListener("message", ({ data }: MessageEvent<unknown>) => {
    if (ended !== null) return;
    if (!(data instanceof ArrayBuffer) || data.byteLength > MAX_CIPHERTEXT) {
      return end("The host sent a message that is not valid.");
    }
    inbox.push(new Uint8Array(data));
    wake();
  });
  return {
    opened,
    code: () => code,
    close() {
      if (closing) return;
      closing = true;
      end("The connection was closed.");
      inbox.length = 0;
      socket.close();
    },
    send: (message) => socket.send(new Uint8Array(message)),
    async next() {
      for (;;) {
        const message = inbox.shift();
        if (message !== undefined) return message;
        if (ended !== null) throw ended;
        await new Promise<void>((resolve) => (wake = resolve));
      }
    },
  };
}

interface Open {
  readonly line: Line;
  readonly connection: Connection;
}

/** Connects at once and returns the port, as `chrome.runtime.connectNative` does. */
export function connectWsPort(options: WsPortOptions): chrome.runtime.Port {
  const clock = options.clock ?? SYSTEM_CLOCK;
  const onMessage = event<[message: unknown]>();
  const onDisconnect = event<[]>();
  const createSocket = options.createSocket ?? ((url, protocol) => new WebSocket(url, protocol));
  const { trust, route } = options;
  const connections = new Set<Connection>();
  let current: Open | null = null;
  let waiting: Uint8Array[] = [];
  let left = false;
  let decided = false;
  let goingHome = false;
  const penSockets: WebSocket[] = [];
  let probe: ReturnType<typeof setInterval> | undefined;
  let stop: () => void = () => {};
  const stopped = new Promise<never>((_, reject) => (stop = () => reject(new Error("The connection was closed."))));

  /** Closed with the port, and at once if another one was faster. */
  const keep = <T extends Connection>(connection: T): T => {
    connections.add(connection);
    if (decided) connection.close();
    return connection;
  };
  const closeAll = (except?: Connection) => {
    decided = true;
    for (const connection of connections) if (connection !== except) connection.close();
    if (except === undefined || except === local) for (const socket of penSockets) socket.close();
  };
  const local = keep(readSocket(createSocket(options.url, LINE_PROTOCOL)));
  const timer = clock.setTimeout(stop, OPEN_TIMEOUT_MS + (route === null ? 0 : LOCAL_HEAD_START_MS));

  const post = (frame: Uint8Array) => {
    if (current === null) waiting.push(frame);
    else current.line.seal(frame).forEach(current.connection.send);
  };
  const openLocal = async (connection: ReturnType<typeof readSocket>, hostKey: Uint8Array): Promise<Open> => {
    try {
      await connection.opened;
      return { line: await openLine(connection, options, hostKey), connection };
    } catch (error) {
      // Not the host, so nothing more is taken from it while Pen is dialed.
      connection.close();
      throw error;
    }
  };
  const openPen = async (to: Route, hostKey: Uint8Array): Promise<Open> => {
    const dial = (url: string) => {
      if (decided) throw new Error("The connection was closed.");
      const socket = createSocket(url);
      penSockets.push(socket);
      return socket;
    };
    if (decided) throw new Error("The connection was closed.");
    const connection = keep(await dialPen(to, options, clock, dial));
    return { line: await openLine(connection, options, hostKey), connection };
  };
  /** Ends an idle connection over Pen when the host proves to be here again. The next one is then local. */
  const probeLocal = async (hostKey: Uint8Array) => {
    if (!options.isIdle()) return;
    const connection = readSocket(createSocket(options.url, LINE_PROTOCOL));
    connections.add(connection);
    const giveUp = clock.setTimeout(connection.close, LOCAL_HEAD_START_MS);
    try {
      await openLocal(connection, hostKey);
      goingHome = options.isIdle();
      if (goingHome) stop();
    } catch {
      // Not here.
    } finally {
      clock.clearTimeout(giveUp);
      connection.close();
      connections.delete(connection);
    }
  };

  const open = async (): Promise<Uint8Array> => {
    if (typeof trust === "string") {
      await local.opened;
      const { line, hostKey } = await pairLine(local, options, trust);
      current = { line, connection: local };
      return hostKey;
    }
    const here = openLocal(local, trust);
    current = route === null ? await here : await nearest(here, () => openPen(route, trust), clock);
    closeAll(current.connection);
    if (current.connection !== local && !left) probe = clock.setInterval(() => void probeLocal(trust), LOCAL_PROBE_MS);
    return trust;
  };

  const run = async () => {
    let hostKey: Uint8Array | null = await open();
    const { line, connection } = current!;
    let address: Route | null | undefined;
    line.onRoute = (told) => {
      // Null means not now, and keeps the address. False means that a person took this way away.
      address = told === false ? null : (readRoute(told) ?? undefined);
      // A pairing counts only once the host stored it.
      if ((hostKey === null || typeof trust !== "string") && address !== undefined) options.onRoute(address);
    };
    waiting.forEach(post);
    waiting = [];
    for (;;) {
      const frame = line.open(await connection.next());
      if (left) return;
      if (frame === null) continue;
      clock.clearTimeout(timer);
      // The host answers a pairing only after it stored it.
      if (hostKey !== null) {
        options.onOpen(hostKey);
        if (typeof trust === "string" && address !== undefined) options.onRoute(address);
      }
      hostKey = null;
      const text = new TextDecoder("utf-8", { fatal: true }).decode(frame);
      rejectDuplicateJsonObjectKeys(text);
      onMessage.emit(JSON.parse(text));
    }
  };
  void Promise.race([run(), stopped])
    .catch(() => {})
    .finally(() => {
      clock.clearTimeout(timer);
      clock.clearInterval(probe!);
      const pen = [...connections].find((connection) => connection !== local);
      const code = current === null ? (pen?.code() ?? local.code()) : current.connection.code();
      closeAll();
      if (left) return;
      if (!goingHome) options.onClosed(code);
      onDisconnect.emit();
    });

  return {
    name: LINE_PROTOCOL,
    postMessage(message) {
      post(new TextEncoder().encode(JSON.stringify(message)));
    },
    disconnect() {
      left = true;
      stop();
    },
    onMessage,
    onDisconnect,
  };
}
