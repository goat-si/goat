import { desktopText, DESKTOP_TEXT_EN } from "../i18n/desktopText.ts";
import { createHash } from "node:crypto";
import { mkdir as fsMkdir, readFile as fsReadFile, rename as fsRename, rm as fsRm, writeFile as fsWriteFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { AsyncLock } from "./asyncLock.ts";
import {
  exportBrowserSessionState,
  importBrowserSessionState,
  type BrowserSessionStorageAdapter,
  type BrowserStateConsentScope,
  type BrowserStateImportReceipt,
  type BrowserStatePayload,
} from "./BrowserSessionStateHandoff.ts";
import type { GuestCookieDetailInput } from "./guestCookiePolicy.ts";
import { GOAT2_BROWSER_PARTITION } from "./previewContracts.ts";

export {
  BrowserStateConsentError,
  cookieMatchesConsentedOrigins,
  exportBrowserSessionState,
  importBrowserSessionState,
  normalizeBrowserStateOrigin,
  validateBrowserStateConsent,
  type BrowserOriginStorageRecord,
  type BrowserSessionStorageAdapter,
  type BrowserStateConsentScope,
  type BrowserStateCookieRecord,
  type BrowserStateErrorCode,
  type BrowserStateImportReceipt,
  type BrowserStatePayload,
} from "./BrowserSessionStateHandoff.ts";

export const DEFAULT_BROWSER_PROFILE_ID = "default";
export const INCOGNITO_BROWSER_PROFILE_ID = "incognito";
export const GOAT2_BROWSER_PROFILE_PARTITION_PREFIX = "persist:goat2-browser-profile-";
export const GOAT2_BROWSER_EPHEMERAL_PARTITION_PREFIX = "goat2-browser-ephemeral-";
export const CERTIFICATE_APPROVALS_FILE = "goat-certificate-approvals.json";

export type ClearableStorageType =
  | "cookies"
  | "localstorage"
  | "indexdb"
  | "serviceworkers"
  | "cachestorage";

export const CLEARABLE_STORAGE_TYPES: ReadonlyArray<ClearableStorageType> = [
  "cookies",
  "localstorage",
  "indexdb",
  "serviceworkers",
  "cachestorage",
];

export const OVERRIDABLE_CERTIFICATE_ERRORS: ReadonlyMap<string, string> = new Map([
  ["net::ERR_CERT_AUTHORITY_INVALID", DESKTOP_TEXT_EN.certAuthority],
  ["net::ERR_CERT_COMMON_NAME_INVALID", DESKTOP_TEXT_EN.certName],
  ["net::ERR_CERT_DATE_INVALID", DESKTOP_TEXT_EN.certDate],
]);

export interface BrowserPartitionScope {
  readonly partition: string;
  readonly persistent: boolean;
  readonly incognito: boolean;
}

export interface BrowserSessionScopeInput {
  readonly environmentId: string;
  readonly profileId?: string | undefined;
  readonly incognito?: boolean | undefined;
  /** Incognito only: the tab's own id, so every incognito tab gets its own in-memory partition. */
  readonly tabNonce?: string | undefined;
}

export interface BrowserSessionCookiesLike {
  get?(filter: {
    readonly url?: string;
    readonly name?: string;
    readonly domain?: string;
    readonly path?: string;
    readonly secure?: boolean;
    readonly session?: boolean;
  }): Promise<ReadonlyArray<{
    readonly name: string;
    readonly value: string;
    readonly domain?: string;
    readonly path?: string;
    readonly secure?: boolean;
    readonly httpOnly?: boolean;
    readonly expirationDate?: number;
    readonly sameSite?: "unspecified" | "no_restriction" | "lax" | "strict";
  }>>;
  set?(details: {
    readonly url: string;
    readonly name?: string;
    readonly value?: string;
    readonly domain?: string;
    readonly path?: string;
    readonly secure?: boolean;
    readonly httpOnly?: boolean;
    readonly expirationDate?: number;
    readonly sameSite?: "unspecified" | "no_restriction" | "lax" | "strict";
  }): Promise<void>;
  remove?(url: string, name: string): Promise<void>;
  flushStore?(): Promise<void>;
}

export interface BrowserSessionLike {
  readonly storagePath: string | null;
  readonly cookies?: BrowserSessionCookiesLike;
  clearStorageData(options?: { storages?: Array<ClearableStorageType> }): Promise<void>;
  clearCache(): Promise<void>;
  closeAllConnections(): Promise<void>;
}

export interface BrowserCertificateLike {
  readonly fingerprint: string;
  readonly subjectName: string;
  readonly issuerName: string;
  readonly validStart: number;
  readonly validExpiry: number;
}

export interface BrowserCertificateErrorEvent {
  preventDefault(): void;
}

export interface BrowserCertificateNavigationEvent {
  readonly isMainFrame: boolean;
  readonly isSameDocument: boolean;
}

export interface BrowserCertificateWebContents<TSession extends BrowserSessionLike = BrowserSessionLike> {
  readonly session: TSession;
  readonly hostWebContents?: unknown;
  isDestroyed(): boolean;
  once(event: "destroyed", listener: () => void): unknown;
  off(event: "destroyed", listener: () => void): unknown;
  on(event: "did-start-navigation", listener: (event: BrowserCertificateNavigationEvent) => void): unknown;
  off(event: "did-start-navigation", listener: (event: BrowserCertificateNavigationEvent) => void): unknown;
}

export interface BrowserCertificateMessageBoxOptions {
  readonly type: "warning";
  readonly buttons: Array<string>;
  readonly defaultId: number;
  readonly cancelId: number;
  readonly signal: AbortSignal;
  readonly message: string;
  readonly detail: string;
}

export interface BrowserSessionCreatedHooks {
  readonly clearOriginDecisions?: (() => void) | undefined;
  /** The session goes to no guest before this settles; a rejection fails the open and the next one tries again. */
  readonly ready?: Promise<void> | undefined;
}

export interface BrowserSessionManagerDeps<TSession extends BrowserSessionLike = BrowserSessionLike> {
  readonly now?: () => number;
  readonly admissionTtlMs?: number;
  readonly fromPartition: (partition: string) => TSession;
  readonly showMessageBox: (
    options: BrowserCertificateMessageBoxOptions,
    parentWindow?: unknown,
  ) => Promise<{ readonly response: number }>;
  readonly showErrorBox: (title: string, content: string) => void | Promise<void>;
  readonly readFile?: (filePath: string) => Promise<string>;
  readonly writeFile?: (filePath: string, content: string) => Promise<void>;
  readonly renameFile?: (oldPath: string, newPath: string) => Promise<void>;
  readonly removeFile?: (filePath: string) => Promise<void>;
  readonly mkdir?: (dirPath: string) => Promise<void>;
  readonly platform?: NodeJS.Platform;
  readonly getHostWindow?: (contents: BrowserCertificateWebContents<TSession>) => unknown;
  readonly onSessionCreated?: (
    session: TSession,
    partition: string,
  ) => BrowserSessionCreatedHooks | void;
  readonly log?: (line: string) => void;
}

export interface TrustedCertificateRecord {
  readonly partition: string;
  readonly origin: string;
  readonly fingerprint: string;
  readonly error: string;
}

export interface BrowserSessionManager<TSession extends BrowserSessionLike = BrowserSessionLike> {
  readonly resolvePartition: (input: BrowserSessionScopeInput) => BrowserPartitionScope;
  readonly isPartition: (partition: string) => boolean;
  readonly getSession: (input: BrowserSessionScopeInput) => Promise<TSession>;
  readonly getSessionByPartition: (partition: string) => TSession | undefined;
  readonly releaseEphemeralSession: (partition: string) => Promise<boolean>;
  readonly listPartitions: () => ReadonlyArray<string>;
  /** The registered partition a session belongs to (agent profile readback); no side effects. */
  readonly partitionOfSession: (session: unknown) => string | undefined;
  readonly clearCookies: (partitions?: ReadonlyArray<string>) => Promise<void>;
  readonly setCookies: (partition: string, cookies: ReadonlyArray<GuestCookieDetailInput>) => Promise<void>;
  readonly flushCookies: (partition: string) => Promise<void>;
  readonly exportState: (
    partition: string,
    consent: BrowserStateConsentScope,
    storageAdapter?: BrowserSessionStorageAdapter,
  ) => Promise<BrowserStatePayload>;
  readonly importState: (
    partition: string,
    consent: BrowserStateConsentScope,
    payload: BrowserStatePayload,
    storageAdapter?: BrowserSessionStorageAdapter,
  ) => Promise<BrowserStateImportReceipt>;
  readonly cookiesCleared: (session: TSession) => Promise<void>;
  readonly clearCache: (partitions?: ReadonlyArray<string>) => Promise<void>;
  readonly listCertificateApprovals: () => Promise<ReadonlyArray<TrustedCertificateRecord>>;
  readonly revokeCertificateApproval: (input: {
    readonly partition: string;
    readonly origin: string;
    readonly fingerprint: string;
  }) => Promise<boolean>;
  readonly revokeAllCertificateApprovals: () => Promise<void>;
  readonly handleCertificateError: (
    event: BrowserCertificateErrorEvent,
    contents: BrowserCertificateWebContents<TSession>,
    url: string,
    error: string,
    certificate: BrowserCertificateLike,
    callback: (isTrusted: boolean) => void,
    isMainFrame: boolean,
  ) => void;
}

/** Escape lone surrogates before UTF-8 hashing, which otherwise merges them with U+FFFD; escape backslashes too. */
export const encodeScopeForDigest = (scope: string): Uint8Array =>
  new TextEncoder().encode(
    scope
      .replace(/\\/g, "\\\\")
      .replace(
        /[\ud800-\udbff](?![\udc00-\udfff])|(?<![\ud800-\udbff])[\udc00-\udfff]/g,
        (unit) => `\\u${unit.charCodeAt(0).toString(16).padStart(4, "0")}`,
      ),
  );

const sha256Hex = (bytes: Uint8Array): string => createHash("sha256").update(bytes).digest("hex");

export const resolvePartitionScope = (
  environmentId: string,
  profileId?: string,
  incognito?: boolean,
  tabNonce?: string,
): BrowserPartitionScope => {
  const normalizedProfile = profileId?.trim();
  if (incognito === true || normalizedProfile === INCOGNITO_BROWSER_PROFILE_ID) {
    const scopeProfile =
      normalizedProfile !== undefined && normalizedProfile.length > 0
        ? normalizedProfile
        : INCOGNITO_BROWSER_PROFILE_ID;
    const scope = tabNonce === undefined ? [environmentId, scopeProfile] : [environmentId, scopeProfile, tabNonce];
    const digest = sha256Hex(encodeScopeForDigest(JSON.stringify(scope))).slice(0, 20);
    return {
      partition: `${GOAT2_BROWSER_EPHEMERAL_PARTITION_PREFIX}${digest}`,
      persistent: false,
      incognito: true,
    };
  }
  if (
    normalizedProfile === undefined ||
    normalizedProfile.length === 0 ||
    normalizedProfile === DEFAULT_BROWSER_PROFILE_ID
  ) {
    return {
      partition: GOAT2_BROWSER_PARTITION,
      persistent: true,
      incognito: false,
    };
  }
  const digest = sha256Hex(encodeScopeForDigest(JSON.stringify([environmentId, normalizedProfile]))).slice(0, 20);
  return {
    partition: `${GOAT2_BROWSER_PROFILE_PARTITION_PREFIX}${digest}`,
    persistent: true,
    incognito: false,
  };
};

const PROFILE_PARTITION_PATTERN = /^persist:goat2-browser-profile-[0-9a-f]{20}$/;
const EPHEMERAL_PARTITION_PATTERN = /^goat2-browser-ephemeral-[0-9a-f]{20}$/;

interface EphemeralTracker {
  readonly activeGuests: Set<number>;
  readonly admissions: number[];
  readonly now: () => number;
  readonly release: () => Promise<boolean>;
  readonly log: (error: unknown) => void;
  timer?: ReturnType<typeof setTimeout> | undefined;
}
const ephemeralTrackers = new WeakMap<object, EphemeralTracker>();
const cancelRecheck = (tracker: EphemeralTracker): void => {
  if (tracker.timer !== undefined) clearTimeout(tracker.timer);
  tracker.timer = undefined;
};
const prunePendingAdmissions = (tracker: EphemeralTracker): number => {
  const now = tracker.now();
  while (tracker.admissions.length && (tracker.admissions[0] ?? Infinity) <= now) tracker.admissions.shift();
  return tracker.admissions.length;
};
export const trackEphemeralGuest = (session: BrowserSessionLike, webContentsId: number): void => {
  const tracker = ephemeralTrackers.get(session);
  if (!tracker || tracker.activeGuests.has(webContentsId)) return;
  prunePendingAdmissions(tracker);
  tracker.admissions.shift();
  tracker.activeGuests.add(webContentsId);
  cancelRecheck(tracker);
};
export const releaseEphemeralGuest = async (session: BrowserSessionLike, webContentsId: number): Promise<boolean> => {
  const tracker = ephemeralTrackers.get(session);
  if (!tracker || !tracker.activeGuests.delete(webContentsId) || tracker.activeGuests.size > 0) return false;
  if (prunePendingAdmissions(tracker) > 0) { scheduleRecheck(tracker); return false; }
  return tracker.release();
};
const scheduleRecheck = (tracker: EphemeralTracker): void => {
  cancelRecheck(tracker);
  const delay = Math.max(0, (tracker.admissions[0] ?? tracker.now()) - tracker.now());
  tracker.timer = setTimeout(() => { tracker.timer = undefined; void recheckEphemeral(tracker).catch(tracker.log); }, delay);
  tracker.timer.unref?.();
};
const recheckEphemeral = async (tracker: EphemeralTracker): Promise<void> => {
  if (tracker.activeGuests.size > 0) return;
  if (prunePendingAdmissions(tracker) === 0) { await tracker.release(); return; }
  scheduleRecheck(tracker);
};

/** Fail-closed partition gate for `will-attach-webview`. */
export const isBrowserPartition = (partition: string): boolean =>
  partition === GOAT2_BROWSER_PARTITION ||
  PROFILE_PARTITION_PATTERN.test(partition) ||
  EPHEMERAL_PARTITION_PATTERN.test(partition);

const LOCALHOST_SUBDOMAIN_PATTERN = /^(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+localhost$/;
const LOOPBACK_IPV4_PATTERN = /^127\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/;

// Fail-closed loopback check (RFC 6761 localhost/*.localhost, 127.0.0.0/8, ::1); never admit *.test or external hosts.
export const isLocalDevCertHost = (hostname: string): boolean => {
  const host = hostname.trim().toLowerCase();
  if (host.length === 0) return false;
  if (host === "localhost" || host === "[::1]" || host === "::1") return true;
  if (LOCALHOST_SUBDOMAIN_PATTERN.test(host)) return true;
  const ipv4 = LOOPBACK_IPV4_PATTERN.exec(host);
  if (ipv4 === null) return false;
  for (let i = 1; i <= 3; i += 1) {
    const octet = ipv4[i];
    if (octet === undefined) return false;
    if (octet.length > 1 && octet.startsWith("0")) return false;
    const value = Number(octet);
    if (!Number.isInteger(value) || value < 0 || value > 255) return false;
  }
  return true;
};

export const certificateOrigin = (rawUrl: string): string | null => {
  try {
    const url = new URL(rawUrl);
    if (url.protocol !== "https:" && url.protocol !== "wss:") return null;
    if (!isLocalDevCertHost(url.hostname)) return null;
    return `https://${url.host}`;
  } catch {
    return null;
  }
};

interface CertificateApproval {
  readonly origin: string;
  readonly fingerprint: string;
  readonly error: string;
}

interface CertificateTrust {
  /** `null` for an incognito/ephemeral session whose approvals live only in memory. */
  readonly file: string | null;
  readonly approvals: Map<string, CertificateApproval>;
  /** Bumped on every revocation so an older prompt or in-flight write can never restore trust. */
  revocations: number;
}

const certificateApprovalKey = ({ origin, fingerprint, error }: CertificateApproval): string =>
  JSON.stringify([origin, fingerprint, error]);

/** Server-chosen certificate names must not add lines or flood the prompt. */
const promptCertificateName = (name: string): string => {
  const flat = name.replace(/\s+/g, " ").trim();
  return flat.length > 120 ? `${flat.slice(0, 120)}…` : flat;
};

const promptCertificateDate = (seconds: number): string => {
  const date = new Date(seconds * 1000);
  return Number.isNaN(date.getTime()) ? "unknown" : date.toISOString().slice(0, 10);
};

const parseCertificateApprovals = (raw: string): ReadonlyArray<CertificateApproval> => {
  const parsed: unknown = JSON.parse(raw);
  if (!Array.isArray(parsed)) throw new Error("expected an array of certificate approvals");
  const approvals: Array<CertificateApproval> = [];
  for (const item of parsed) {
    if (typeof item !== "object" || item === null || Array.isArray(item)) {
      throw new Error("invalid certificate approval entry");
    }
    const entry = item as Record<string, unknown>;
    const origin = entry["origin"];
    const fingerprint = entry["fingerprint"];
    const error = entry["error"];
    if (typeof origin !== "string" || typeof fingerprint !== "string" || typeof error !== "string") {
      throw new Error("certificate approval fields must be strings");
    }
    if (certificateOrigin(origin) === null || !OVERRIDABLE_CERTIFICATE_ERRORS.has(error)) {
      continue;
    }
    approvals.push({ origin, fingerprint, error });
  }
  return approvals;
};

const isNotFoundError = (error: unknown): boolean =>
  typeof error === "object" && error !== null && "code" in error && (error as { code?: unknown }).code === "ENOENT";

interface SessionRegistryEntry<TSession extends BrowserSessionLike> {
  readonly session: TSession;
  readonly clearOriginDecisions?: (() => void) | undefined;
}

export function createBrowserSessionManager<TSession extends BrowserSessionLike = BrowserSessionLike>(
  deps: BrowserSessionManagerDeps<TSession>,
): BrowserSessionManager<TSession> {
  const readFile = deps.readFile ?? ((filePath: string) => fsReadFile(filePath, "utf8"));
  const writeFile = deps.writeFile ?? ((filePath: string, content: string) => fsWriteFile(filePath, content, "utf8"));
  const removeFile = deps.removeFile ?? ((filePath: string) => fsRm(filePath, { force: true }));
  const mkdir =
    deps.mkdir ??
    (async (dirPath: string) => {
      await fsMkdir(dirPath, { recursive: true });
    });
  const platform = deps.platform ?? process.platform;

  const sessions = new Map<string, SessionRegistryEntry<TSession>>();
  const releasing = new Map<string, Promise<boolean>>();
  const certificateTrust = new WeakMap<TSession, CertificateTrust>();
  const sessionCreateLock = new AsyncLock();
  const certWriteLock = new AsyncLock();

  const loadCertificateTrust = async (browserSession: TSession): Promise<CertificateTrust> => {
    const file =
      browserSession.storagePath == null ? null : join(browserSession.storagePath, CERTIFICATE_APPROVALS_FILE);
    let approvals: ReadonlyArray<CertificateApproval> = [];
    if (file !== null) {
      try {
        const raw = await readFile(file);
        approvals = parseCertificateApprovals(raw);
      } catch (error) {
        if (!isNotFoundError(error)) {
          deps.log?.(`browser session ignored saved certificate approvals (${file}): ${String(error)}`);
        }
      }
    }
    return {
      file,
      approvals: new Map(approvals.map((approval) => [certificateApprovalKey(approval), approval])),
      revocations: 0,
    };
  };

  const writeApprovalsFile = async (
    file: string,
    approvals: ReadonlyMap<string, CertificateApproval>,
  ): Promise<void> => {
    if (approvals.size === 0) {
      await removeFile(file);
      return;
    }
    await mkdir(dirname(file));
    const serialized = JSON.stringify([...approvals.values()]);
    // Atomic temp-file + rename when using real fs or when an explicit renameFile dep is supplied.
    if (deps.writeFile === undefined || deps.renameFile !== undefined) {
      const renameFile = deps.renameFile ?? ((from: string, to: string) => fsRename(from, to));
      const tmp = `${file}.${String(process.pid)}.tmp`;
      try {
        await writeFile(tmp, serialized);
        await renameFile(tmp, file);
      } catch (error) {
        try {
          await removeFile(tmp);
        } catch {
          // Best-effort cleanup of partial .tmp file (e.g. ENOSPC).
        }
        throw error;
      }
      return;
    }
    await writeFile(file, serialized);
  };

  /**
   * Persists an approval before trusting it. Serialized via `certWriteLock` and guarded by `trust.revocations`
   * so a concurrent `clearCookies()` can never be overwritten by an older prompt or in-flight write.
   */
  const rememberCertificate = (
    trust: CertificateTrust,
    key: string,
    approval: CertificateApproval,
    revocations: number,
  ): Promise<boolean> =>
    certWriteLock.run(async () => {
      if (trust.revocations !== revocations) return false;
      if (trust.file !== null) {
        const next = new Map(trust.approvals);
        next.set(key, approval);
        await writeApprovalsFile(trust.file, next);
        if (trust.revocations !== revocations) return false;
      }
      trust.approvals.set(key, approval);
      return true;
    });

  /** Rewrites (or deletes) the approvals file from memory even when already empty, so retries still clean disk. */
  const saveCertificateApprovals = (trust: CertificateTrust): Promise<void> =>
    certWriteLock.run(async () => {
      if (trust.file !== null) {
        await writeApprovalsFile(trust.file, trust.approvals);
      }
    });

  const revokeCertificates = async (browserSession: TSession): Promise<void> => {
    const trust = certificateTrust.get(browserSession);
    if (trust === undefined) return;
    const hadApprovals = trust.approvals.size > 0;
    trust.revocations += 1;
    trust.approvals.clear();
    let saveError: unknown = undefined;
    let hasSaveError = false;
    try {
      await saveCertificateApprovals(trust);
    } catch (error) {
      saveError = error;
      hasSaveError = true;
    }
    if (hadApprovals) {
      await browserSession.closeAllConnections();
    }
    if (hasSaveError) {
      throw saveError;
    }
  };

  let certificatePrompt: {
    readonly trust: CertificateTrust;
    readonly key: string;
    readonly callbacks: Array<(trusted: boolean) => void>;
  } | null = null;

  const confirmCertificate = (
    contents: BrowserCertificateWebContents<TSession>,
    trust: CertificateTrust,
    approval: CertificateApproval,
    certificate: BrowserCertificateLike,
    reason: string,
    callback: (trusted: boolean) => void,
  ): void => {
    const key = certificateApprovalKey(approval);
    if (certificatePrompt !== null) {
      if (certificatePrompt.trust === trust && certificatePrompt.key === key) {
        certificatePrompt.callbacks.push(callback);
      } else {
        callback(false);
      }
      return;
    }
    const prompt = { trust, key, callbacks: [callback] };
    certificatePrompt = prompt;

    const dismiss = new AbortController();
    const abandon = () => dismiss.abort();
    const navigated = (navEvent: BrowserCertificateNavigationEvent) => {
      if (navEvent.isMainFrame && !navEvent.isSameDocument) abandon();
    };
    contents.once("destroyed", abandon);
    contents.on("did-start-navigation", navigated);

    let settled = false;
    const settle = (trusted: boolean): void => {
      if (settled) return;
      settled = true;
      if (certificatePrompt === prompt) certificatePrompt = null;
      if (!contents.isDestroyed()) {
        contents.off("destroyed", abandon);
        contents.off("did-start-navigation", navigated);
      }
      for (const waiter of prompt.callbacks) {
        waiter(trusted);
      }
    };

    const host = new URL(approval.origin).host;
    const revocations = trust.revocations;
    const parentWindow = platform === "win32" ? undefined : deps.getHostWindow?.(contents);

    void deps
      .showMessageBox(
        {
          type: "warning",
          buttons: [desktopText("certTrust"), desktopText("cancel")],
          defaultId: 1,
          cancelId: 1,
          signal: dismiss.signal,
          message: desktopText("certUntrusted", { host }),
          detail: [
            reason,
            "",
            desktopText("certIssuedTo", { name: promptCertificateName(certificate.subjectName) }),
            desktopText("certIssuedBy", { name: promptCertificateName(certificate.issuerName) }),
            desktopText("certValid", { start: promptCertificateDate(certificate.validStart), end: promptCertificateDate(certificate.validExpiry) }),
            desktopText("certFingerprint", { fingerprint: approval.fingerprint }),
            "",
            desktopText("certWarning"),
          ].join("\n"),
        },
        parentWindow,
      )
      .then(
        async ({ response }) => {
          if (response !== 0 || dismiss.signal.aborted || contents.isDestroyed()) {
            settle(false);
            return;
          }
          try {
            const remembered = await rememberCertificate(trust, key, approval, revocations);
            settle(remembered);
          } catch (error) {
            deps.log?.(`browser session failed to save certificate approval: ${String(error)}`);
            try {
              await deps.showErrorBox(
                desktopText("certSaveFailed", { host }),
                desktopText("certSaveFailedDetail"),
              );
            } catch {
              // Ignore error-box failures and keep the certificate denied.
            }
            settle(false);
          }
        },
        () => settle(false),
      );
  };

  const selectSessions = (
    partitions: ReadonlyArray<string> | undefined,
  ): ReadonlyArray<readonly [string, SessionRegistryEntry<TSession>]> =>
    [...sessions.entries()].filter(([partition]) => partitions === undefined || partitions.includes(partition));

  const getSession = (input: BrowserSessionScopeInput): Promise<TSession> => {
    const { partition } = resolvePartitionScope(input.environmentId, input.profileId, input.incognito, input.tabNonce);
    const cached = sessions.get(partition);
    if (cached !== undefined) return Promise.resolve(cached.session);
    return sessionCreateLock.run(async () => {
      await releasing.get(partition);
      const existing = sessions.get(partition);
      if (existing !== undefined) return existing.session;
      const browserSession = deps.fromPartition(partition);
      const hooks = deps.onSessionCreated?.(browserSession, partition);
      await hooks?.ready;
      const trust = await loadCertificateTrust(browserSession);
      certificateTrust.set(browserSession, trust);
      sessions.set(partition, {
        session: browserSession,
        clearOriginDecisions: hooks?.clearOriginDecisions,
      });
      if (EPHEMERAL_PARTITION_PATTERN.test(partition)) {
        ephemeralTrackers.set(browserSession, {
          activeGuests: new Set(), admissions: [], now: deps.now ?? Date.now,
          release: () => releaseEphemeralSession(partition),
          log: (error) => deps.log?.(`browser session release failed: ${String(error)}`),
        });
      }
      return browserSession;
    });
  };

  const releaseEphemeralSession = (partition: string): Promise<boolean> => {
    if (!EPHEMERAL_PARTITION_PATTERN.test(partition)) return Promise.resolve(false);
    const inFlight = releasing.get(partition);
    if (inFlight) return inFlight;
    const entry = sessions.get(partition);
    const tracker = entry && ephemeralTrackers.get(entry.session);
    if (!entry || !tracker || tracker.activeGuests.size > 0 || prunePendingAdmissions(tracker) > 0) return Promise.resolve(false);
    sessions.delete(partition);
    cancelRecheck(tracker);
    ephemeralTrackers.delete(entry.session);
    const trust = certificateTrust.get(entry.session);
    if (trust) { trust.revocations += 1; trust.approvals.clear(); certificateTrust.delete(entry.session); }
    const result = Promise.resolve().then(async () => {
      const results = await Promise.allSettled([
        Promise.resolve().then(() => entry.clearOriginDecisions?.()),
        Promise.resolve().then(() => entry.session.closeAllConnections?.()),
        Promise.resolve().then(() => entry.session.clearCache()),
        Promise.resolve().then(() => entry.session.clearStorageData()),
      ]);
      const failure = results.find((item) => item.status === "rejected");
      if (failure?.status === "rejected") throw failure.reason;
      return true;
    }).finally(() => { releasing.delete(partition); });
    releasing.set(partition, result);
    return result;
  };

  // The default profile may have data on disk before this run opens a preview.
  const ensureDefaultSessionPrimed = async (): Promise<void> => {
    if (!sessions.has(GOAT2_BROWSER_PARTITION)) {
      await getSession({ environmentId: DEFAULT_BROWSER_PROFILE_ID });
    }
  };

  const clearSessions = async (
    partitions: ReadonlyArray<string> | undefined,
    clear: (entry: SessionRegistryEntry<TSession>) => Promise<void>,
  ): Promise<void> => {
    // A broken default profile must not prevent a global clear from reaching other open profiles.
    const primed = partitions === undefined ? await Promise.allSettled([ensureDefaultSessionPrimed()]) : [];
    const results = await Promise.allSettled(selectSessions(partitions).map(([, entry]) => clear(entry)));
    for (const result of [...primed, ...results]) {
      if (result.status === "rejected") throw result.reason;
    }
  };

  const clearCookies = (partitions?: ReadonlyArray<string>): Promise<void> =>
    clearSessions(partitions, async (entry) => {
      entry.clearOriginDecisions?.();
      try {
        await entry.session.clearStorageData({ storages: [...CLEARABLE_STORAGE_TYPES] });
      } finally {
        // Approvals go even when storage clearing fails, since the user asked to forget them.
        await revokeCertificates(entry.session);
      }
    });

  const cookiesCleared = async (browserSession: TSession): Promise<void> => {
    for (const [, entry] of sessions) {
      if (entry.session !== browserSession) continue;
      entry.clearOriginDecisions?.();
      await revokeCertificates(browserSession);
    }
  };

  const clearCache = (partitions?: ReadonlyArray<string>): Promise<void> =>
    clearSessions(partitions, async (entry) => entry.session.clearCache());

  const handleCertificateError = (
    event: BrowserCertificateErrorEvent,
    contents: BrowserCertificateWebContents<TSession>,
    url: string,
    error: string,
    certificate: BrowserCertificateLike,
    callback: (isTrusted: boolean) => void,
    isMainFrame: boolean,
  ): void => {
    if (contents.isDestroyed()) return;
    const trust = certificateTrust.get(contents.session);
    const origin = certificateOrigin(url);
    const reasonKey = error === "net::ERR_CERT_AUTHORITY_INVALID" ? "certAuthority" : error === "net::ERR_CERT_COMMON_NAME_INVALID" ? "certName" : "certDate";
    const reason = OVERRIDABLE_CERTIFICATE_ERRORS.has(error) ? desktopText(reasonKey) : undefined;
    if (trust === undefined || origin === null || reason === undefined) return;
    const approval: CertificateApproval = {
      origin,
      fingerprint: certificate.fingerprint,
      error,
    };
    event.preventDefault();
    if (trust.approvals.has(certificateApprovalKey(approval))) {
      callback(true);
      return;
    }
    // Only a main-frame navigation may prompt; subresources and wss sockets reuse prior approvals only.
    if (!isMainFrame) {
      callback(false);
      return;
    }
    confirmCertificate(contents, trust, approval, certificate, reason, callback);
  };

  const listCertificateApprovals = async (): Promise<ReadonlyArray<TrustedCertificateRecord>> => {
    await ensureDefaultSessionPrimed();
    const records: TrustedCertificateRecord[] = [];
    for (const [partition, entry] of sessions) {
      if (EPHEMERAL_PARTITION_PATTERN.test(partition)) continue;
      const trust = certificateTrust.get(entry.session);
      if (!trust) continue;
      for (const approval of trust.approvals.values()) {
        records.push({
          partition,
          origin: approval.origin,
          fingerprint: approval.fingerprint,
          error: approval.error,
        });
      }
    }
    records.sort(
      (a, b) =>
        a.origin.localeCompare(b.origin) ||
        a.fingerprint.localeCompare(b.fingerprint) ||
        a.partition.localeCompare(b.partition),
    );
    return records;
  };

  const revokeCertificateApproval = async (input: {
    readonly partition: string;
    readonly origin: string;
    readonly fingerprint: string;
  }): Promise<boolean> => {
    if (!isBrowserPartition(input.partition)) return false;
    await ensureDefaultSessionPrimed();
    const entry = sessions.get(input.partition);
    if (!entry) return false;
    const trust = certificateTrust.get(entry.session);
    if (!trust) return false;
    let removed = false;
    for (const [key, approval] of [...trust.approvals.entries()]) {
      if (approval.origin === input.origin && approval.fingerprint === input.fingerprint) {
        trust.approvals.delete(key);
        removed = true;
      }
    }
    if (!removed) return false;
    trust.revocations += 1;
    try {
      await saveCertificateApprovals(trust);
    } catch (error) {
      deps.log?.(`browser session failed to persist certificate revocation: ${String(error)}`);
    }
    await entry.session.closeAllConnections();
    return true;
  };

  const revokeAllCertificateApprovals = async (): Promise<void> => {
    await ensureDefaultSessionPrimed();
    for (const [, entry] of sessions) {
      try {
        await revokeCertificates(entry.session);
      } catch (error) {
        deps.log?.(`browser session failed to persist certificate revocation: ${String(error)}`);
      }
    }
  };

  const setCookies = async (
    partition: string,
    cookies: ReadonlyArray<GuestCookieDetailInput>,
  ): Promise<void> => {
    const entry = sessions.get(partition);
    if (!entry) throw new Error(`Unknown browser session partition: ${partition}`);
    if (typeof entry.session.cookies?.set !== "function") {
      throw new Error(`Browser session partition ${partition} does not support setting cookies`);
    }
    for (const cookie of cookies) {
      await entry.session.cookies.set({
        url: cookie.url,
        name: cookie.name,
        value: cookie.value,
        ...(cookie.domain !== undefined ? { domain: cookie.domain } : {}),
        ...(cookie.path !== undefined ? { path: cookie.path } : {}),
        ...(cookie.secure !== undefined ? { secure: cookie.secure } : {}),
        ...(cookie.httpOnly !== undefined ? { httpOnly: cookie.httpOnly } : {}),
        ...(cookie.expirationDate !== undefined ? { expirationDate: cookie.expirationDate } : {}),
        ...(cookie.sameSite !== undefined ? { sameSite: cookie.sameSite } : {}),
      });
    }
  };

  const flushCookies = async (partition: string): Promise<void> => {
    const entry = sessions.get(partition);
    if (!entry || typeof entry.session.cookies?.flushStore !== "function") return;
    await entry.session.cookies.flushStore();
  };

  const exportState = async (
    partition: string,
    consent: BrowserStateConsentScope,
    storageAdapter?: BrowserSessionStorageAdapter,
  ): Promise<BrowserStatePayload> => {
    if (!isBrowserPartition(partition)) throw new Error(`Invalid browser session partition: ${partition}`);
    const entry = sessions.get(partition);
    if (!entry) throw new Error(`Unknown browser session partition: ${partition}`);
    return exportBrowserSessionState(entry.session, consent, (deps.now ?? Date.now)(), storageAdapter);
  };

  const importState = async (
    partition: string,
    consent: BrowserStateConsentScope,
    payload: BrowserStatePayload,
    storageAdapter?: BrowserSessionStorageAdapter,
  ): Promise<BrowserStateImportReceipt> => {
    if (!isBrowserPartition(partition)) throw new Error(`Invalid browser session partition: ${partition}`);
    const entry = sessions.get(partition);
    if (!entry) throw new Error(`Unknown browser session partition: ${partition}`);
    return importBrowserSessionState(entry.session, consent, (deps.now ?? Date.now)(), payload, storageAdapter);
  };

  return {
    resolvePartition: (input) => resolvePartitionScope(input.environmentId, input.profileId, input.incognito, input.tabNonce),
    isPartition: isBrowserPartition,
    getSession,
    getSessionByPartition: (partition) => {
      const session = sessions.get(partition)?.session;
      const tracker = session && ephemeralTrackers.get(session);
      if (tracker) {
        // Assumes will-attach to did-attach completes within this bounded window; later guests may race cleanup.
        tracker.admissions.push(tracker.now() + (deps.admissionTtlMs ?? 10_000));
        if (tracker.activeGuests.size === 0 && tracker.timer === undefined) scheduleRecheck(tracker);
      }
      return session;
    },
    releaseEphemeralSession,
    listPartitions: () => [...sessions.keys()],
    partitionOfSession: (session) => [...sessions.entries()].find(([, entry]) => entry.session === session)?.[0],
    clearCookies,
    setCookies,
    flushCookies,
    exportState,
    importState,
    cookiesCleared,
    clearCache,
    listCertificateApprovals,
    revokeCertificateApproval,
    revokeAllCertificateApprovals,
    handleCertificateError,
  };
}
