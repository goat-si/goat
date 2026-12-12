/**
 * The socket a client core module talks to the host through. The platform owns the connection, request ids and error
 * reporting; a core module only hands it frames (fire and forget). `Frame` is the narrowest frame union the module
 * sends, so a platform can adapt it to its own command API.
 */
export interface HostTransportPort<Frame> {
  readonly send: (frame: Frame) => void;
}

/**
 * Synchronous string key/value storage a client core module may persist small state in (Web: localStorage; phone: its
 * own synchronous store). `storage.ts` keeps JSON values in it; the Web outbox is its first user.
 */
export interface StoragePort {
  readonly getItem: (key: string) => string | null;
  readonly setItem: (key: string, value: string) => void;
  readonly removeItem: (key: string) => void;
}

/**
 * Ambient-free timer port for platform-neutral throttling/debouncing without DOM or Node timer globals.
 */
export interface TimerPort<Handle = unknown> {
  readonly setTimeout: (callback: () => void, ms: number) => Handle;
  readonly clearTimeout: (handle: Handle) => void;
}

/**
 * Whether the app is in front of the person: active (visible and focused), inactive (visible, not focused: a phone's
 * app switcher, an unfocused desktop window) or background (hidden, about to be suspended on a phone).
 */
export type AppLifecycleState = "active" | "inactive" | "background";

/**
 * The app's foreground/background lifecycle (Web: document visibility and window focus; phone: AppState). A core module
 * pauses polling or closes connections in the background with it. Not the socket side of a watch
 * (`WatchLifecyclePort` in watchCommands.ts).
 */
export interface LifecyclePort {
  /** The state now, read synchronously. */
  readonly current: () => AppLifecycleState;
  /** Calls `listener` on every change; returns the function that stops it. */
  readonly subscribe: (listener: (state: AppLifecycleState) => void) => () => void;
}

/** Plain-text clipboard (Web: navigator.clipboard; phone: expo-clipboard); images and rich content stay platform code. */
export interface ClipboardPort {
  /** The clipboard's text, or "" when it holds none. Rejects when the platform refuses the read. */
  readonly readText: () => Promise<string>;
  /** Rejects when the platform refuses the write (no focus, no permission). */
  readonly writeText: (text: string) => Promise<void>;
}

/** Whether the device can reach the network, as far as the platform knows. */
export type NetReachability = "online" | "offline" | "unknown";

/**
 * The network as a core module sees it: reachability, and sockets it opens without knowing the platform's socket type
 * (`Socket`: Web WebSocket, a phone's native socket), so the core stays free of DOM and React Native types.
 */
export interface NetPort<Socket = unknown> {
  readonly reachability: () => NetReachability;
  /** Calls `listener` on every reachability change; returns the function that stops it. */
  readonly subscribeReachability: (listener: (state: NetReachability) => void) => () => void;
  /** Opens a socket to `url` (ws: or wss:) with the given subprotocols. */
  readonly openSocket: (url: string, protocols?: readonly string[]) => Socket;
}

/**
 * Media a core module asks the platform to draw, decode or play, every platform object opaque: `Surface` (Web: a
 * canvas; phone: a native view handle), `Decoder` (Web: a WebCodecs VideoDecoder; phone: a native decoder) and
 * `Video` (Web: a video element; phone: expo-video's player).
 */
export interface MediaPort<Surface = unknown, Decoder = unknown, Video = unknown> {
  /** A surface of `width` x `height` device pixels for live frames. */
  readonly createSurface: (width: number, height: number) => Surface;
  readonly releaseSurface: (surface: Surface) => void;
  /** A decoder for an encoded stream (`codec` as in "avc1.64001f"), or null when the platform cannot decode it. */
  readonly createDecoder: (codec: string) => Decoder | null;
  readonly closeDecoder: (decoder: Decoder) => void;
  /** A player for the video at `url`. */
  readonly openVideo: (url: string) => Video;
  readonly closeVideo: (video: Video) => void;
}

/**
 * Every port one platform (Web, Desktop, phone) gives the client core, in one value, so a core module takes the
 * platform as an argument instead of reaching for globals.
 */
export interface PlatformHost<
  Frame = unknown,
  TimerHandle = unknown,
  Socket = unknown,
  Surface = unknown,
  Decoder = unknown,
  Video = unknown,
> {
  readonly transport: HostTransportPort<Frame>;
  readonly storage: StoragePort;
  readonly timers: TimerPort<TimerHandle>;
  readonly lifecycle: LifecyclePort;
  readonly clipboard: ClipboardPort;
  readonly net: NetPort<Socket>;
  readonly media: MediaPort<Surface, Decoder, Video>;
}
