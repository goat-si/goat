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

