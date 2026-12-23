// Zone B (@goat2/client/runtime/*) builds with lib ESNext and no ambient types (runtime/tsconfig.json), so it has no DOM.
// These are the WHATWG globals that browsers, Electron, Node and the phone's Hermes runtime all provide and that Zone B,
// or the @goat2/contracts sources it imports, reads: only the members that code uses, and no URL.canParse or URL.parse,
// which Hermes lacks. scripts/lib/ratchet-client-core.ts (RUNTIME_ZONE_GLOBALS) refuses any other global name here.

interface URLSearchParams {
  append(name: string, value: string): void;
  get(name: string): string | null;
  set(name: string, value: string): void;
  toString(): string;
  [Symbol.iterator](): IterableIterator<[string, string]>;
}
declare var URLSearchParams: {
  prototype: URLSearchParams;
  new (init?: Record<string, string> | ReadonlyArray<readonly [string, string]> | string): URLSearchParams;
};

interface URL {
  hash: string;
  host: string;
  hostname: string;
  href: string;
  readonly origin: string;
  password: string;
  pathname: string;
  port: string;
  protocol: string;
  search: string;
  readonly searchParams: URLSearchParams;
  username: string;
  toString(): string;
}
declare var URL: {
  prototype: URL;
  new (url: string | URL, base?: string | URL): URL;
};

interface TextEncoder {
  encode(input?: string): Uint8Array<ArrayBuffer>;
}
declare var TextEncoder: {
  prototype: TextEncoder;
  new (): TextEncoder;
};

interface TextDecoder {
  decode(input?: ArrayBuffer | ArrayBufferView, options?: { readonly stream?: boolean }): string;
}
declare var TextDecoder: {
  prototype: TextDecoder;
  new (label?: string, options?: { readonly fatal?: boolean; readonly ignoreBOM?: boolean }): TextDecoder;
};

declare function atob(data: string): string;
declare function btoa(data: string): string;

/** A type only: Zone B reads a caller's signal and never makes one. */
interface AbortSignal {
  readonly aborted: boolean;
}

/** A type only: the desktop IPC contract names it, and Zone B has no file system or DOM to make one. */
interface File {
  readonly name: string;
}
