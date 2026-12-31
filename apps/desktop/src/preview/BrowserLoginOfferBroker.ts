// Offers to save a login after a person signs in to a page of the built-in browser. The password stays here, in Electron
// main: the app window gets the site and the user name. Every buffer is zeroed when its login is saved, refused or expires.
// Strings that JavaScript and IPC make on the way cannot be wiped.
import { randomUUID } from "node:crypto";
import {
  LOGIN_CAPTURE_CHANNEL,
  LOGIN_CONTROL_CHANNEL,
  LOGIN_STATE_CHANNEL,
  type LoginControl,
} from "./guestLoginCapture.ts";
import { isOneTimeCodeField, loginFieldOf, mayHoldLogin } from "./loginFieldRules.ts";
import type {
  DesktopPreviewLoginOffer,
  DesktopPreviewLoginOfferEvent,
  DesktopPreviewLoginOfferOutcome,
  DesktopPreviewLoginOfferResponse,
  DesktopPreviewLoginOfferResult,
  DesktopPreviewLoginUnlockResult,
} from "./previewContracts.ts";

export interface VaultLogin {
  readonly origin: string;
  readonly username: string;
  /** A copy the broker zeroes when the call settles. */
  readonly password: Buffer;
}

/** The host's Vault. Every call ends by itself after a while, and one that throws counts as failed. */
export interface VaultLoginWriter {
  available(): boolean;
  onAvailabilityChange(listener: () => void): () => void;
  /** Asked once for each sign-in. It is rate limited, so it may throw. */
  check(login: VaultLogin): Promise<"new" | "changed" | "same" | "locked">;
  /** Answers exists and changes nothing when the site and user name have another password and replace is false. */
  save(login: VaultLogin, replace: boolean): Promise<"created" | "updated" | "unchanged" | "exists" | "locked">;
  /** Whether the Vault is open afterwards. */
  unlock(): Promise<boolean>;
}

export interface LoginOfferPorts {
  /** null while the host has no command that saves a login: no page is armed then. */
  readonly writer: VaultLoginWriter | null;
  readonly isAgentControlled: (webContentsId: number) => boolean;
  /** An agent acts in the page right now. */
  readonly isAgentActive: (webContentsId: number) => boolean;
  readonly emit: (event: DesktopPreviewLoginOfferEvent) => void;
  readonly log: (line: string) => void;
  readonly setTimeout: (callback: () => void, delayMs: number) => unknown;
  readonly clearTimeout: (handle: unknown) => void;
}

const FIRST_PROBE_MS = 1_000;
const SETTLED_PROBE_MS = 300;
/** A refused sign-in may land on a page that draws its form a moment later. */
const CONFIRM_MS = 2_000;
const MAX_PROBE_MS = 8_000;
const VERIFY_TTL_MS = 60_000;
const OFFER_TTL_MS = 5 * 60_000;
const MAX_USERNAME_BYTES = 1_024;
const MAX_PASSWORD_BYTES = 4_096;
const MAX_FIELDS = 100;
const MAX_DISMISSED = 200;
/** Chromium: another navigation took over. */
const ABORTED = -3;

const CONTROL_OR_BIDI = /[\p{Cc}\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/gu;

const cleanUsername = (name: string): string => name.replace(CONTROL_OR_BIDI, "").trim();
const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);
const bytesOf = (value: unknown): Uint8Array => (value instanceof Uint8Array ? value : new Uint8Array());
/** A buffer of its own: Buffer.from would share Node's pool with unrelated data. */
const copyOf = (bytes: Uint8Array): Buffer => {
  const copy = Buffer.alloc(bytes.length);
  copy.set(bytes);
  return copy;
};

interface HeldLogin {
  readonly offer: Omit<DesktopPreviewLoginOffer, "username" | "update" | "state">;
  readonly password: Buffer;
  username: string;
  /** The user name the Vault has another password for. */
  updateFor: string | null;
  /** The user name the person agreed to replace the password of. */
  consentFor: string | null;
  /** The earlier step it took its user name from. */
  readonly earlier: Guest["earlier"];
  state: "verifying" | "checking" | DesktopPreviewLoginOffer["state"];
  expiry: unknown;
}

interface Guest {
  readonly contents: Electron.WebContents;
  /** The current document's token, then the one before it. */
  tokens: ReadonlyArray<{ readonly token: string; readonly origin: string }>;
  agentTouched: boolean;
  held: HeldLogin | null;
  /** Waits for a one-time code after the password. */
  secondStep: boolean;
  /** The page looked signed in at the last probe. One more has to agree. */
  looksDone: boolean;
  /** The user name of an earlier step of the same sign-in. */
  earlier: { readonly origin: string; readonly username: string; readonly expiry: unknown } | null;
  request: number;
  probe: unknown;
  probeDelay: number;
}

const publicOffer = (held: HeldLogin): DesktopPreviewLoginOffer | null =>
  held.state === "verifying" || held.state === "checking"
    ? null
    : { ...held.offer, username: held.username, update: held.updateFor === held.username, state: held.state };
/** The writer reads its own copy, so a page that closes meanwhile can wipe the held one. */
const withLogin = async <A>(held: HeldLogin, call: (login: VaultLogin) => Promise<A>): Promise<A> => {
  const password = copyOf(held.password);
  try {
    return await call({ origin: held.offer.origin, username: held.username, password });
  } finally {
    password.fill(0);
  }
};

/** One per app. Holds at most one login for each page. */
export class BrowserLoginOfferBroker {
  readonly #ports: LoginOfferPorts;
  readonly #writer: VaultLoginWriter | null;
  readonly #guests = new Map<number, Guest>();
  readonly #dismissed = new Set<string>();
  readonly #offAvailability: (() => void) | undefined;
  #lastRequest = 0;

  constructor(ports: LoginOfferPorts) {
    this.#ports = ports;
    this.#writer = ports.writer;
    this.#offAvailability = ports.writer?.onAvailabilityChange(() => {
      for (const guest of this.#guests.values()) {
        if (!ports.writer?.available()) this.#release(guest);
        this.#arm(guest);
      }
    });
  }

  /** Safe to call again for a guest that is attached. A private session never gets an offer. */
  attachGuest(contents: Electron.WebContents): void {
    const { id } = contents;
    if (!this.#writer || this.#guests.has(id) || contents.isDestroyed() || !contents.session.isPersistent()) return;
    const guest: Guest = {
      contents, tokens: [], agentTouched: false, held: null, secondStep: false, looksDone: false, earlier: null, request: 0, probe: undefined, probeDelay: FIRST_PROBE_MS,
    };
    // The second look keeps its distance to the first.
    const settled = () => { if (guest.held?.state === "verifying" && !guest.looksDone) this.#probeAfter(guest, SETTLED_PROBE_MS); };
    this.#guests.set(id, guest);
    contents.ipc.on(LOGIN_CAPTURE_CHANNEL, (event, raw: unknown) => this.#onCapture(guest, event, raw));
    contents.ipc.on(LOGIN_STATE_CHANNEL, (event, raw: unknown) => this.#onState(guest, event, raw));
    contents.on("dom-ready", () => this.#arm(guest));
    contents.on("did-navigate", (_event, url, status) => {
      guest.looksDone = false;
      if (guest.agentTouched) guest.tokens = [];
      guest.agentTouched = false;
      if (guest.held?.state !== "verifying") return;
      const left = guest.secondStep && URL.parse(url)?.origin !== guest.held.offer.origin;
      if (status >= 400 || left) this.#drop(guest, "discarded");
      else this.#stopProbes(guest);
    });
    contents.on("did-fail-load", (_event, code, _description, _url, isMainFrame) => {
      if (isMainFrame && code !== ABORTED && guest.held?.state === "verifying") this.#drop(guest, "discarded");
    });
    contents.on("did-navigate-in-page", settled);
    contents.on("did-stop-loading", settled);
    contents.on("render-process-gone", () => this.#release(guest));
    contents.once("destroyed", () => { this.#release(guest); this.#guests.delete(id); });
    this.#arm(guest);
  }

  /** An agent acted in the page: nothing typed in this document is offered. */
  noteAgent(webContentsId: number): void {
    const guest = this.#guests.get(webContentsId);
    if (!guest) return;
    guest.agentTouched = true;
    if (guest.held?.state === "verifying") this.#drop(guest, "discarded");
  }

  list(): DesktopPreviewLoginOffer[] {
    return [...this.#guests.values()].flatMap(({ held }) => (held ? (publicOffer(held) ?? []) : []));
  }

  async respond(offerId: string, response: DesktopPreviewLoginOfferResponse): Promise<DesktopPreviewLoginOfferResult> {
    const guest = [...this.#guests.values()].find(({ held }) => held?.offer.offerId === offerId && publicOffer(held));
    const held = guest?.held;
    if (!guest || !held || !this.#writer) return "gone";
    if (held.state === "saving") return "busy";
    if (response.action === "dismiss") {
      if (this.#dismissed.size >= MAX_DISMISSED) this.#dismissed.clear();
      this.#dismissed.add(held.offer.origin + " " + held.username);
      this.#drop(guest, "dismissed");
      return "dismissed";
    }
    held.username = cleanUsername(response.username);
    held.consentFor = response.updateShownFor === held.username && held.updateFor === held.username ? held.username : null;
    this.#show(guest, held, "saving");
    try {
      return await this.#commit(guest, held, this.#writer, held.consentFor !== null);
    } catch {
      this.#fail(held, "save_failed");
      this.#show(guest, held, "failed");
      return "failed";
    }
  }

  /** Opens the Vault once the person confirmed, then saves the logins that wait for it. */
  async unlock(confirm: () => Promise<boolean>): Promise<DesktopPreviewLoginUnlockResult> {
    if (!this.#writer) return "locked";
    if (!(await confirm())) return "cancelled";
    if (!(await this.#writer.unlock().catch(() => false))) return "locked";
    const waiting = [...this.#guests.values()].flatMap(({ held }) => (held?.state === "locked" ? [held] : []));
    for (const { offer, username, consentFor } of waiting) await this.respond(offer.offerId, { action: "save", username, updateShownFor: consentFor });
    return "unlocked";
  }

  /** Lends the password of an open offer for a copy the person asked for. */
  async lendPassword(offerId: string, use: (password: Buffer) => Promise<boolean>): Promise<boolean> {
    const held = [...this.#guests.values()].find((guest) => guest.held?.offer.offerId === offerId)?.held;
    return held && publicOffer(held) ? withLogin(held, ({ password }) => use(password)) : false;
  }

  dispose(): void {
    this.#offAvailability?.();
    for (const guest of this.#guests.values()) this.#release(guest);
  }

  #fail(held: HeldLogin, errorCode: string): void {
    this.#ports.log(`login offer offerId=${held.offer.offerId} canonicalOrigin=${held.offer.origin} errorCode=${errorCode}`);
  }

  #send(guest: Guest, control: LoginControl): void {
    try {
      if (!guest.contents.isDestroyed()) guest.contents.send(LOGIN_CONTROL_CHANNEL, control);
    } catch { /* The page is going away, and its next document is armed on dom-ready. */ }
  }

  #arm(guest: Guest): void {
    if (guest.contents.isDestroyed()) return;
    if (this.#ports.isAgentActive(guest.contents.id)) guest.agentTouched = true;
    const url = URL.parse(guest.contents.getURL());
    if (this.#writer?.available() !== true || url?.protocol !== "https:") return this.#send(guest, { type: "disarm" });
    const token = randomUUID();
    guest.tokens = [{ token, origin: url.origin }, ...guest.tokens.slice(0, 1)];
    this.#send(guest, { type: "arm", token });
  }

  #forgetEarlier(guest: Guest): void {
    this.#ports.clearTimeout(guest.earlier?.expiry);
    guest.earlier = null;
  }

  #release(guest: Guest): void {
    this.#drop(guest, "discarded");
    this.#forgetEarlier(guest);
    guest.tokens = [];
  }

  #drop(guest: Guest, outcome: DesktopPreviewLoginOfferOutcome): void {
    const { held } = guest;
    if (!held) return;
    guest.held = null;
    guest.secondStep = guest.looksDone = false;
    this.#stopProbes(guest);
    this.#ports.clearTimeout(held.expiry);
    held.password.fill(0);
    if (publicOffer(held)) this.#ports.emit({ type: "settled", offerId: held.offer.offerId, outcome });
  }

  #show(guest: Guest, held: HeldLogin, state: DesktopPreviewLoginOffer["state"]): void {
    held.state = state;
    const offer = publicOffer(held);
    if (guest.held === held && offer) this.#ports.emit({ type: "offer", offer });
  }

  #expireIn(guest: Guest, held: HeldLogin, delayMs: number): void {
    this.#ports.clearTimeout(held.expiry);
    held.expiry = this.#ports.setTimeout(
      () => (held.state === "saving" ? this.#expireIn(guest, held, delayMs) : this.#drop(guest, "expired")), delayMs);
  }

  #stopProbes(guest: Guest): void {
    if (guest.probe !== undefined) this.#ports.clearTimeout(guest.probe);
    guest.probe = undefined;
    guest.request = 0;
  }

  #probeAfter(guest: Guest, delayMs: number): void {
    this.#stopProbes(guest);
    guest.probe = this.#ports.setTimeout(() => {
      guest.request = ++this.#lastRequest;
      this.#send(guest, { type: "probe", request: guest.request });
      guest.probeDelay = Math.min(guest.probeDelay * 2, MAX_PROBE_MS);
      guest.probe = this.#ports.setTimeout(() => this.#probeAfter(guest, 0), guest.probeDelay);
    }, delayMs);
  }

  #onCapture(guest: Guest, event: Electron.IpcMainEvent, raw: unknown): void {
    if (!isRecord(raw)) return;
    const username = bytesOf(raw["username"]);
    const password = bytesOf(raw["password"]);
    try {
      if (event.senderFrame === guest.contents.mainFrame && this.#writer?.available() === true) this.#accept(guest, raw, username, password);
    } finally {
      // A view arrives with its whole backing buffer.
      for (const { buffer } of [username, password]) new Uint8Array(buffer).fill(0);
    }
  }

  #accept(guest: Guest, raw: Record<string, unknown>, username: Uint8Array, password: Uint8Array): void {
    const issued = guest.tokens.find(({ token }) => token === raw["token"]);
    if (!issued || issued.origin !== raw["origin"]) return;
    guest.tokens = guest.tokens.filter((entry, index) => index === 0 || entry !== issued);
    if (guest.agentTouched || this.#ports.isAgentControlled(guest.contents.id)) return;
    if (username.length > MAX_USERNAME_BYTES || password.length > MAX_PASSWORD_BYTES) return;
    const usernameField = loginFieldOf(raw["usernameField"]);
    const typed = usernameField && mayHoldLogin(usernameField) ? cleanUsername(new TextDecoder().decode(username)) : "";
    // This step names someone else, or in a field that cannot be trusted. The name of the step before is not theirs.
    if (usernameField && typed === "") this.#forgetEarlier(guest);
    if (password.length === 0) return this.#remember(guest, issued.origin, typed);
    const passwordField = loginFieldOf(raw["passwordField"]);
    if (!passwordField || !mayHoldLogin(passwordField)) return;
    const name = typed || (guest.earlier?.origin === issued.origin ? guest.earlier.username : "");
    // The page may have dropped its code step and taken another password. Which one worked is unknown, so neither is offered.
    if (guest.secondStep) return this.#drop(guest, "discarded");
    if (guest.held?.state === "saving" || this.#dismissed.has(issued.origin + " " + name)) return;
    this.#drop(guest, "discarded");
    const held: HeldLogin = {
      offer: { offerId: randomUUID(), webContentsId: guest.contents.id, origin: issued.origin },
      password: copyOf(password), username: name, updateFor: null, consentFor: null, earlier: typed === "" ? guest.earlier : null, state: "verifying", expiry: undefined,
    };
    guest.held = held;
    guest.probeDelay = FIRST_PROBE_MS;
    this.#expireIn(guest, held, VERIFY_TTL_MS);
    this.#probeAfter(guest, FIRST_PROBE_MS);
  }

  #remember(guest: Guest, origin: string, username: string): void {
    if (username === "") return;
    this.#forgetEarlier(guest);
    guest.earlier = { origin, username, expiry: this.#ports.setTimeout(() => this.#forgetEarlier(guest), VERIFY_TTL_MS) };
  }

  #onState(guest: Guest, event: Electron.IpcMainEvent, raw: unknown): void {
    const { held } = guest;
    if (event.senderFrame !== guest.contents.mainFrame || !isRecord(raw) || held?.state !== "verifying") return;
    if (guest.request === 0 || raw["request"] !== guest.request) return;
    const lookedDone = guest.looksDone;
    guest.looksDone = false;
    if (raw["loading"] !== false || !Array.isArray(raw["fields"])) return;
    const fields = raw["fields"].slice(0, MAX_FIELDS + 1).map(loginFieldOf).filter((field) => field !== null);
    // A field main cannot read may be the password or the code.
    if (fields.length !== raw["fields"].length || fields.length > MAX_FIELDS) return;
    const passwordVisible = fields.some((field) => field.type === "password" && !isOneTimeCodeField(field));
    guest.secondStep = !passwordVisible && fields.some(isOneTimeCodeField);
    if (passwordVisible) {
      if (raw["error"] === true) this.#drop(guest, "discarded");
      return;
    }
    if (guest.secondStep || raw["error"] !== false) return;
    if (lookedDone) return void this.#offerIfNew(guest, held);
    guest.looksDone = true;
    this.#probeAfter(guest, CONFIRM_MS);
  }

  async #offerIfNew(guest: Guest, held: HeldLogin): Promise<void> {
    this.#stopProbes(guest);
    if (guest.earlier === held.earlier) this.#forgetEarlier(guest);
    held.state = "checking";
    let answer: Awaited<ReturnType<VaultLoginWriter["check"]>> | undefined;
    try {
      answer = await withLogin(held, async (login) => this.#writer?.check(login));
    } catch {
      this.#fail(held, "check_failed");
    }
    if (guest.held !== held) return;
    if (answer === "same" || guest.agentTouched) return this.#drop(guest, "discarded");
    if (answer === "changed") held.updateFor = held.username;
    this.#expireIn(guest, held, OFFER_TTL_MS);
    this.#show(guest, held, "offered");
  }

  /** Replaces a password only when the person saw update for this very user name. The Vault answers exists otherwise. */
  async #commit(guest: Guest, held: HeldLogin, vault: VaultLoginWriter, replace: boolean): Promise<DesktopPreviewLoginOfferResult> {
    const answer = await withLogin(held, (login) => vault.save(login, replace));
    if (answer !== "locked" && answer !== "exists") {
      if (guest.held === held) this.#drop(guest, answer);
      return answer;
    }
    if (guest.held !== held) return "gone";
    if (answer === "exists") held.updateFor = held.username;
    this.#expireIn(guest, held, OFFER_TTL_MS);
    this.#show(guest, held, answer === "exists" ? "offered" : "locked");
    return answer === "exists" ? "confirm-update" : "locked";
  }
}
