import type { PenPushTarget } from "./penPushTarget";

export type PenPushPlatform = "ios" | "android";
export type PenPushEnvironment = "production" | "sandbox";

/** The two push calls the registrar uses (penPairingServices.ts pushNative, on Rust). */
export interface PenPushNative {
  registerPushDevice(options: {
    noiseKey: string;
    baseUrl: string;
    accountId: string;
    deviceId: string;
    platform: PenPushPlatform;
    pushToken: string;
    environment: PenPushEnvironment;
    entitlement: string;
  }): Promise<unknown>;
  unregisterPushDevice(options: {
    noiseKey: string;
    baseUrl: string;
    accountId: string;
    deviceId: string;
    entitlement: string;
  }): Promise<void>;
}

export interface NativePushToken {
  readonly platform: PenPushPlatform;
  /** The APNs device token (hex) or FCM registration token. Never logged or stored. */
  readonly token: string;
}

export interface PenPushRegistrarDeps {
  /** Null where GoatPen is not linked (Expo Go, web, tests). */
  loadNative(): Promise<PenPushNative | null>;
  /** The phone's Noise key for a machine, read from SecureStore by its phoneKeyRef. */
  loadNoiseKey(phoneKeyRef: string): Promise<string | null>;
  /** Null without notification permission or a native token. */
  readPushToken(): Promise<NativePushToken | null>;
  deviceId(): Promise<string>;
  environment(): PenPushEnvironment;
  /** One-way digest used for the "already registered" fingerprint, so the token itself is never stored. */
  digest(text: string): Promise<string>;
  storage: { read(): Promise<string | null>; write(value: string): Promise<void> };
  /** The build's fallback target for a machine that advertises none. */
  configTarget(): PenPushTarget | null;
  warn(message: string, detail?: Record<string, unknown>): void;
}

interface EnvironmentEntry {
  readonly phoneKeyRef: string;
  readonly push?: PenPushTarget;
}

interface RegistrationRecord {
  readonly baseUrl: string;
  readonly accountId: string;
  readonly deviceId: string;
  readonly phoneKeyRef: string;
  readonly fingerprint: string;
}

interface State {
  environments: Record<string, EnvironmentEntry>;
  registrations: Record<string, RegistrationRecord>;
}

const STATE_VERSION = 1;

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function readState(raw: string | null): State {
  const empty: State = { environments: {}, registrations: {} };
  if (raw === null) return empty;
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return empty;
  }
  if (!isRecord(parsed) || parsed.v !== STATE_VERSION) return empty;
  const state = empty;
  if (isRecord(parsed.environments)) {
    for (const [id, entry] of Object.entries(parsed.environments)) {
      if (!isRecord(entry) || typeof entry.phoneKeyRef !== "string") continue;
      const push = isRecord(entry.push) && typeof entry.push.baseUrl === "string" && typeof entry.push.accountId === "string"
        ? { baseUrl: entry.push.baseUrl, accountId: entry.push.accountId }
        : undefined;
      state.environments[id] = { phoneKeyRef: entry.phoneKeyRef, ...(push ? { push } : {}) };
    }
  }
  if (isRecord(parsed.registrations)) {
    for (const [key, record] of Object.entries(parsed.registrations)) {
      if (
        isRecord(record) &&
        typeof record.baseUrl === "string" &&
        typeof record.accountId === "string" &&
        typeof record.deviceId === "string" &&
        typeof record.phoneKeyRef === "string" &&
        typeof record.fingerprint === "string"
      ) {
        state.registrations[key] = {
          baseUrl: record.baseUrl,
          accountId: record.accountId,
          deviceId: record.deviceId,
          phoneKeyRef: record.phoneKeyRef,
          fingerprint: record.fingerprint,
        };
      }
    }
  }
  return state;
}

const accountKey = (target: PenPushTarget) => `${target.baseUrl}\n${target.accountId}`;
// A phone entitlement names the account and may name the node of the phone key that signs, so it is kept per both.
const entitlementKey = (target: PenPushTarget, phoneKeyRef: string) => `${accountKey(target)}\n${phoneKeyRef}`;

/** Errors from the native call may quote the gateway's answer; only the kind of failure is logged. */
function failureDetail(error: unknown): Record<string, unknown> {
  const code = isRecord(error) && typeof error.code === "string" ? error.code : undefined;
  const message = error instanceof Error ? error.message : "";
  const status = /answered (\d{3})/.exec(message)?.[1];
  return { ...(code ? { code } : {}), ...(status ? { status: Number(status) } : {}) };
}

/**
 * Keeps this phone's native push token registered with the Pen push gateway of every paired machine that has one.
 * Registration is per push account (base URL + account id), signed with the phone's Noise key for the
 * lowest-sorted machine of that account. A fingerprint of what was last registered is persisted, so a foreground
 * resume or cold start with the same token sends nothing; a new token, a new target or a new key re-registers.
 * The machine's relay entitlement (sent as Authorization: Bearer) is held in memory only: it is never persisted and
 * is not part of the fingerprint, so a refreshed entitlement alone sends nothing, while a registration the relay
 * refused (no record is written) is retried with the newest entitlement on the next sync.
 * Every failure is logged without the token and retried on the next sync; nothing here throws to its caller.
 */
export function createPenPushRegistrar(deps: PenPushRegistrarDeps) {
  let state: State | null = null;
  let chain: Promise<void> = Promise.resolve();
  // Last relay entitlement per push account and signing key. Kept after a machine is forgotten so its removal can
  // still be authorized in this app run.
  const entitlements = new Map<string, string>();
  // Push accounts registered with this phone's current native token, as this app run saw it (the stored fingerprint
  // matched or the gateway took it). Cleared when the token cannot be read or a re-registration fails. When the relay
  // still misses the phone, the computer sends the alert to its socket again (viaPush false).
  const confirmed = new Set<string>();

  const load = async (): Promise<State> => {
    if (state === null) {
      let raw: string | null = null;
      try {
        raw = await deps.storage.read();
      } catch {
        deps.warn("Pen push registration state could not be read");
      }
      state = readState(raw);
    }
    return state;
  };
  const save = async (current: State) => {
    try {
      await deps.storage.write(JSON.stringify({ v: STATE_VERSION, ...current }));
    } catch {
      deps.warn("Pen push registration state could not be saved");
    }
  };
  const serialize = (operation: () => Promise<void>): Promise<void> => {
    const next = chain.then(operation).catch((error: unknown) => {
      deps.warn("Pen push registration failed", failureDetail(error));
    });
    chain = next;
    return next;
  };

  const desiredTargets = (current: State) => {
    const fallback = deps.configTarget();
    const desired = new Map<string, PenPushTarget & { phoneKeyRef: string }>();
    for (const environmentId of Object.keys(current.environments).sort()) {
      const entry = current.environments[environmentId]!;
      const target = entry.push ?? fallback;
      if (target === null) continue;
      const key = accountKey(target);
      // The lowest-sorted machine signs, unless it holds no entitlement and a later one of the same account does
      // (after a restart only the machines that reconnected have handed theirs over); key and entitlement stay paired.
      const chosen = desired.get(key);
      if (
        chosen === undefined ||
        (!entitlements.has(entitlementKey(chosen, chosen.phoneKeyRef)) &&
          entitlements.has(entitlementKey(target, entry.phoneKeyRef)))
      ) {
        desired.set(key, { ...target, phoneKeyRef: entry.phoneKeyRef });
      }
    }
    return desired;
  };

  const run = async (observedToken?: string) => {
    const current = await load();
    const desired = desiredTargets(current);
    const stale = Object.entries(current.registrations).filter(([key]) => !desired.has(key));
    if (stale.length === 0 && desired.size === 0) return;
    const native = await deps.loadNative();
    if (native === null) return;

    for (const [key, record] of stale) {
      const noiseKey = await deps.loadNoiseKey(record.phoneKeyRef);
      if (noiseKey === null) {
        // The removal cannot be signed now; keep the record and retry on a later sync (the key may come back with
        // a re-pair). The machine also revokes a removed phone's push devices itself.
        deps.warn("Pen push unregistration waits; the machine key is missing");
        continue;
      }
      try {
        await native.unregisterPushDevice({
          noiseKey,
          baseUrl: record.baseUrl,
          accountId: record.accountId,
          deviceId: record.deviceId,
          entitlement: entitlements.get(entitlementKey(record, record.phoneKeyRef)) ?? "",
        });
      } catch (error) {
        deps.warn("Pen push unregistration failed", failureDetail(error));
        continue;
      }
      delete current.registrations[key];
      confirmed.delete(key);
      await save(current);
    }
    if (desired.size === 0) return;

    const pushToken = observedToken
      ? { platform: (await deps.readPushToken())?.platform, token: observedToken }
      : await deps.readPushToken();
    if (!pushToken?.platform || !pushToken.token) {
      confirmed.clear();
      return;
    }
    const deviceId = await deps.deviceId();
    const environment = deps.environment();
    for (const [key, target] of desired) {
      const fingerprint = await deps.digest(
        [target.baseUrl, target.accountId, deviceId, pushToken.platform, pushToken.token, environment, target.phoneKeyRef].join("\n"),
      );
      // The same token as last registered: nothing to send, and the registration still counts (pushesTo).
      if (current.registrations[key]?.fingerprint === fingerprint) {
        confirmed.add(key);
        continue;
      }
      confirmed.delete(key);
      const noiseKey = await deps.loadNoiseKey(target.phoneKeyRef);
      if (noiseKey === null) {
        deps.warn("Pen push registration skipped; the machine key is missing");
        continue;
      }
      try {
        await native.registerPushDevice({
          noiseKey,
          baseUrl: target.baseUrl,
          accountId: target.accountId,
          deviceId,
          platform: pushToken.platform,
          pushToken: pushToken.token,
          environment,
          entitlement: entitlements.get(entitlementKey(target, target.phoneKeyRef)) ?? "",
        });
      } catch (error) {
        deps.warn("Pen push registration failed", failureDetail(error));
        continue;
      }
      current.registrations[key] = {
        baseUrl: target.baseUrl,
        accountId: target.accountId,
        deviceId,
        phoneKeyRef: target.phoneKeyRef,
        fingerprint,
      };
      confirmed.add(key);
      await save(current);
    }
  };

  return {
    /**
     * Whether the machine advertised its own push gateway and this phone is registered there with its current token,
     * so the machine's pushes should reach it. The app's fallback account does not count (a machine that advertises
     * none may send nothing), nor does a registration whose refresh failed or whose token could not be read.
     */
    async pushesTo(environmentId: string): Promise<boolean> {
      const current = await load();
      const target = current.environments[environmentId]?.push;
      if (target === undefined) return false;
      const key = accountKey(target);
      return current.registrations[key] !== undefined && confirmed.has(key);
    },
    /** A machine's push advertisement from its phone_hello (null when it has none). */
    setEnvironmentTarget(
      environmentId: string,
      input: { readonly phoneKeyRef: string; readonly push: PenPushTarget | null; readonly entitlement?: string | null },
    ): Promise<void> {
      return serialize(async () => {
        if (input.push && input.entitlement) entitlements.set(entitlementKey(input.push, input.phoneKeyRef), input.entitlement);
        const current = await load();
        const previous = current.environments[environmentId];
        const next: EnvironmentEntry = { phoneKeyRef: input.phoneKeyRef, ...(input.push ? { push: input.push } : {}) };
        if (
          previous?.phoneKeyRef !== next.phoneKeyRef ||
          previous?.push?.baseUrl !== next.push?.baseUrl ||
          previous?.push?.accountId !== next.push?.accountId
        ) {
          current.environments[environmentId] = next;
          await save(current);
        }
        await run();
      });
    },
    /** The machine was unpaired: drop it, and unregister its account if no other machine uses it. */
    forgetEnvironment(environmentId: string): Promise<void> {
      return serialize(async () => {
        const current = await load();
        if (current.environments[environmentId] === undefined) return;
        delete current.environments[environmentId];
        await save(current);
        await run();
      });
    },
    /** Startup, foreground resume, permission change or a refreshed native token. */
    sync(observedToken?: string): Promise<void> {
      return serialize(() => run(observedToken));
    },
  };
}

export type PenPushRegistrar = ReturnType<typeof createPenPushRegistrar>;
