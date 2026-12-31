// The pairing of this browser profile for the encrypted WebSocket, and the port it gives NativePortManager. Off until a
// person types a code from GOAT; then it replaces Native Messaging until the person forgets the pairing.
import { generateX25519, x25519PublicKey } from "@goat2/pen-protocol/client/crypto";
import { base64UrlDecode, base64UrlEncode, type KeyValueStorage } from "./auth.ts";
import { isRecord } from "./protocol.ts";
import { connectWsPort, LOCAL_HOST, type WsPortOptions } from "./wsPort.ts";

export const STORAGE_KEY_WS = "goatBridge.ws";
/** The host's alphabet: no I, O, 0 or 1. */
const CODE = /^[A-HJ-NP-Z2-9]{6}$/;
const FAILED = "That did not work. Get a new code in GOAT and pair again.";
const FAILURES: Readonly<Record<number, string>> = {
  1006: "GOAT did not answer on this computer. Turn on the browser connection in GOAT.",
  4401: "GOAT does not accept this browser profile. Pair again with a new code.",
  4403: "This code is no longer valid. Get a new one in GOAT.",
  4410: "The browser connection was turned off, or this browser was removed, in GOAT.",
  4426: "Update GOAT and this extension to the same version.",
  4429: "GOAT is busy. Wait a minute and try again.",
  4503: "GOAT is still starting. The browser connects by itself.",
};
/** Where a pairing needs another answer than a connection. */
const PAIRING_FAILURES: typeof FAILURES = {
  4401: "GOAT could not add this browser. Remove one you do not use in GOAT, then pair again.",
  4503: FAILED,
};

interface Saved {
  /** This profile's private key. It stays over every pairing, so the host replaces its entry. */
  readonly browserKey: string;
  /** Set once a host accepted the pairing. */
  readonly hostKey?: string;
}

export interface WsCarrierDeps {
  readonly storage: KeyValueStorage;
  readonly getExtensionId: () => string;
  /** Drops the current port and asks for a new one at once. */
  readonly reconnect: () => Promise<void>;
  readonly createSocket?: WsPortOptions["createSocket"];
}

interface Attempt {
  readonly code: string;
  /** The pairing worked or failed. */
  readonly end: () => void;
}

const random = (length: number) => crypto.getRandomValues(new Uint8Array(length));

function readSaved(value: unknown): Saved | null {
  if (!isRecord(value)) return null;
  const { browserKey, hostKey } = value;
  const isKey = (key: unknown) => typeof key === "string" && /^[A-Za-z0-9_-]{43}$/.test(key);
  if (!isKey(browserKey)) return null;
  return { browserKey: browserKey as string, ...(isKey(hostKey) ? { hostKey: hostKey as string } : {}) };
}

export class WsCarrier {
  readonly #deps: WsCarrierDeps;
  #saved: Saved | null = null;
  /** Waits for its port. */
  #next: Attempt | null = null;
  /** Has its port, and no answer yet. */
  #running: Attempt | null = null;
  /** Why the last pairing or connection failed. */
  failure: string | null = null;

  constructor(deps: WsCarrierDeps) {
    this.#deps = deps;
  }

  async load(): Promise<void> {
    this.#saved = readSaved((await this.#deps.storage.get([STORAGE_KEY_WS]))[STORAGE_KEY_WS]);
  }

  isPaired(): boolean {
    return this.#saved?.hostKey !== undefined;
  }

  /** The port for the next connection, or null when this profile uses Native Messaging. */
  connect(): chrome.runtime.Port | null {
    this.#stop(FAILED);
    const attempt = (this.#running = this.#next);
    this.#next = null;
    const saved = this.#saved;
    const trust = attempt?.code ?? (saved?.hostKey === undefined ? null : base64UrlDecode(saved.hostKey));
    if (saved === null || trust === null) return null;
    const privateKey = base64UrlDecode(saved.browserKey);
    const { createSocket } = this.#deps;
    return connectWsPort({
      ...LOCAL_HOST,
      extensionId: this.#deps.getExtensionId(),
      browserKey: { privateKey, publicKey: x25519PublicKey(privateKey) },
      random,
      trust,
      onOpen: (hostKey) => {
        this.failure = null;
        // One that was stopped meanwhile stores nothing.
        if (attempt === null || this.#running !== attempt) return;
        this.#running = null;
        void this.#save({ ...saved, hostKey: base64UrlEncode(hostKey) })
          .catch(() => (this.failure = "The pairing works for now but could not be saved. Pair again if it stops."))
          .finally(attempt.end);
      },
      onClosed: (code) => {
        if (attempt !== null && this.#running === attempt) this.#stop(PAIRING_FAILURES[code] ?? FAILURES[code] ?? FAILED);
        else this.failure = FAILURES[code] ?? null;
      },
      ...(createSocket === undefined ? {} : { createSocket }),
    });
  }

  /** Pairs with the GOAT that shows `typed`, and ends with `failure` set or null. An earlier pairing stays until then. */
  async pair(typed: string): Promise<void> {
    const code = typed.replace(/[\s-]/g, "").toUpperCase();
    if (!CODE.test(code)) {
      this.failure = "A code has six letters and numbers.";
      return;
    }
    // Saved before the host learns the key: it must be the same one after a failure.
    if (this.#saved === null) await this.#save({ browserKey: base64UrlEncode(generateX25519(random).privateKey) });
    this.#stop(FAILED);
    this.failure = null;
    const ended = new Promise<void>((end) => {
      this.#next = { code, end };
    });
    await this.#deps.reconnect();
    return ended;
  }

  /** Back to Native Messaging. The key stays, so a later pairing takes the same place in GOAT. */
  async forget(): Promise<void> {
    this.#next?.end();
    this.#next = null;
    this.#stop(null);
    if (this.#saved === null) return;
    const saved = this.#save({ browserKey: this.#saved.browserKey });
    this.failure = null;
    await this.#deps.reconnect();
    await saved;
  }

  #stop(failure: string | null): void {
    if (this.#running === null) return;
    this.failure = failure;
    this.#running.end();
    this.#running = null;
  }

  /** At once for this worker. Storage keeps the order of its writes. */
  #save(saved: Saved): Promise<void> {
    this.#saved = saved;
    return this.#deps.storage.set({ [STORAGE_KEY_WS]: saved });
  }
}
