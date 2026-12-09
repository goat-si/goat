// @effect-diagnostics nodeBuiltinImport:off globalDate:off - Host-side TestFlight automation uses Node crypto, fs, and fetch directly.
import * as NodeCrypto from "node:crypto";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeUtil from "node:util";

export const DEFAULT_ASC_BASE_URL = "https://api.appstoreconnect.apple.com";
export const DEFAULT_ASC_ENV_RELATIVE_PATH = ".appstoreconnect/goat2.env";
export const DEFAULT_EXTERNAL_BETA_GROUP = "GOAT 2 Beta";
export const ASC_JWT_MAX_TTL_SECONDS = 900;
export const DEFAULT_POLL_TIMEOUT_MS = 20 * 60_000;
export const DEFAULT_POLL_INTERVAL_MS = 15_000;
export const DEFAULT_COMPLIANCE_WAIT_MS = 60_000;
export const DEFAULT_REQUEST_TIMEOUT_MS = 30_000;
export const DEFAULT_MAX_PAGES = 10;

const ASC_USER_ENV_KEYS = [
  "ASC_KEY_PATH",
  "ASC_KEY_ID",
  "ASC_ISSUER_ID",
  "ASC_EXTERNAL_GROUP",
  // Opts xcodebuild into the key on a headless Mac (scripts/lib/testflight-xcodebuild.ts).
  "GOAT2_XCODEBUILD_USE_ASC_API_KEY",
] as const;

const TERMINAL_BAD_EXTERNAL_STATES = new Set([
  "MISSING_EXPORT_COMPLIANCE",
  "BETA_REJECTED",
  "EXPIRED",
  "PROCESSING_EXCEPTION",
]);

const TRANSIENT_EXTERNAL_STATES = new Set([
  "PROCESSING",
  "IN_EXPORT_COMPLIANCE_REVIEW",
]);

export interface AscCredentials {
  readonly keyPath: string;
  readonly keyId: string;
  readonly issuerId: string;
}

export type AscDistributionOutcome =
  | "in_beta_testing"
  | "beta_approved"
  | "notified"
  | "in_review"
  | "submitted";

export interface AscDistributionResult {
  readonly appId: string;
  readonly buildId: string;
  readonly buildNumber: string;
  readonly groupId: string;
  readonly groupName: string;
  readonly externalBuildState: string;
  readonly autoNotifyEnabled: boolean;
  readonly outcome: AscDistributionOutcome;
  readonly message: string;
}

export type AscFetch = (input: string, init: RequestInit) => Promise<Response>;

export interface DistributeExternalBuildInput {
  readonly credentials: AscCredentials;
  readonly bundleId: string;
  readonly buildNumber: string;
  readonly shortVersion?: string;
  readonly ascBuildId?: string;
  readonly groupTarget: string;
  readonly whatsNew: string;
  readonly baseUrl?: string;
  readonly pollTimeoutMs?: number;
  readonly pollIntervalMs?: number;
  readonly complianceWaitMs?: number;
  readonly requestTimeoutMs?: number;
  readonly maxPages?: number;
  readonly fetchImpl?: AscFetch;
  readonly sleep?: (ms: number) => Promise<void>;
  readonly now?: () => number;
  readonly readKeyFile?: (filePath: string) => string;
  readonly onLog?: (line: string) => void;
}

interface JsonApiResource<TAttributes = Record<string, unknown>> {
  readonly id: string;
  readonly type: string;
  readonly attributes?: TAttributes;
}
interface JsonApiListResponse<TAttributes = Record<string, unknown>> {
  readonly data?: ReadonlyArray<JsonApiResource<TAttributes>>;
  readonly links?: { readonly next?: string };
}
interface JsonApiSingleResponse<TAttributes = Record<string, unknown>> {
  readonly data?: JsonApiResource<TAttributes> | null;
}
interface BuildAttributes { readonly version?: string; readonly processingState?: string; readonly expired?: boolean; }
interface BetaLocalizationAttributes { readonly locale?: string; readonly whatsNew?: string; }
interface BetaGroupAttributes { readonly name?: string; readonly isInternalGroup?: boolean; }
interface BuildBetaDetailAttributes { readonly autoNotifyEnabled?: boolean; readonly externalBuildState?: string; }
interface BetaAppReviewSubmissionAttributes { readonly betaReviewState?: string; }
interface AppAttributes { readonly bundleId?: string; }
interface BuildBetaDetailSnapshot {
  readonly id: string;
  readonly autoNotifyEnabled: boolean;
  readonly externalBuildState: string;
}

export class AscApiError extends Error {
  readonly status: number;
  readonly method: string;
  readonly path: string;
  readonly codes: ReadonlyArray<string>;
  readonly ambiguous: boolean;

  constructor(input: {
    readonly message: string;
    readonly status: number;
    readonly method: string;
    readonly path: string;
    readonly codes?: ReadonlyArray<string>;
    readonly ambiguous?: boolean;
  }) {
    super(sanitizeAscText(input.message));
    this.name = "AscApiError";
    this.status = input.status;
    this.method = input.method;
    this.path = input.path;
    this.codes = input.codes ?? [];
    this.ambiguous = input.ambiguous ?? false;
  }
}

/** Redacts PEM private keys, Bearer tokens, raw JWTs, and Authorization headers from any string. */
export function sanitizeAscText(input: string, maxLength = 400): string {
  const redacted = input
    .replace(/-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z0-9 ]*PRIVATE KEY-----/gu, "[REDACTED_PEM]")
    .replace(/-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*/gu, "[REDACTED_PEM]")
    .replace(/(authorization\s*:\s*)(?:bearer\s+)?[^\r\n"']+/giu, "$1[REDACTED]")
    .replace(/\bBearer\s+eyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+/giu, "Bearer [REDACTED_JWT]")
    .replace(/\bBearer\s+\S+/giu, "Bearer [REDACTED]")
    .replace(/\beyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\b/gu, "[REDACTED_JWT]")
    .replace(/[\r\n\t]+/gu, " ")
    .trim();
  return redacted.length > maxLength ? `${redacted.slice(0, maxLength - 3)}...` : redacted;
}

/** Expands leading `~` or `~/` using the provided home directory; rejects `~otheruser/...`. */
export function expandHomePath(rawPath: string, homeDir = NodeOS.homedir()): string {
  const trimmed = rawPath.trim();
  if (!trimmed) return "";
  if (trimmed === "~") return homeDir;
  if (trimmed.startsWith("~/") || trimmed.startsWith("~\\")) {
    return NodePath.join(homeDir, trimmed.slice(2));
  }
  if (trimmed.startsWith("~")) {
    throw new Error(`Unsupported tilde path "${trimmed}". Use ~/... or an absolute path.`);
  }
  return trimmed;
}

/**
 * Merges optional user-level ASC env vars (`ASC_ENV_FILE` or `~/.appstoreconnect/goat2.env`) at lower
 * precedence than `repoEnv` (`process.env` > `.env.local` > `.env`). Only ASC keys are imported.
 */
export function loadAscEnvOverlay(
  repoEnv: Readonly<Record<string, string | undefined>>,
  options: {
    readonly homeDir?: string;
    readonly existsSync?: (filePath: string) => boolean;
    readonly readFileSync?: (filePath: string) => string;
  } = {},
): Record<string, string | undefined> {
  const homeDir = options.homeDir ?? NodeOS.homedir();
  const existsSync = options.existsSync ?? NodeFS.existsSync;
  const readFileSync = options.readFileSync ?? ((filePath: string) => NodeFS.readFileSync(filePath, "utf8"));
  const explicit = repoEnv.ASC_ENV_FILE?.trim();
  const envFilePath = explicit
    ? expandHomePath(explicit, homeDir)
    : NodePath.join(homeDir, DEFAULT_ASC_ENV_RELATIVE_PATH);

  let userEnv: Record<string, string | undefined> = {};
  if (existsSync(envFilePath)) {
    try {
      userEnv = NodeUtil.parseEnv(readFileSync(envFilePath));
    } catch {
      throw new Error(`Failed to read App Store Connect env file at ${envFilePath}.`);
    }
  } else if (explicit) {
    throw new Error(`ASC_ENV_FILE does not exist: ${envFilePath}`);
  }

  const merged: Record<string, string | undefined> = { ...repoEnv };
  for (const key of ASC_USER_ENV_KEYS) {
    if (merged[key] === undefined && userEnv[key] !== undefined) {
      merged[key] = userEnv[key];
    }
  }
  return merged;
}

/** Resolves and validates ASC API credentials from merged env, expanding `~/` in `ASC_KEY_PATH`. */
export function resolveAscCredentials(
  environment: Readonly<Record<string, string | undefined>>,
  options: { readonly homeDir?: string } = {},
): AscCredentials | null {
  const rawPath = environment.ASC_KEY_PATH?.trim();
  const keyId = environment.ASC_KEY_ID?.trim();
  const issuerId = environment.ASC_ISSUER_ID?.trim();
  if (!rawPath && !keyId && !issuerId) return null;
  if (!rawPath || !keyId || !issuerId) {
    throw new Error("Set all of ASC_KEY_PATH, ASC_KEY_ID and ASC_ISSUER_ID, or none of them.");
  }
  return {
    keyPath: expandHomePath(rawPath, options.homeDir),
    keyId,
    issuerId,
  };
}

/** Loads and validates an App Store Connect EC P-256 private key without leaking PEM bytes on error. */
export function parseAscPrivateKey(privateKeyPem: string): NodeCrypto.KeyObject {
  let keyObject: NodeCrypto.KeyObject;
  try {
    keyObject = NodeCrypto.createPrivateKey({ key: privateKeyPem, format: "pem" });
  } catch {
    throw new Error("App Store Connect private key is not a valid PEM private key.");
  }
  if (
    keyObject.asymmetricKeyType !== "ec" ||
    keyObject.asymmetricKeyDetails?.namedCurve !== "prime256v1"
  ) {
    throw new Error("App Store Connect private key must be an EC P-256 (.p8) key.");
  }
  return keyObject;
}

/** Signs a short-lived ES256 JWT for App Store Connect API v1 (`exp <= iat + 15m`, IEEE P1363 signature). */
export function signAscJwt(input: {
  readonly keyId: string;
  readonly issuerId: string;
  readonly privateKey: NodeCrypto.KeyObject | string;
  readonly nowMs?: number;
  readonly ttlSeconds?: number;
}): string {
  const keyId = input.keyId.trim();
  const issuerId = input.issuerId.trim();
  if (!keyId || !issuerId) {
    throw new Error("ASC keyId and issuerId must be non-empty.");
  }
  const ttlSeconds = input.ttlSeconds ?? ASC_JWT_MAX_TTL_SECONDS;
  if (!Number.isInteger(ttlSeconds) || ttlSeconds <= 0 || ttlSeconds > ASC_JWT_MAX_TTL_SECONDS) {
    throw new Error(`ASC JWT TTL must be an integer between 1 and ${ASC_JWT_MAX_TTL_SECONDS} seconds.`);
  }
  const keyObject =
    typeof input.privateKey === "string" ? parseAscPrivateKey(input.privateKey) : input.privateKey;
  const iat = Math.floor((input.nowMs ?? Date.now()) / 1000);
  const exp = iat + ttlSeconds;
  const header = Buffer.from(JSON.stringify({ alg: "ES256", kid: keyId, typ: "JWT" }), "utf8").toString(
    "base64url",
  );
  const payload = Buffer.from(
    JSON.stringify({ iss: issuerId, iat, exp, aud: "appstoreconnect-v1" }),
    "utf8",
  ).toString("base64url");
  const signingInput = `${header}.${payload}`;
  const signature = NodeCrypto.sign("sha256", Buffer.from(signingInput, "utf8"), {
    key: keyObject,
    dsaEncoding: "ieee-p1363",
  });
  return `${signingInput}.${signature.toString("base64url")}`;
}

function validateBaseUrl(rawBaseUrl: string): URL {
  let parsed: URL;
  try {
    parsed = new URL(rawBaseUrl);
  } catch {
    throw new Error(`Invalid App Store Connect baseUrl: "${sanitizeAscText(rawBaseUrl)}".`);
  }
  if (parsed.username || parsed.password) {
    throw new Error("App Store Connect baseUrl must not embed credentials.");
  }
  const isLoopback =
    parsed.hostname === "localhost" || parsed.hostname === "127.0.0.1" || parsed.hostname === "[::1]";
  if (parsed.protocol !== "https:" && !(parsed.protocol === "http:" && isLoopback)) {
    throw new Error(`App Store Connect baseUrl must use HTTPS (got ${parsed.protocol}).`);
  }
  return parsed;
}

function validateNextPageUrl(nextUrl: string, baseUrl: URL): string {
  let parsed: URL;
  try {
    parsed = new URL(nextUrl);
  } catch {
    throw new Error(`Refused malformed App Store Connect pagination URL.`);
  }
  if (
    parsed.origin !== baseUrl.origin ||
    parsed.protocol !== baseUrl.protocol ||
    parsed.username !== "" ||
    parsed.password !== "" ||
    !parsed.pathname.startsWith("/v1/")
  ) {
    throw new Error(
      `Refused cross-origin or invalid App Store Connect pagination URL (${parsed.origin}${parsed.pathname}).`,
    );
  }
  return parsed.toString();
}

function parseRetryAfterMs(headerValue: string | null, nowMs: number): number | null {
  if (!headerValue) return null;
  const trimmed = headerValue.trim();
  if (/^[0-9]+$/u.test(trimmed)) {
    return Math.min(Number(trimmed) * 1000, 60_000);
  }
  const timestamp = Date.parse(trimmed);
  if (!Number.isNaN(timestamp)) {
    return Math.max(0, Math.min(timestamp - nowMs, 60_000));
  }
  return null;
}

async function parseSanitizedAscErrors(
  response: Response,
): Promise<{ readonly summary: string; readonly codes: ReadonlyArray<string> }> {
  let parsed: unknown;
  try {
    parsed = await response.json();
  } catch {
    return { summary: "", codes: [] };
  }
  if (!parsed || typeof parsed !== "object" || !Array.isArray((parsed as { errors?: unknown }).errors)) {
    return { summary: "", codes: [] };
  }
  const codes: Array<string> = [];
  const parts: Array<string> = [];
  for (const entry of (parsed as { errors: ReadonlyArray<unknown> }).errors.slice(0, 3)) {
    if (!entry || typeof entry !== "object") continue;
    const record = entry as Record<string, unknown>;
    const code = typeof record.code === "string" ? sanitizeAscText(record.code, 80) : "";
    const title = typeof record.title === "string" ? sanitizeAscText(record.title, 120) : "";
    const detail = typeof record.detail === "string" ? sanitizeAscText(record.detail, 200) : "";
    if (code) codes.push(code);
    const piece = [code, title, detail].filter(Boolean).join(" - ");
    if (piece) parts.push(piece);
  }
  return { summary: parts.join("; "), codes };
}

function defaultSleep(ms: number): Promise<void> {
  return new Promise((resolve) => {
    setTimeout(resolve, ms);
  });
}

function formatExternalStateFailure(state: string, buildNumber: string, buildId: string): string {
  switch (state) {
    case "MISSING_EXPORT_COMPLIANCE":
      return `Build ${buildNumber} (${buildId}) is blocked by MISSING_EXPORT_COMPLIANCE. Verify ITSAppUsesNonExemptEncryption or complete export compliance in App Store Connect.`;
    case "BETA_REJECTED":
      return `Build ${buildNumber} (${buildId}) was rejected by Beta App Review (BETA_REJECTED). Check Resolution Center in App Store Connect.`;
    case "EXPIRED":
      return `Build ${buildNumber} (${buildId}) is EXPIRED in TestFlight and cannot be distributed.`;
    case "PROCESSING_EXCEPTION":
      return `Build ${buildNumber} (${buildId}) hit PROCESSING_EXCEPTION in App Store Connect.`;
    default:
      return `Build ${buildNumber} (${buildId}) has unexpected externalBuildState "${state}".`;
  }
}

/**
 * Automates App Store Connect REST API v1 external TestFlight distribution for a build:
 * resolves app, polls build processing to VALID, upserts en-US release notes, configures
 * autoNotifyEnabled before attaching to the target external group, and advances review/notification state.
 */
export async function distributeBuildToExternalGroup(
  input: DistributeExternalBuildInput,
): Promise<AscDistributionResult> {
  const bundleId = input.bundleId.trim();
  const buildNumber = input.buildNumber.trim();
  const shortVersion = input.shortVersion?.trim() || undefined;
  const ascBuildId = input.ascBuildId?.trim() || undefined;
  const groupTarget = input.groupTarget.trim();
  const whatsNew = input.whatsNew.trim();
  if (!bundleId || !buildNumber || !groupTarget || !whatsNew) {
    throw new Error("bundleId, buildNumber, groupTarget, and whatsNew must be non-empty.");
  }
  if (!shortVersion && !ascBuildId) {
    throw new Error(
      "shortVersion (CFBundleShortVersionString) or ascBuildId is required to identify an iOS build unambiguously.",
    );
  }

  const baseUrl = validateBaseUrl(input.baseUrl ?? DEFAULT_ASC_BASE_URL);
  const pollTimeoutMs = input.pollTimeoutMs ?? DEFAULT_POLL_TIMEOUT_MS;
  const pollIntervalMs = input.pollIntervalMs ?? DEFAULT_POLL_INTERVAL_MS;
  const complianceWaitMs = input.complianceWaitMs ?? DEFAULT_COMPLIANCE_WAIT_MS;
  const requestTimeoutMs = input.requestTimeoutMs ?? DEFAULT_REQUEST_TIMEOUT_MS;
  const maxPages = input.maxPages ?? DEFAULT_MAX_PAGES;
  const fetchImpl: AscFetch = input.fetchImpl ?? ((url, init) => fetch(url, init));
  const sleep = input.sleep ?? defaultSleep;
  const now = input.now ?? (() => Date.now());
  const readKeyFile = input.readKeyFile ?? ((filePath: string) => NodeFS.readFileSync(filePath, "utf8"));
  const log = (message: string) => input.onLog?.(sanitizeAscText(message));

  let privateKeyPem: string;
  try {
    privateKeyPem = readKeyFile(input.credentials.keyPath);
  } catch {
    throw new Error(`Failed to read App Store Connect API key file at ${input.credentials.keyPath}.`);
  }
  const privateKey = parseAscPrivateKey(privateKeyPem);
  const deadlineMs = now() + pollTimeoutMs;

  const sleepBounded = async (requestedMs: number, timeoutMessage: string): Promise<void> => {
    const remaining = deadlineMs - now();
    if (remaining <= 0) throw new Error(timeoutMessage);
    const actualMs = Math.min(Math.max(0, requestedMs), remaining);
    await sleep(actualMs);
    if (now() >= deadlineMs) throw new Error(timeoutMessage);
  };

  const requestJson = async <T>(
    method: "GET" | "POST" | "PATCH",
    pathOrUrl: string,
    body?: unknown,
  ): Promise<T> => {
    const targetUrl = pathOrUrl.startsWith("/")
      ? new URL(pathOrUrl, baseUrl).toString()
      : validateNextPageUrl(pathOrUrl, baseUrl);
    const displayPath = new URL(targetUrl).pathname;
    const maxRetries = 3;
    const apiErr = (
      message: string,
      status: number,
      extra?: { readonly codes?: ReadonlyArray<string>; readonly ambiguous?: boolean },
    ) => new AscApiError({ message, status, method, path: displayPath, ...extra });

    for (let attempt = 0; attempt <= maxRetries; attempt += 1) {
      const remaining = deadlineMs - now();
      if (remaining <= 0) {
        throw apiErr(`Timed out waiting for App Store Connect (${method} ${displayPath}).`, 0, {
          ambiguous: method !== "GET",
        });
      }
      const jwt = signAscJwt({
        keyId: input.credentials.keyId,
        issuerId: input.credentials.issuerId,
        privateKey,
        nowMs: now(),
      });
      const headers: Record<string, string> = { Authorization: `Bearer ${jwt}`, Accept: "application/json" };
      const controller = new AbortController();
      const timeoutMs = Math.max(1, Math.min(requestTimeoutMs, remaining));
      const timer = setTimeout(() => controller.abort(new Error("request timed out")), timeoutMs);
      const init: RequestInit = { method, headers, redirect: "manual", signal: controller.signal };
      if (body !== undefined) {
        headers["Content-Type"] = "application/json";
        init.body = JSON.stringify(body);
      }

      let retryBackoffMs: number | null = null;
      let retryLog: string | null = null;
      try {
        let response: Response;
        try {
          response = await fetchImpl(targetUrl, init);
        } catch (error) {
          const detail = error instanceof Error ? sanitizeAscText(error.message, 160) : "network error";
          if (method === "GET" && attempt < maxRetries) {
            retryBackoffMs = Math.min(1000 * 2 ** attempt, 15_000);
            retryLog = `Transient network error on ${method} ${displayPath}; retrying in ${retryBackoffMs}ms.`;
          } else {
            throw apiErr(`App Store Connect request failed (${method} ${displayPath}): ${detail}`, 0, {
              ambiguous: method !== "GET",
            });
          }
          response = undefined as unknown as Response;
        }
        if (retryBackoffMs === null) {
          if (response.status >= 300 && response.status < 400) {
            throw apiErr(
              `Refused unexpected HTTP ${response.status} redirect from App Store Connect (${method} ${displayPath}).`,
              response.status,
            );
          }
          if (response.status === 429 && method === "GET" && attempt < maxRetries) {
            const retryAfter = parseRetryAfterMs(response.headers.get("retry-after"), now());
            retryBackoffMs = retryAfter ?? Math.min(2000 * 2 ** attempt, 30_000);
            retryLog = `Rate-limited (429) on ${method} ${displayPath}; retrying in ${retryBackoffMs}ms.`;
          } else if (response.status >= 500 && response.status < 600) {
            const parsedErr = await parseSanitizedAscErrors(response);
            if (method === "GET" && attempt < maxRetries) {
              retryBackoffMs = Math.min(1000 * 2 ** attempt, 15_000);
              retryLog = `Transient HTTP ${response.status} on ${method} ${displayPath}; retrying in ${retryBackoffMs}ms.`;
            } else {
              throw apiErr(
                `App Store Connect HTTP ${response.status} (${method} ${displayPath})${parsedErr.summary ? `: ${parsedErr.summary}` : ""}`,
                response.status,
                { codes: parsedErr.codes, ambiguous: method !== "GET" },
              );
            }
          } else if (!response.ok) {
            const parsedErr = await parseSanitizedAscErrors(response);
            throw apiErr(
              `App Store Connect HTTP ${response.status} (${method} ${displayPath})${parsedErr.summary ? `: ${parsedErr.summary}` : ""}`,
              response.status,
              { codes: parsedErr.codes },
            );
          } else if (response.status === 204) {
            return undefined as T;
          } else {
            try {
              return (await response.json()) as T;
            } catch {
              const aborted = controller.signal.aborted;
              if (aborted && method === "GET" && attempt < maxRetries) {
                retryBackoffMs = Math.min(1000 * 2 ** attempt, 15_000);
                retryLog = `Timed out reading body on ${method} ${displayPath}; retrying in ${retryBackoffMs}ms.`;
              } else {
                const reason = aborted
                  ? `Timed out reading response body (${method} ${displayPath}).`
                  : `App Store Connect returned invalid JSON (${method} ${displayPath}).`;
                throw apiErr(reason, aborted ? 0 : response.status, { ambiguous: method !== "GET" });
              }
            }
          }
        }
      } finally {
        clearTimeout(timer);
      }
      if (retryBackoffMs !== null) {
        if (retryLog) log(retryLog);
        await sleepBounded(retryBackoffMs, `Timed out retrying ${method} ${displayPath}.`);
        continue;
      }
    }
    throw apiErr(`Exhausted retries for App Store Connect (${method} ${displayPath}).`, 0, {
      ambiguous: method !== "GET",
    });
  };

  const paginateList = async <TAttributes>(
    initialPath: string,
  ): Promise<ReadonlyArray<JsonApiResource<TAttributes>>> => {
    const items: Array<JsonApiResource<TAttributes>> = [];
    let nextUrl: string | undefined = initialPath;
    for (let page = 0; page < maxPages && nextUrl; page += 1) {
      const response: JsonApiListResponse<TAttributes> =
        await requestJson<JsonApiListResponse<TAttributes>>("GET", nextUrl);
      if (Array.isArray(response.data)) {
        items.push(...response.data);
      }
      nextUrl = response.links?.next ? validateNextPageUrl(response.links.next, baseUrl) : undefined;
    }
    if (nextUrl) {
      throw new Error(`App Store Connect pagination exceeded limit of ${maxPages} page(s) for ${initialPath}.`);
    }
    return items;
  };

  // 1. Resolve App by bundleId.
  const apps = await paginateList<AppAttributes>(
    `/v1/apps?filter[bundleId]=${encodeURIComponent(bundleId)}&limit=50`,
  );
  const matchingApps = apps.filter((entry) => entry.attributes?.bundleId === bundleId);
  if (matchingApps.length === 0) {
    throw new Error(`No App Store Connect app found for bundleId "${bundleId}".`);
  }
  if (matchingApps.length > 1) {
    throw new Error(
      `Multiple App Store Connect apps matched bundleId "${bundleId}" (${matchingApps.map((a) => a.id).join(", ")}).`,
    );
  }
  const app = matchingApps[0];
  if (!app) {
    throw new Error(`No App Store Connect app found for bundleId "${bundleId}".`);
  }
  const appId = app.id;
  log(`Resolved App Store Connect app ${bundleId} (${appId}).`);

  // 2. Poll until the matching iOS build is uniquely resolved and VALID.
  const buildQueryParts = [
    `filter[app]=${encodeURIComponent(appId)}`,
    `filter[version]=${encodeURIComponent(buildNumber)}`,
    "filter[preReleaseVersion.platform]=IOS",
    "limit=50",
  ];
  if (ascBuildId) {
    buildQueryParts.push(`filter[id]=${encodeURIComponent(ascBuildId)}`);
  }
  if (shortVersion) {
    buildQueryParts.push(`filter[preReleaseVersion.version]=${encodeURIComponent(shortVersion)}`);
  }
  const buildQueryPath = `/v1/builds?${buildQueryParts.join("&")}`;

  let buildId: string | null = null;
  while (buildId === null) {
    const builds = await paginateList<BuildAttributes>(buildQueryPath);
    const exactMatches = builds.filter((entry) => entry.attributes?.version === buildNumber);
    if (exactMatches.length > 1) {
      throw new Error(
        `Multiple iOS builds (${exactMatches.length}) matched build number "${buildNumber}" for ${bundleId} (ids: ${exactMatches.map((b) => b.id).join(", ")}). Disambiguate with a unique build number or marketing version.`,
      );
    }
    const build = exactMatches[0];
    if (!build) {
      log(`Waiting for build ${buildNumber} to appear in App Store Connect...`);
      await sleepBounded(
        pollIntervalMs,
        `Timed out waiting for build ${buildNumber} (${bundleId}) to appear in App Store Connect.`,
      );
      continue;
    }
    if (build.attributes?.expired === true) {
      throw new Error(`Build ${buildNumber} (${build.id}) is expired in App Store Connect.`);
    }
    const processingState = build.attributes?.processingState;
    if (processingState === "VALID") {
      buildId = build.id;
      log(`Build ${buildNumber} (${buildId}) finished processing (VALID).`);
      break;
    }
    if (processingState === "FAILED" || processingState === "INVALID") {
      throw new Error(
        `Build ${buildNumber} (${build.id}) failed App Store Connect processing (processingState=${processingState}).`,
      );
    }
    if (processingState !== "PROCESSING") {
      throw new Error(
        `Build ${buildNumber} (${build.id}) has unexpected processingState "${String(processingState)}".`,
      );
    }
    log(`Build ${buildNumber} (${build.id}) is PROCESSING; polling again...`);
    await sleepBounded(
      pollIntervalMs,
      `Timed out waiting for build ${buildNumber} (${build.id}) to finish App Store Connect processing.`,
    );
  }

  // 3. Upsert en-US betaBuildLocalizations ("What to Test").
  const upsertEnUsLocalization = async (): Promise<void> => {
    const fetchLocalizations = () =>
      paginateList<BetaLocalizationAttributes>(
        `/v1/builds/${encodeURIComponent(buildId)}/betaBuildLocalizations?limit=50`,
      );
    const patchIfNeeded = async (existing: JsonApiResource<BetaLocalizationAttributes>): Promise<void> => {
      if (existing.attributes?.whatsNew === whatsNew) return;
      try {
        await requestJson("PATCH", `/v1/betaBuildLocalizations/${encodeURIComponent(existing.id)}`, {
          data: {
            type: "betaBuildLocalizations",
            id: existing.id,
            attributes: { whatsNew },
          },
        });
      } catch (error) {
        if (error instanceof AscApiError && error.ambiguous) {
          const refreshed = (await fetchLocalizations()).find((item) => item.id === existing.id);
          if (refreshed?.attributes?.whatsNew === whatsNew) return;
        }
        throw error;
      }
    };

    const existing = (await fetchLocalizations()).find((item) => item.attributes?.locale === "en-US");
    if (existing) {
      await patchIfNeeded(existing);
      return;
    }
    try {
      await requestJson("POST", "/v1/betaBuildLocalizations", {
        data: {
          type: "betaBuildLocalizations",
          attributes: { locale: "en-US", whatsNew },
          relationships: { build: { data: { type: "builds", id: buildId } } },
        },
      });
    } catch (error) {
      if (error instanceof AscApiError && (error.status === 409 || error.ambiguous)) {
        const refreshed = (await fetchLocalizations()).find((item) => item.attributes?.locale === "en-US");
        if (refreshed) {
          await patchIfNeeded(refreshed);
          return;
        }
      }
      throw error;
    }
  };
  await upsertEnUsLocalization();
  log(`Updated en-US TestFlight release notes for build ${buildNumber}.`);

  const readBuildBetaDetail = async (): Promise<BuildBetaDetailSnapshot> => {
    const response = await requestJson<JsonApiSingleResponse<BuildBetaDetailAttributes>>(
      "GET",
      `/v1/builds/${encodeURIComponent(buildId)}/buildBetaDetail`,
    );
    const detail = response.data;
    if (!detail?.id || typeof detail.attributes?.externalBuildState !== "string") {
      throw new Error(`App Store Connect returned an incomplete buildBetaDetail for build ${buildId}.`);
    }
    return {
      id: detail.id,
      autoNotifyEnabled: detail.attributes.autoNotifyEnabled === true,
      externalBuildState: detail.attributes.externalBuildState,
    };
  };

  const ensureAutoNotifyEnabled = async (
    current: BuildBetaDetailSnapshot,
    allowImmutableOnApproved: boolean,
  ): Promise<BuildBetaDetailSnapshot> => {
    if (current.autoNotifyEnabled || current.externalBuildState === "IN_BETA_TESTING") return current;
    try {
      await requestJson("PATCH", `/v1/buildBetaDetails/${encodeURIComponent(current.id)}`, {
        data: { type: "buildBetaDetails", id: current.id, attributes: { autoNotifyEnabled: true } },
      });
    } catch (error) {
      if (error instanceof AscApiError && (error.status === 409 || error.ambiguous)) {
        const refreshed = await readBuildBetaDetail();
        if (refreshed.autoNotifyEnabled || refreshed.externalBuildState === "IN_BETA_TESTING") return refreshed;
        if (allowImmutableOnApproved && refreshed.externalBuildState === "BETA_APPROVED") return refreshed;
      }
      throw error;
    }
    return readBuildBetaDetail();
  };

  const waitOutTransientExternalState = async (
    initial: BuildBetaDetailSnapshot,
  ): Promise<BuildBetaDetailSnapshot> => {
    let current = initial;
    const complianceDeadlineMs = Math.min(deadlineMs, now() + complianceWaitMs);
    while (TRANSIENT_EXTERNAL_STATES.has(current.externalBuildState)) {
      if (now() >= complianceDeadlineMs) {
        throw new Error(
          `Build ${buildNumber} (${buildId}) remained in ${current.externalBuildState}. Re-run with --distribute-only --build-number ${buildNumber} --asc-build-id ${buildId} once App Store Connect finishes review.`,
        );
      }
      log(`Build ${buildNumber} externalBuildState is ${current.externalBuildState}; waiting briefly...`);
      await sleepBounded(
        Math.min(pollIntervalMs, 5_000),
        `Timed out waiting for build ${buildNumber} (${buildId}) to leave ${current.externalBuildState}.`,
      );
      current = await readBuildBetaDetail();
    }
    return current;
  };

  const assertNotTerminalBad = (state: string): void => {
    if (TERMINAL_BAD_EXTERNAL_STATES.has(state)) {
      throw new Error(formatExternalStateFailure(state, buildNumber, buildId));
    }
  };

  // 4. Read buildBetaDetail and enable autoNotifyEnabled BEFORE associating the build with an external group.
  let detail = await waitOutTransientExternalState(await readBuildBetaDetail());
  assertNotTerminalBad(detail.externalBuildState);
  detail = await ensureAutoNotifyEnabled(detail, true);

  // 5. Resolve target external beta group (refuse internal groups).
  const betaGroups = await paginateList<BetaGroupAttributes>(
    `/v1/apps/${encodeURIComponent(appId)}/betaGroups?limit=200`,
  );
  let targetGroup = betaGroups.find((group) => group.id === groupTarget);
  if (!targetGroup) {
    const nameMatches = betaGroups.filter((group) => group.attributes?.name === groupTarget);
    if (nameMatches.length > 1) {
      throw new Error(
        `Multiple TestFlight beta groups share the name "${groupTarget}" (${nameMatches.map((g) => g.id).join(", ")}). Pass the group ID via --external-group.`,
      );
    }
    targetGroup = nameMatches[0];
  }
  if (!targetGroup) {
    const available = betaGroups
      .filter((group) => group.attributes?.isInternalGroup !== true)
      .map((group) => `${group.attributes?.name ?? "<unnamed>"} (${group.id})`);
    const hint = available.length > 0 ? ` Available external groups: ${available.join(", ")}.` : "";
    throw new Error(`External TestFlight beta group "${groupTarget}" not found for ${bundleId}.${hint}`);
  }
  const groupName = targetGroup.attributes?.name ?? targetGroup.id;
  if (targetGroup.attributes?.isInternalGroup === true) {
    throw new Error(
      `Beta group "${groupName}" (${targetGroup.id}) is an internal TestFlight group; external distribution requires an external group.`,
    );
  }
  const groupId = targetGroup.id;

  // 6. Attach build to external group; reconcile 409 / ambiguous failures via documented /v1/builds filters.
  const isBuildAttachedToGroup = async (): Promise<boolean> => {
    const response = await requestJson<JsonApiListResponse<BuildAttributes>>(
      "GET",
      `/v1/builds?filter[id]=${encodeURIComponent(buildId)}&filter[betaGroups]=${encodeURIComponent(groupId)}&limit=1`,
    );
    return Array.isArray(response.data) && response.data.some((entry) => entry.id === buildId);
  };

  try {
    await requestJson("POST", `/v1/betaGroups/${encodeURIComponent(groupId)}/relationships/builds`, {
      data: [{ type: "builds", id: buildId }],
    });
    log(`Attached build ${buildNumber} (${buildId}) to external group "${groupName}" (${groupId}).`);
  } catch (error) {
    if (error instanceof AscApiError && (error.status === 409 || error.ambiguous) && (await isBuildAttachedToGroup())) {
      log(`Build ${buildNumber} (${buildId}) is already attached to external group "${groupName}" (${groupId}).`);
    } else {
      throw error;
    }
  }

  // 7. Re-read buildBetaDetail after attachment and wait briefly if transient processing/compliance state.
  detail = await waitOutTransientExternalState(await readBuildBetaDetail());
  assertNotTerminalBad(detail.externalBuildState);

  const readReviewSubmissionState = async (): Promise<string | null> => {
    try {
      const response = await requestJson<JsonApiSingleResponse<BetaAppReviewSubmissionAttributes>>(
        "GET",
        `/v1/builds/${encodeURIComponent(buildId)}/betaAppReviewSubmission`,
      );
      return typeof response.data?.attributes?.betaReviewState === "string"
        ? response.data.attributes.betaReviewState
        : null;
    } catch (error) {
      if (error instanceof AscApiError && error.status === 404) return null;
      throw error;
    }
  };

  const makeResult = (
    currentDetail: BuildBetaDetailSnapshot,
    outcome: AscDistributionOutcome,
    message: string,
  ): AscDistributionResult => ({
    appId, buildId, buildNumber, groupId, groupName,
    externalBuildState: currentDetail.externalBuildState,
    autoNotifyEnabled: currentDetail.autoNotifyEnabled,
    outcome, message,
  });

  const handleBetaApproved = async (currentDetail: BuildBetaDetailSnapshot): Promise<AscDistributionResult> => {
    assertNotTerminalBad(currentDetail.externalBuildState);
    if (currentDetail.autoNotifyEnabled) {
      return makeResult(
        currentDetail,
        "beta_approved",
        `Build ${buildNumber} is ${currentDetail.externalBuildState} with autoNotifyEnabled=true for "${groupName}" (ready/open without manual notification).`,
      );
    }
    try {
      await requestJson("POST", "/v1/buildBetaNotifications", {
        data: {
          type: "buildBetaNotifications",
          relationships: { build: { data: { type: "builds", id: buildId } } },
        },
      });
    } catch (error) {
      if (error instanceof AscApiError && error.ambiguous) {
        const refreshed = await readBuildBetaDetail();
        assertNotTerminalBad(refreshed.externalBuildState);
        if (refreshed.externalBuildState === "IN_BETA_TESTING") {
          return makeResult(refreshed, "in_beta_testing", `Build ${buildNumber} entered IN_BETA_TESTING for "${groupName}".`);
        }
        throw new Error(
          `Ambiguous outcome sending TestFlight notification for build ${buildNumber} (${buildId}); did not retry to avoid duplicate tester emails. Current externalBuildState=${refreshed.externalBuildState}.`,
        );
      }
      if (error instanceof AscApiError && (error.status === 409 || error.status === 422)) {
        const refreshed = await readBuildBetaDetail();
        assertNotTerminalBad(refreshed.externalBuildState);
        if (refreshed.externalBuildState === "IN_BETA_TESTING") {
          return makeResult(refreshed, "in_beta_testing", `Build ${buildNumber} is already IN_BETA_TESTING for "${groupName}".`);
        }
        if (refreshed.externalBuildState === "BETA_APPROVED" && refreshed.autoNotifyEnabled) {
          return makeResult(
            refreshed,
            "beta_approved",
            `Build ${buildNumber} is BETA_APPROVED with autoNotifyEnabled=true for "${groupName}" (no additional notification required).`,
          );
        }
      }
      throw error;
    }
    const refreshed = await readBuildBetaDetail();
    assertNotTerminalBad(refreshed.externalBuildState);
    if (refreshed.externalBuildState === "IN_BETA_TESTING") {
      return makeResult(refreshed, "in_beta_testing", `Notified external testers; build ${buildNumber} is now IN_BETA_TESTING for "${groupName}".`);
    }
    if (refreshed.externalBuildState === "BETA_APPROVED" || refreshed.externalBuildState === "READY_FOR_BETA_TESTING") {
      return makeResult(refreshed, "notified", `Sent TestFlight notification for build ${buildNumber} to "${groupName}" (externalBuildState=${refreshed.externalBuildState}).`);
    }
    throw new Error(formatExternalStateFailure(refreshed.externalBuildState, buildNumber, buildId));
  };

  const resolveObservedPostSubmission = async (
    refreshedDetail: BuildBetaDetailSnapshot,
    reviewState: string | null,
    submittedNow: boolean,
  ): Promise<AscDistributionResult | null> => {
    assertNotTerminalBad(refreshedDetail.externalBuildState);
    if (reviewState === "REJECTED") throw new Error(formatExternalStateFailure("BETA_REJECTED", buildNumber, buildId));
    if (refreshedDetail.externalBuildState === "IN_BETA_TESTING") {
      const prefix = submittedNow ? `Submitted build ${buildNumber}; it is now` : `Build ${buildNumber} is`;
      return makeResult(refreshedDetail, "in_beta_testing", `${prefix} IN_BETA_TESTING for "${groupName}".`);
    }
    if (refreshedDetail.externalBuildState === "WAITING_FOR_BETA_REVIEW" || refreshedDetail.externalBuildState === "IN_BETA_REVIEW") {
      const prefix = submittedNow ? `Submitted build ${buildNumber} for` : `Build ${buildNumber} is in`;
      return makeResult(
        refreshedDetail,
        "in_review",
        `${prefix} Beta App Review (${refreshedDetail.externalBuildState}) for "${groupName}" with autoNotifyEnabled=${refreshedDetail.autoNotifyEnabled}.`,
      );
    }
    if (refreshedDetail.externalBuildState === "BETA_APPROVED") return handleBetaApproved(refreshedDetail);
    if (refreshedDetail.externalBuildState === "READY_FOR_BETA_SUBMISSION" || refreshedDetail.externalBuildState === "READY_FOR_BETA_TESTING") {
      if (reviewState === "WAITING_FOR_REVIEW" || reviewState === "IN_REVIEW") {
        const prefix = submittedNow ? `Submitted build ${buildNumber} for` : `Build ${buildNumber} is in`;
        return makeResult(
          refreshedDetail,
          "in_review",
          `${prefix} Beta App Review (${reviewState}) for "${groupName}" with autoNotifyEnabled=${refreshedDetail.autoNotifyEnabled}.`,
        );
      }
      if (reviewState === "APPROVED") return handleBetaApproved(refreshedDetail);
      return submittedNow
        ? makeResult(refreshedDetail, "submitted", `Submitted build ${buildNumber} for external TestFlight group "${groupName}" (externalBuildState=${refreshedDetail.externalBuildState}).`)
        : null;
    }
    throw new Error(formatExternalStateFailure(refreshedDetail.externalBuildState, buildNumber, buildId));
  };

  if (detail.externalBuildState === "IN_BETA_TESTING") {
    return makeResult(detail, "in_beta_testing", `Build ${buildNumber} is IN_BETA_TESTING for "${groupName}".`);
  }
  if (detail.externalBuildState === "WAITING_FOR_BETA_REVIEW" || detail.externalBuildState === "IN_BETA_REVIEW") {
    detail = await ensureAutoNotifyEnabled(detail, false);
    return makeResult(
      detail,
      "in_review",
      `Build ${buildNumber} is in Beta App Review (${detail.externalBuildState}) for "${groupName}" with autoNotifyEnabled=${detail.autoNotifyEnabled}.`,
    );
  }
  if (detail.externalBuildState === "BETA_APPROVED") {
    return handleBetaApproved(detail);
  }
  if (detail.externalBuildState === "READY_FOR_BETA_SUBMISSION" || detail.externalBuildState === "READY_FOR_BETA_TESTING") {
    detail = await ensureAutoNotifyEnabled(detail, false);
    const existingReviewState = await readReviewSubmissionState();
    const preResolved = await resolveObservedPostSubmission(detail, existingReviewState, false);
    if (preResolved !== null) return preResolved;

    try {
      await requestJson("POST", "/v1/betaAppReviewSubmissions", {
        data: {
          type: "betaAppReviewSubmissions",
          relationships: { build: { data: { type: "builds", id: buildId } } },
        },
      });
    } catch (error) {
      if (error instanceof AscApiError && (error.status === 409 || error.ambiguous)) {
        const [refreshedReviewState, refreshedDetail] = await Promise.all([
          readReviewSubmissionState(),
          readBuildBetaDetail(),
        ]);
        const reconciled = await resolveObservedPostSubmission(refreshedDetail, refreshedReviewState, false);
        if (reconciled !== null) return reconciled;
      }
      throw error;
    }

    const refreshed = await readBuildBetaDetail();
    const resolved = await resolveObservedPostSubmission(refreshed, null, true);
    if (resolved !== null) return resolved;
  }

  throw new Error(formatExternalStateFailure(detail.externalBuildState, buildNumber, buildId));
}
