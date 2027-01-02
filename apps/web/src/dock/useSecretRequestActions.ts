// What a secret request card can do: check how the value would travel, save it to the vault of the machine that asked, and
// answer. A value is never logged, returned or put in an error here.
import { useRef, useState, useSyncExternalStore } from "react";
import type { MachineRef, NewVaultItemContent, SecretRequestAnswer } from "@goat2/contracts-rs";
import { threadKey, threadKeyParts } from "@goat2/client";
import {
  readSecretRequestExtras,
  readSecretRouteTrust,
  type SecretRequestExtras,
} from "@goat2/client/secret-request-extras";
import {
  believableRouteTrust,
  canonicalSecretOrigin,
  offerNamesOtherSite,
  routeNeedsReview,
  secretReceipt,
  secretRouteBadge,
  type SecretReceipt,
  type SecretRouteBadge,
  type SecretRouteState,
} from "@goat2/client/secret-request-presentation";
import type { HostClient } from "../host/client.ts";
import type { CommandBody } from "../host/wire.ts";
import { isRecord } from "../lib/records.ts";
import { readConnectedHost, useConnectedHostName } from "../secrets/connectedHost.ts";

/** What the host says it can do for a secret request. Null until its status arrives. */
interface SecretHostSupport {
  readonly intake: boolean;
  readonly vault: boolean;
  readonly remoteVault: boolean;
  /** The vault takes logins and cards. */
  readonly vaultItems: boolean;
}

const NO_SUPPORT: SecretHostSupport = { intake: false, vault: false, remoteVault: false, vaultItems: false };
const supportByClient = new WeakMap<object, SecretHostSupport | null>();

function readSupport(status: unknown): SecretHostSupport | null {
  if (!isRecord(status)) return null;
  return {
    intake: status.secretIntake === true,
    vault: status.secrets === true,
    remoteVault: status.remoteSecrets === true,
    vaultItems: status.vaultItems === true,
  };
}

function sameSupport(a: SecretHostSupport | null | undefined, b: SecretHostSupport | null): boolean {
  if (!a || !b) return a === b;
  return a.intake === b.intake && a.vault === b.vault && a.remoteVault === b.remoteVault && a.vaultItems === b.vaultItems;
}

type Subscribe = (onChange: () => void) => () => void;
const subscribers = new WeakMap<object, Subscribe>();
const noSubscribe: Subscribe = () => () => {};

function supportSubscriber(client: HostClient | null): Subscribe {
  if (!client || typeof client.watchHostStatus !== "function") return noSubscribe;
  let subscribe = subscribers.get(client);
  if (!subscribe) {
    subscribe = (onChange) =>
      client.watchHostStatus((status, event) => {
        // A host that refuses the feed is an older one. If it supported the check before, the card still locks.
        const next = event === "error" ? NO_SUPPORT : readSupport(status);
        // Keep the old object while nothing changed, so React does not render again for every status.
        if (!sameSupport(supportByClient.get(client), next)) supportByClient.set(client, next);
        onChange();
      });
    subscribers.set(client, subscribe);
  }
  return subscribe;
}

function useSecretHostSupport(client: HostClient | null): SecretHostSupport | null {
  return useSyncExternalStore(
    supportSubscriber(client),
    () =>
      client && typeof client.watchHostStatus === "function" ? (supportByClient.get(client) ?? null) : NO_SUPPORT,
    () => null,
  );
}

interface SettlingStore {
  readonly subscribe: (onChange: () => void) => () => void;
  readonly getSnapshot: () => boolean;
  readonly start: () => void;
}

function createSettlingStore(durationMs: number): SettlingStore {
  let active = false;
  let timer: ReturnType<typeof setTimeout> | null = null;
  const listeners = new Set<() => void>();
  const clear = () => {
    if (timer !== null) {
      clearTimeout(timer);
      timer = null;
    }
  };
  const notify = () => {
    for (const listener of listeners) listener();
  };
  return {
    subscribe(onChange) {
      listeners.add(onChange);
      return () => {
        listeners.delete(onChange);
        if (listeners.size === 0) {
          clear();
          active = false;
        }
      };
    },
    getSnapshot: () => active,
    start() {
      clear();
      active = true;
      notify();
      timer = setTimeout(() => {
        timer = null;
        if (!active) return;
        active = false;
        notify();
      }, durationMs);
    },
  };
}

const SEEN_KEY = "goat2.secretIntakeSeen";
/** The host this page talks to. The page's own storage already belongs to one host. */
const CONNECTED_HOST = "connected";

/** Holds the same ids for this connection, in case storage is blocked. */
const seenByClient = new WeakMap<HostClient, Set<string>>();

function readSeen(client: HostClient | null): ReadonlySet<string> {
  const seen = new Set(client ? seenByClient.get(client) : undefined);
  try {
    const parsed: unknown = JSON.parse(window.localStorage.getItem(SEEN_KEY) ?? "[]");
    if (Array.isArray(parsed)) for (const id of parsed) if (typeof id === "string") seen.add(id);
  } catch {
    // Blocked or damaged storage: what this connection saw still counts.
  }
  return seen;
}

/** Remembers that a machine supported the connection check, so losing it later locks the input. Ids only. */
function rememberSupport(client: HostClient, id: string): void {
  const seen = new Set(readSeen(client));
  if (seenByClient.get(client)?.has(id)) return;
  seen.add(id);
  seenByClient.set(client, seen);
  try {
    window.localStorage.setItem(SEEN_KEY, JSON.stringify([...seen]));
  } catch {
    // Without storage the memory lasts as long as this connection.
  }
}

function supportedBefore(client: HostClient | null, machine: MachineRef | undefined): boolean {
  const seen = readSeen(client);
  return seen.has(CONNECTED_HOST) || (machine !== undefined && seen.has(machine.nodeId));
}

/** Saved items that this device may pick from. The host sends them only here, because agents can read the request. */
export type OfferedVaultItems = Pick<SecretRequestExtras, "vaultChoices" | "vaultSkip">;

interface IntakeAnswer {
  readonly route: SecretRouteState;
  readonly items: OfferedVaultItems | null;
}

/** Asks how a value would travel, and which saved items fit. Nothing in the reply is trusted before it is read. */
async function openSecretIntake(client: HostClient, target: SecretRequestTarget): Promise<IntakeAnswer> {
  const failed: IntakeAnswer = { route: { type: "failed" }, items: null };
  try {
    const result = await client.command({
      type: "open_secret_intake",
      threadId: target.threadId,
      requestId: target.requestId,
      ...(target.machine ? { machine: target.machine } : {}),
    } as unknown as CommandBody);
    const reply: unknown = result.ok ? result.value : null;
    if (!isRecord(reply)) return failed;
    const intake = reply.secretIntake;
    const trust = isRecord(intake) ? readSecretRouteTrust(intake.routeTrust, target.machine?.name ?? "") : null;
    if (trust === null) return failed;
    if (target.machine) rememberSupport(client, target.machine.nodeId);
    if (isRecord(intake) && offerNamesOtherSite(intake.offer, target.siteOrigin)) {
      return { route: { type: "failed", originConflict: true }, items: null };
    }
    const viewer = { forwarded: target.machine !== undefined, hostOnThisDevice: readConnectedHost().onThisDevice };
    const { vaultChoices, vaultSkip } = readSecretRequestExtras(intake);
    return {
      route: { type: "reported", trust: believableRouteTrust(trust, viewer) },
      items: { vaultChoices, vaultSkip },
    };
  } catch {
    return failed;
  }
}

/** One connection check per request, shared by every card that shows it. It runs when the first card appears. */
interface RouteCheck {
  readonly subscribe: Subscribe;
  readonly read: () => SecretRouteState | null;
  readonly readItems: () => OfferedVaultItems | null;
  readonly run: () => Promise<SecretRouteState>;
}

const routeChecks = new WeakMap<HostClient, Map<string, RouteCheck>>();
const readNothing = () => null;

function routeCheckFor(client: HostClient, target: SecretRequestTarget): RouteCheck {
  let checks = routeChecks.get(client);
  if (!checks) {
    checks = new Map();
    routeChecks.set(client, checks);
  }
  const key = targetKey(target);
  const known = checks.get(key);
  if (known) return known;
  const listeners = new Set<() => void>();
  let route: SecretRouteState | null = null;
  let items: OfferedVaultItems | null = null;
  let latest = 0;
  const run = async () => {
    latest += 1;
    const turn = latest;
    const answer = await openSecretIntake(client, target);
    // An earlier question can be answered late. Only the newest answer is shown.
    if (turn === latest) {
      route = answer.route;
      items = answer.items;
      for (const listener of listeners) listener();
    }
    return answer.route;
  };
  const check: RouteCheck = {
    run,
    read: () => route,
    readItems: () => items,
    subscribe: (listener) => {
      listeners.add(listener);
      if (listeners.size === 1) {
        rememberSupport(client, CONNECTED_HOST);
        void run();
      }
      return () => {
        listeners.delete(listener);
        if (listeners.size > 0) return;
        // The next card asks again, also after a lost connection.
        latest += 1;
        route = null;
        items = null;
      };
    },
  };
  checks.set(key, check);
  return check;
}

function targetKey(target: SecretRequestTarget): string {
  return [target.threadId, target.requestId, target.machine?.nodeId ?? "", target.siteOrigin ?? ""].join("\u0000");
}

export interface SecretRequestTarget {
  readonly threadId: string;
  readonly requestId: string;
  readonly machine?: MachineRef | undefined;
  /** The site on the card. A sealed offer for another site locks it. */
  readonly siteOrigin?: string | undefined;
}

export interface SecretVaultSave {
  readonly name: string;
  readonly description: string;
}

export type SecretSendError =
  | "busy"
  | "route_locked"
  | "route_changed"
  | "route_changed_after_save"
  | "name_taken"
  | "save_failed"
  | "vault_locked"
  | "login_taken"
  | "details_refused"
  | "save_not_allowed"
  | "decline_failed"
  | "answer_failed"
  | "answer_failed_after_save";

export type SecretSendResult =
  | { readonly ok: true; readonly receipt: SecretReceipt }
  | { readonly ok: false; readonly error: SecretSendError };

interface SendContext {
  readonly client: HostClient | null;
  readonly target: SecretRequestTarget;
  readonly origin: string | null;
  readonly delivery: string | undefined;
  readonly answer: (answer: SecretRequestAnswer) => Promise<void>;
  /** The route the person was looking at when they pressed the button. */
  readonly seen: SecretRouteState;
  readonly inputLocked: boolean;
  readonly recheck: (() => Promise<SecretRouteState>) | null;
  readonly saved: { current: { readonly name: string; readonly value: string } | null };
}

/** The saved site: a bare host means https on its usual port, anything else keeps the whole origin. */
function vaultDomain(origin: string | null): string | undefined {
  if (origin === null) return undefined;
  const url = new URL(origin);
  return url.protocol === "https:" && url.port === "" ? url.hostname : origin;
}

/** SIGN_IN_SECRET_MIN_LENGTH of the host. */
const SHORTEST_PASSWORD = 4;

const SAVE_ERRORS: Readonly<Partial<Record<string, SecretSendError>>> = {
  vault_locked: "vault_locked",
  invalid_request: "details_refused",
  not_allowed: "save_not_allowed",
  not_authorized: "save_not_allowed",
};

/** What the vault keeps of a typed login or card. It has no place for a security code. */
function vaultItemContent(answer: SecretRequestAnswer): NewVaultItemContent | null {
  if (answer.type === "save_login") {
    const { username, password, authenticatorSetupKey } = answer;
    return { type: "login", username, password, ...(authenticatorSetupKey ? { authenticatorSetupKey } : {}) };
  }
  if (answer.type === "save_card") {
    const { number, expiryMonth, expiryYear, name } = answer;
    return { type: "payment_card", number, expiryMonth, expiryYear, name };
  }
  return null;
}

async function saveToVault(context: SendContext, save: SecretVaultSave, answer: SecretRequestAnswer): Promise<SecretSendError | null> {
  const { client, target, saved } = context;
  const content = vaultItemContent(answer);
  const value = answer.type === "save" ? answer.secret : JSON.stringify(content);
  // The vault copy exists already when only the answer failed last time.
  if (saved.current?.name === save.name && saved.current.value === value) return null;
  if (!client) return "save_failed";
  const domain = vaultDomain(context.origin);
  if (content) {
    // The command cannot name another machine, so it would save on this one.
    if (target.machine) return "save_failed";
    // The request refuses a shorter password, and then the vault would keep it.
    if (content.type === "login" && content.password.length < SHORTEST_PASSWORD) return "details_refused";
    const result = await client.command({
      type: "create_vault_item",
      item: { name: save.name, description: save.description, content, ...(domain ? { domain } : {}) },
    });
    if (!result.ok) {
      const reason = result.error?.reason;
      // The vault tells logins of a site apart by the user name, so another name for the item does not help.
      if (reason === "already_exists") return content.type === "login" && domain ? "login_taken" : "name_taken";
      return SAVE_ERRORS[reason ?? ""] ?? "save_failed";
    }
    saved.current = { name: save.name, value };
    return null;
  }
  const [{ createHostSecretsStore }, { machineScopedClient }] = await Promise.all([
    import("../settings/secrets/hostAdapter.ts"),
    import("../host/machineScopedClient.ts"),
  ]);
  const scoped = target.machine ? machineScopedClient(client, target.machine, new Set(["create_secret"])) : client;
  const result = await createHostSecretsStore(scoped).createSecret({
    name: save.name,
    scope: "global",
    description: save.description,
    value,
    ...(domain ? { domain } : {}),
  });
  if (!result.ok) return result.code === "already_exists" ? "name_taken" : "save_failed";
  saved.current = { name: save.name, value };
  return null;
}

async function sendSecret(
  context: SendContext,
  answer: SecretRequestAnswer,
  options: { readonly save?: SecretVaultSave | undefined; readonly vaultItemName?: string | undefined },
): Promise<SecretSendResult> {
  if (answer.type === "decline") {
    try {
      await context.answer(answer);
      return { ok: true, receipt: secretReceipt({ outcome: "declined" }) };
    } catch {
      return { ok: false, error: "decline_failed" };
    }
  }
  if (context.inputLocked) return { ok: false, error: "route_locked" };
  let route = context.seen;
  // Asks the host again. The value goes out only over the route the person was looking at.
  const routeHolds = async () => {
    if (!context.recheck) return true;
    route = await context.recheck();
    return !routeNeedsReview(context.seen, route) && !secretRouteBadge(route).inputLocked;
  };
  if (!(await routeHolds())) return { ok: false, error: "route_changed" };
  const save = answer.type === "save" || vaultItemContent(answer) ? options.save : undefined;
  if (save) {
    const failed = await saveToVault(context, save, answer).catch(() => "save_failed" as const);
    if (failed) return { ok: false, error: failed };
    // Saving takes time, and the connection can change meanwhile.
    if (!(await routeHolds())) return { ok: false, error: "route_changed_after_save" };
  }
  try {
    await context.answer(answer);
  } catch {
    return { ok: false, error: save ? "answer_failed_after_save" : "answer_failed" };
  }
  context.saved.current = null;
  return {
    ok: true,
    receipt: secretReceipt({
      outcome: "answered",
      delivery: context.delivery,
      confirmedRoute: route.type === "reported" && secretRouteBadge(route).tone === "neutral",
      ...(context.origin ? { origin: context.origin } : {}),
      ...(save ? { savedToVault: true } : {}),
      ...(options.vaultItemName ? { vaultItemName: options.vaultItemName } : {}),
      ...(route.type === "reported" && route.trust.fileTtlSeconds !== undefined
        ? { fileTtlSeconds: route.trust.fileTtlSeconds }
        : {}),
    }),
  };
}

export interface SecretRequestActions {
  readonly route: SecretRouteState;
  readonly badge: SecretRouteBadge;
  /** True when nothing may be typed or sent yet. */
  readonly inputLocked: boolean;
  /** The connection got weaker after the person looked at it. The next press sends over the one shown now. */
  readonly routeChanged: boolean;
  /** Just after such a change nothing can be sent, so the second half of a double press cannot accept it. */
  readonly settling: boolean;
  readonly machine: MachineRef | undefined;
  /** The host this page talks to, when it is on another device. The host cannot choose this name. */
  readonly connectedHost: string | null;
  /** The request and the sealed offer name different sites. */
  readonly originConflict: boolean;
  /** The vault of the machine that asked can take a new value. */
  readonly canSave: boolean;
  /** It can also take a login or a card. */
  readonly canSaveItems: boolean;
  /** Saved items for this request. Null while the host has not said. */
  readonly vaultItems: OfferedVaultItems | null;
  readonly trustHub: () => void;
  /** Present when the check failed and can be tried again. */
  readonly retryRoute: (() => void) | null;
  readonly send: (
    answer: SecretRequestAnswer,
    options?: { readonly save?: SecretVaultSave | undefined; readonly vaultItemName?: string | undefined },
  ) => Promise<SecretSendResult>;
}

/** Long enough to end a double press, and to notice the message that the connection changed. */
export const ROUTE_CHANGE_PAUSE_MS = 1000;

export function useSecretRequestActions(input: {
  readonly client: HostClient | null;
  readonly threadId: string;
  readonly requestId: string;
  readonly machine?: MachineRef | undefined;
  readonly siteOrigin?: string | undefined;
  readonly originConflict: boolean;
  readonly delivery?: string | undefined;
  /** The card waits for an answer here. A finished or read-only card asks the host nothing. */
  readonly active: boolean;
  readonly answer: (answer: SecretRequestAnswer, target: SecretRequestTarget) => Promise<void>;
}): SecretRequestActions {
  const { client, requestId, active } = input;
  const threadId = threadKeyParts(input.threadId)?.threadId ?? input.threadId;
  // The timeline knows only the thread, so its machine is read from the host's cards.
  const cardMachine = useSyncExternalStore(
    client && typeof client.subscribe === "function" ? client.subscribe : noSubscribe,
    () =>
      client && typeof client.getSnapshot === "function"
        ? client.getSnapshot().state.cards[input.threadId]?.machine
        : undefined,
    () => undefined,
  );
  const machine = input.machine ?? cardMachine;
  const support = useSecretHostSupport(client);
  const connectedHost = useConnectedHostName();
  const target: SecretRequestTarget = { threadId, requestId, machine, siteOrigin: input.siteOrigin };
  const checkKey = targetKey(target);
  const check = client && support?.intake === true && active ? routeCheckFor(client, target) : null;
  const reported = useSyncExternalStore(check?.subscribe ?? noSubscribe, check?.read ?? readNothing, readNothing);
  const vaultItems = useSyncExternalStore(check?.subscribe ?? noSubscribe, check?.readItems ?? readNothing, readNothing);
  const [trustedKey, setTrustedKey] = useState<string | null>(null);
  const [changedKey, setChangedKey] = useState<string | null>(null);
  const [settlingStore] = useState(() => createSettlingStore(ROUTE_CHANGE_PAUSE_MS));
  const settling = useSyncExternalStore(settlingStore.subscribe, settlingStore.getSnapshot, () => false);
  const saved = useRef<{ readonly name: string; readonly value: string } | null>(null);
  const inFlight = useRef(false);

  const route: SecretRouteState = input.originConflict
    ? { type: "failed", originConflict: true }
    : support === null
      ? { type: "checking" }
      : support.intake
        ? (reported ?? { type: "checking" })
        : { type: "unsupported", forwarded: machine !== undefined, supportedBefore: supportedBefore(client, machine) };
  const originConflict = route.type === "failed" && route.originConflict === true;
  const badge = secretRouteBadge(route);
  const inputLocked = badge.inputLocked && !(badge.canUnlock === true && trustedKey === checkKey);

  const send: SecretRequestActions["send"] = async (answer, options = {}) => {
    if (inFlight.current || (settling && answer.type !== "decline")) return { ok: false, error: "busy" };
    inFlight.current = true;
    const result = await sendSecret(
      {
        client,
        target,
        origin: canonicalSecretOrigin(input.siteOrigin),
        delivery: input.delivery,
        answer: (body) => input.answer(body, target),
        seen: route,
        inputLocked,
        recheck: check?.run ?? null,
        saved,
      },
      answer,
      options,
    );
    inFlight.current = false;
    const changed = !result.ok && (result.error === "route_changed" || result.error === "route_changed_after_save");
    setChangedKey(changed ? checkKey : null);
    if (changed) {
      settlingStore.start();
    }
    return result;
  };

  return {
    route,
    badge,
    inputLocked,
    routeChanged: changedKey === checkKey,
    settling,
    machine,
    connectedHost,
    originConflict,
    canSave: support !== null && support.vault && (machine === undefined || support.remoteVault),
    canSaveItems: support !== null && support.vaultItems && machine === undefined,
    vaultItems,
    trustHub: () => setTrustedKey(checkKey),
    retryRoute: check && !originConflict && route.type === "failed" ? () => void check.run() : null,
    send,
  };
}
