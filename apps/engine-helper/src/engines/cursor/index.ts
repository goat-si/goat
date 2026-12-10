import { isAbsolute } from "node:path";
import type { InteractionUpdate, Run, SDKAgent, CursorAgentPlatform, SDKImage } from "@cursor/sdk";
import { ImageReadError, MAX_IMAGE_BYTES, MAX_TOTAL_IMAGE_BYTES, readRegularImageFile } from "../muse/attachments.ts";
import type { EngineHost, EngineModule, EngineSession } from "../../engine.ts";
import { HelperError, type EngineInput, type InitializeParams, type Instructions, type LaunchSpec, type ProbeParams, type ProbeResult, type RequestAnswer, type TurnSettings } from "../../protocol.ts";
import { containRejections } from "../../rejections.ts";
import { fakeSdkPath, loadSdk } from "../../sdkLoader.ts";
import { classifyCursorRejection } from "./rejections.ts";
import { cursorAgentMode, cursorMcpServers, cursorSdkModelSelection, makeCursorAgentOptions } from "./options.ts";
import { createSafeHost } from "../../redact.ts";
import { CursorProjection } from "./projection.ts";
import { cursorFailure } from "./errors.ts";
import { CursorCatalogError, fetchCursorCatalog } from "./catalog.ts";
import { cursorBackendIdentity } from "./backend.ts";
import { CURSOR_SDK_VERSION, cursorPlatformUnsupported } from "./platform.ts";
import { FileCursorCredentialStore, readValidStoredCursorCredentials } from "./credentialStore.ts";
import { createCursorKeychain, type CursorKeychain } from "./keychain.ts";
import { CursorAuthController, defaultPendingStore } from "./auth.ts";
import { CURSOR_USAGE_TIMEOUT_MS, readCursorUsageLimits } from "./usageLimits.ts";
import { cursorProbeCatalog } from "./skills.ts";
import { probeCatalogFields } from "../../catalog.ts";
import type { ServerProviderAuth, ServerProviderModel } from "@goat2/contracts-rs";
import { errorItem } from "../../items.ts";
import { createDeadlineSignal, parseJsonReply, withTempDir } from "../../textGeneration.ts";

const SDK_SANDBOX_UNSUPPORTED =
  "Local SDK sandboxing was requested, but sandboxing is not supported in this environment. Disable local.sandboxOptions.enabled or remove ~/.cursor/sandbox.json to run without sandboxing.";

function cursorSandboxUnsupported(cause: unknown): boolean {
  const seen = new Set<object>();
  let current: unknown = cause;
  while (typeof current === "object" && current !== null && !seen.has(current)) {
    seen.add(current);
    if (current instanceof Error && current.message === SDK_SANDBOX_UNSUPPORTED) return true;
    current = Reflect.get(current, "cause");
  }
  return false;
}

type Sdk = typeof import("@cursor/sdk") & {
  readonly readKeychainAccessToken?: () => Promise<string | null>;
};
const CHECKPOINT_USAGE_TIMEOUT_MS = 2_000;
const SHUTDOWN_CANCEL_TIMEOUT_MS = 2_000;

async function raceWithTimeout<T>(promise: Promise<T>, timeoutMs: number): Promise<T | undefined> {
  let timer: NodeJS.Timeout | undefined;
  try {
    return await Promise.race([
      promise,
      new Promise<undefined>((resolve) => {
        timer = setTimeout(() => resolve(undefined), timeoutMs);
        timer.unref();
      }),
    ]);
  } finally {
    if (timer !== undefined) clearTimeout(timer);
  }
}
let contained = false;
let diagnosticsGuarded = false;
let loadedBackend: string | undefined;
const authController = new CursorAuthController();
const liveKeychain: CursorKeychain = createCursorKeychain();

function guardDiagnostics(host: EngineHost) {
  if (diagnosticsGuarded) return;
  diagnosticsGuarded = true;
  // SDK internals can write raw credentials in arbitrarily split stderr chunks. Preserve the
  // existence of diagnostics without exposing their untrusted contents to the Rust host.
  const write = process.stderr.write.bind(process.stderr);
  process.stderr.write = ((_chunk: unknown, ...args: unknown[]) => {
    const callback = args.find(arg => typeof arg === "function") as (() => void) | undefined;
    return write("Cursor SDK emitted a diagnostic.\n", callback);
  }) as typeof process.stderr.write;
  process.prependListener("uncaughtException", () => host.fail("Cursor SDK crashed unexpectedly."));
  process.prependListener("unhandledRejection", reason => {
    if (classifyCursorRejection(reason) === undefined) host.fail("Cursor SDK failed unexpectedly.");
  });
}
async function sdk(): Promise<Sdk> {
  // A fake SDK (tests) stands in for the native one, so only the real SDK is gated by platform.
  if (fakeSdkPath("cursor") === undefined) {
    const unsupported = cursorPlatformUnsupported();
    if (unsupported !== undefined) throw new HelperError("unsupported", unsupported);
  }
  const backend = cursorBackendIdentity(process.env.CURSOR_BACKEND_URL);
  if (loadedBackend !== undefined && loadedBackend !== backend) throw new HelperError("unavailable", "Cursor SDK was already loaded for another backend; use a new helper process.");
  loadedBackend ??= backend;
  if (!contained) { containRejections(classifyCursorRejection); contained = true; }
  return loadSdk<Sdk>("cursor", "@cursor/sdk");
}

// Capture the host's credential scope once; a preceding probe must not become the next session's host.
const credentialNames = ["CURSOR_API_KEY", "CURSOR_AUTH_TOKEN", "CURSOR_BACKEND_URL", "CURSOR_API_ENDPOINT"] as const;
const hostEnvironment = { ...process.env };
const previouslyOverridden = new Set<string>();

interface EnvironmentScope {
  readonly serverLogins: boolean;
  readonly usesApiKey: boolean;
}

// v1 credentialScope.ts:8-38: never send an inherited key or server login to an instance-specific backend.
function setupEnvironment(params: { readonly launch: LaunchSpec | null }): EnvironmentScope {
  const env = params.launch?.env ?? {};
  for (const name of new Set([...credentialNames, ...previouslyOverridden])) {
    const value = hostEnvironment[name];
    if (value === undefined) delete process.env[name]; else process.env[name] = value;
  }
  previouslyOverridden.clear();
  for (const name of Object.keys(env)) previouslyOverridden.add(name);
  const own = (name: string) => Object.hasOwn(env, name);
  const backendChanged = own("CURSOR_BACKEND_URL") && cursorBackendIdentity(env.CURSOR_BACKEND_URL) !== cursorBackendIdentity(process.env.CURSOR_BACKEND_URL);
  const endpointChanged = own("CURSOR_API_ENDPOINT") && cursorBackendIdentity(env.CURSOR_API_ENDPOINT) !== cursorBackendIdentity(process.env.CURSOR_API_ENDPOINT);
  if (backendChanged && !own("CURSOR_API_KEY")) delete process.env.CURSOR_API_KEY;
  if ((backendChanged || endpointChanged) && !own("CURSOR_AUTH_TOKEN")) delete process.env.CURSOR_AUTH_TOKEN;
  Object.assign(process.env, env);
  if (params.launch?.binary || params.launch?.args?.length) {
    throw new HelperError("start_failed", "Cursor SDK does not support a CLI binary or argument override.");
  }
  return {
    serverLogins: !backendChanged && !endpointChanged,
    usesApiKey: Boolean(process.env.CURSOR_API_KEY?.trim()),
  };
}

type ResolvedCursorKey = {
  readonly apiKey: string;
  readonly source: "api-key" | "browser" | "keychain";
  readonly canLogout: boolean;
  readonly email?: string;
};

/**
 * Resolve the Cursor credential in GOAT v1 priority order:
 * 1. `CURSOR_API_KEY` environment variable (instance/host scoped)
 * 2. Stored OAuth credential for this instance and backend (unexpired)
 * 3. macOS Keychain fallback (`cursor-access-token` / `cursor-user`) when server logins are allowed
 */
async function resolveCursorKey(
  credentialPath: string | null | undefined,
  scope: EnvironmentScope,
  library: Sdk,
  host: EngineHost,
): Promise<ResolvedCursorKey | undefined> {
  const envKey = process.env.CURSOR_API_KEY?.trim();
  if (envKey) {
    return { apiKey: envKey, source: "api-key", canLogout: false };
  }

  if (credentialPath?.trim()) {
    const store = new FileCursorCredentialStore(credentialPath);
    const stored = await readValidStoredCursorCredentials(store, process.env.CURSOR_BACKEND_URL);
    if (stored) {
      return {
        apiKey: stored.apiKey,
        source: "browser",
        canLogout: true,
        ...(stored.email ? { email: stored.email } : {}),
      };
    }
  }

  if (scope.serverLogins) {
    try {
      let token: string | null = null;
      if (fakeSdkPath("cursor") !== undefined) {
        token = library.readKeychainAccessToken ? await library.readKeychainAccessToken() : null;
      } else {
        token = await liveKeychain.accessToken();
      }
      const trimmed = token?.trim();
      if (trimmed) {
        return { apiKey: trimmed, source: "keychain", canLogout: false };
      }
    } catch {
      host.log("debug", "Cursor Keychain lookup unavailable");
    }
  }

  return undefined;
}

function buildProbeAuth(
  resolved: ResolvedCursorKey,
  user: Partial<import("@cursor/sdk").SDKUser> | undefined,
): ServerProviderAuth {
  const rawEmail = (typeof user?.userEmail === "string" ? user.userEmail.trim() : "") || resolved.email?.trim() || "";
  const email = rawEmail && !rawEmail.includes(resolved.apiKey) ? rawEmail : undefined;
  const rawKeyName = typeof user?.apiKeyName === "string" ? user.apiKeyName.trim() : "";
  const keyName = rawKeyName && !rawKeyName.includes(resolved.apiKey) ? rawKeyName : "";

  if (resolved.source === "browser") {
    return {
      status: "authenticated",
      source: "subscription_oauth",
      type: "browser",
      label: "Cursor account",
      ...(email ? { email } : {}),
      canLogout: true,
    };
  }
  if (resolved.source === "keychain") {
    return {
      status: "authenticated",
      source: "subscription_oauth",
      type: "keychain",
      label: "Cursor account",
      ...(email ? { email } : {}),
      canLogout: false,
    };
  }
  return {
    status: "authenticated",
    source: "byok_api_key",
    type: "api-key",
    label: keyName ? `Cursor API key (${keyName})` : "Cursor API key",
    ...(email ? { email } : {}),
    canLogout: false,
  };
}

const sessionClosed = new Error("Cursor session is closed");

class CursorSession implements EngineSession {
  readonly engineRef: string;
  private active: { run: Run; projection: CursorProjection; interrupted: boolean; prompt: string; finalized: boolean; cancelPending?: Promise<boolean> } | undefined;
  private starting = false;
  private preamble: string;
  /** The first accepted turn carried the preamble; withdrawMemory never adds it back. */
  private preambleSent = false;
  private interruptedPrompt: string | undefined;
  private readonly agent: SDKAgent;
  private readonly params: InitializeParams;
  private readonly host: EngineHost;
  private readonly platform: CursorAgentPlatform;
  private readonly checkpointStore: Awaited<ReturnType<Sdk["createAgentPlatform"]>>["checkpointStore"];
  private recoverAbandoned: boolean;
  private configured: TurnSettings | undefined;
  // The model catalog for run-time option defaults (v1 adapter.ts:1387-1391 getModels); [] when unknown.
  // Loaded on the first turn, so a session that never runs a turn makes no catalog request.
  private catalog: Promise<ServerProviderModel[]> | undefined;
  private readonly loadCatalog: () => Promise<ServerProviderModel[]>;
  // Set first in shutdown(): a turn still waiting for the catalog must not start a run afterwards.
  private closed = false;
  // The turn currently being admitted; shutdown waits (bounded) for it so a run it started is cancelled
  // before the helper process exits.
  private admission: Promise<unknown> | undefined;
  constructor(agent: SDKAgent, platform: CursorAgentPlatform, checkpointStore: Awaited<ReturnType<Sdk["createAgentPlatform"]>>["checkpointStore"], params: InitializeParams, host: EngineHost, loadCatalog: () => Promise<ServerProviderModel[]> = async () => []) {
    this.agent = agent; this.platform = platform; this.params = params; this.host = host; this.loadCatalog = loadCatalog;
    this.checkpointStore = checkpointStore;
    this.recoverAbandoned = params.resume !== null;
    this.engineRef = agent.agentId;
    // Cursor has no separate persistent system-prompt slot on resumed sessions, so always preserve
    // appendSystemPrompt on the first turn of both fresh and resumed sessions while gating
    // firstMessagePreamble strictly to brand-new sessions.
    this.preamble = this.composePreamble(params.instructions ?? null);
  }
  private composePreamble(instructions: Instructions | null) {
    return (this.params.resume !== null
      ? [instructions?.appendSystemPrompt]
      : [instructions?.appendSystemPrompt, instructions?.firstMessagePreamble]
    ).filter(Boolean).join("\n\n");
  }
  /** P0-01.8: the next first prompt carries the replacement; nothing to call. */
  async withdrawMemory(instructions: Instructions | null) {
    if (!this.preambleSent) this.preamble = this.composePreamble(instructions);
  }
  startTurn(inputs: ReadonlyArray<EngineInput>, settings: TurnSettings) {
    // Refused before anything changes, so an overlapping start never replaces the admission shutdown waits for.
    if (this.starting || this.active) return Promise.resolve({ status: "declined" as const, reason: "a turn is already running" });
    const admission = this.admitTurn(inputs, settings);
    this.admission = admission.catch(() => undefined);
    return admission;
  }
  private async admitTurn(inputs: ReadonlyArray<EngineInput>, settings: TurnSettings) {
    if (this.starting || this.active) return { status: "declined" as const, reason: "a turn is already running" };
    const turnSettings = this.configured ?? settings;
    if (turnSettings.runtimeMode !== this.params.runtimeMode) return { status: "declined" as const, reason: "Cursor cannot change runtime mode within a session" };
    this.starting = true;
    const images: SDKImage[] = [];
    const parts: string[] = [];
    let declaredTotalImageBytes = 0;
    let totalImageBytes = 0;
    for (const input of inputs) {
      let text = input.text;
      for (const attachment of input.attachments) {
        const path = attachment.path || null;
        const context = path === null
          ? `[Attached ${attachment.type} "${attachment.name}" is unavailable: could not resolve a saved path for attachment '${attachment.id}'.]`
          : `[Attached ${attachment.type} "${attachment.name}" is saved at: ${path}]`;
        text = text ? `${text}\n\n${context}` : context;
        if (attachment.type === "image" && ["image/gif", "image/jpeg", "image/png", "image/webp"].includes(attachment.mimeType.trim().toLowerCase())) {
          if (path === null || !isAbsolute(path)) { this.starting = false; return { status: "declined" as const, reason: `Invalid attachment id '${attachment.id}'.` }; }
          if (typeof attachment.sizeBytes === "number" && attachment.sizeBytes > MAX_IMAGE_BYTES) {
            this.starting = false;
            return { status: "declined" as const, reason: `Image attachment '${attachment.id}' exceeds the 20 MiB limit.` };
          }
          if (typeof attachment.sizeBytes === "number" && attachment.sizeBytes > 0) {
            declaredTotalImageBytes += attachment.sizeBytes;
            if (declaredTotalImageBytes > MAX_TOTAL_IMAGE_BYTES || totalImageBytes + attachment.sizeBytes > MAX_TOTAL_IMAGE_BYTES) {
              this.starting = false;
              return { status: "declined" as const, reason: "Image attachments exceed the 80 MiB total size limit." };
            }
          }
          const remainingBytes = MAX_TOTAL_IMAGE_BYTES - totalImageBytes;
          const readCap = Math.min(MAX_IMAGE_BYTES, remainingBytes);
          if (readCap <= 0) {
            this.starting = false;
            return { status: "declined" as const, reason: "Image attachments exceed the 80 MiB total size limit." };
          }
          try {
            const bytes = await readRegularImageFile(path, readCap);
            totalImageBytes += bytes.byteLength;
            images.push({ data: Buffer.from(bytes).toString("base64"), mimeType: attachment.mimeType });
          } catch (error) {
            this.starting = false;
            if (error instanceof ImageReadError && error.code === "too_large") {
              return {
                status: "declined" as const,
                reason: readCap < MAX_IMAGE_BYTES
                  ? "Image attachments exceed the 80 MiB total size limit."
                  : `Image attachment '${attachment.id}' exceeds the 20 MiB limit.`,
              };
            }
            return { status: "declined" as const, reason: `Failed to read attachment '${attachment.id}'.` };
          }
        }
      }
      parts.push(text);
    }
    const text = parts.join("\n");
    if (!text.trim()) { this.starting = false; return { status: "declined" as const, reason: "Cursor requires non-empty text" }; }
    // v1 steerPrompt.ts:10-23: a cancelled run is absent from Cursor history.
    const prompt = this.interruptedPrompt === undefined ? text : `Your previous turn was interrupted and is missing from your history. Some of its work may already be done. Its request was:\n\n${this.interruptedPrompt}\n\nThe new message, which may continue or change that request:\n\n${text}`;
    const message = [this.preamble, prompt].filter(Boolean).join("\n\n");
    let projection: CursorProjection | undefined;
    let activeRef: NonNullable<CursorSession["active"]> | undefined;
    const pending: InteractionUpdate[] = [];
    // Bounded: a slow catalog must not hold the turn; without it only explicit options are sent (v1 with no models).
    let catalogTimer: NodeJS.Timeout | undefined;
    this.catalog ??= this.loadCatalog();
    const models = await Promise.race([this.catalog, new Promise<ServerProviderModel[]>((resolve) => { catalogTimer = setTimeout(() => resolve([]), 5_000); catalogTimer.unref(); })]);
    if (catalogTimer) clearTimeout(catalogTimer);
    if (this.closed) { this.starting = false; return { status: "declined" as const, reason: "Cursor session is closed" }; }
    try {
      // Every send, the recovery retry included, rechecks shutdown first: nothing starts after it.
      const send = () => { if (this.closed) throw sessionClosed; return this.agent.send(images.length ? { text: message, images } : message, {
        model: cursorSdkModelSelection(turnSettings.modelSelection, models), mode: cursorAgentMode(turnSettings.interactionMode ?? this.params.interactionMode),
        mcpServers: cursorMcpServers(this.params) ?? {},
        onDelta: ({ update }) => { if (activeRef?.finalized) return; if (projection) projection.update(update); else pending.push(update); },
      }); };
      let run: Run;
      try { run = await send(); } catch (error) {
        if (error === sessionClosed || !this.recoverAbandoned || !(error instanceof Error) || !/already has active run/i.test(error.message)) throw error;
        this.recoverAbandoned = false;
        // v1 CursorAgentSdk.ts:633-685: find the newest abandoned local run across pages.
        let cursor: string | undefined;
        let abandoned: Run | undefined;
        do {
          if (this.closed) throw sessionClosed;
          const page = await this.platform.listRuns(this.engineRef, cursor === undefined ? {} : { cursor });
          abandoned = page.items.findLast(candidate => candidate.status === "running") ?? abandoned;
          cursor = page.nextCursor;
        } while (cursor !== undefined);
        if (!abandoned) throw error;
        if (this.closed) throw sessionClosed;
        await this.platform.cancelRun(abandoned.id);
        pending.length = 0;
        run = await send();
      }
      this.recoverAbandoned = false;
      if (this.closed) {
        // A send that was already on its way when shutdown came: stop the run it started.
        // Bounded: a hanging cancel must not keep the turn from settling.
        let cancelTimer: NodeJS.Timeout | undefined;
        const cancelled = await Promise.race([
          run.cancel().then(() => true, () => false),
          new Promise<false>((resolve) => { cancelTimer = setTimeout(() => resolve(false), 5_000); cancelTimer.unref(); }),
        ]);
        if (cancelTimer) clearTimeout(cancelTimer);
        if (!cancelled) this.host.log("debug", "Cursor could not cancel a run started during shutdown");
        return { status: "unknown" as const, reason: "Cursor session closed while the turn was starting" };
      }
      projection = new CursorProjection(run.id, this.engineRef, turnSettings.modelSelection.instanceId, this.host);
      const active: NonNullable<CursorSession["active"]> = { run, projection, interrupted: false, prompt: message, finalized: false };
      activeRef = active;
      this.active = active;
      this.preamble = ""; this.preambleSent = true;
      if (this.configured === turnSettings) this.configured = undefined;
      this.interruptedPrompt = undefined;
      for (const update of pending) projection.update(update);
      setImmediate(() => { void this.finish(active); });
      return { status: "accepted" as const, turnId: run.id };
    } catch (error) {
      if (error === sessionClosed) return { status: "declined" as const, reason: "Cursor session is closed" };
      const failure = cursorFailure(error);
      if (failure.auth) this.host.emit({ type: "auth_required", turnId: null, url: null, message: failure.message });
      return { status: "unknown" as const, reason: failure.message };
    } finally { this.starting = false; }
  }
  private async finish(active: NonNullable<CursorSession["active"]>) {
    let outcome: { type: "done" } | { type: "failed"; reason: string } | { type: "interrupted" };
    try {
      const result = await active.run.wait();
      if (result.status === "error") await this.waitForCancellation(active);
      if (active.finalized) return;
      if (result.status === "finished") active.projection.fallback(result.result);
      if (active.interrupted || result.status === "cancelled") {
        this.interruptedPrompt = active.prompt;
        outcome = { type: "interrupted" };
      } else if ((result.status === "finished" || (active.projection.turnEnded && result.status === "error" && ["Agent turn stopped after repeated resume attempts made no progress", "Connection failed repeatedly"].includes(result.error?.message ?? ""))) && active.projection.transportFailure === undefined) {
        outcome = { type: "done" };
      } else {
        const failure = active.projection.transportFailure === undefined ? cursorFailure(result.error) : { message: "Cursor transport failed.", kind: "transport_error" as const, auth: false };
        if (failure.auth) this.host.emit({ type: "auth_required", turnId: active.run.id, url: null, message: failure.message });
        const id = `${this.engineRef}:${active.run.id}:error`;
        this.host.emit({ type: "item_completed", turnId: active.run.id, item: errorItem({ id, turnId: active.run.id, driver: "cursor", now: this.host.now(), status: "failed" }, failure.message, failure.kind), locator: null });
        outcome = { type: "failed", reason: failure.message };
      }
    } catch (cause) {
      await this.waitForCancellation(active);
      if (active.finalized) return;
      const failure = cursorFailure(cause);
      if (failure.auth && !active.interrupted) this.host.emit({ type: "auth_required", turnId: active.run.id, url: null, message: failure.message });
      outcome = active.interrupted ? { type: "interrupted" } : { type: "failed", reason: failure.message };
      if (active.interrupted) this.interruptedPrompt = active.prompt;
    }
    await this.finalize(active, outcome);
  }
  private async waitForCancellation(active: NonNullable<CursorSession["active"]>) {
    if (!active.cancelPending) return;
    let timer: NodeJS.Timeout | undefined;
    try {
      await Promise.race([active.cancelPending, new Promise<void>(resolve => { timer = setTimeout(resolve, 10_000); })]);
    } finally { if (timer) clearTimeout(timer); }
  }
  private async finalize(active: NonNullable<CursorSession["active"]>, outcome: { type: "done" } | { type: "failed"; reason: string } | { type: "interrupted" }) {
    if (active.finalized) return;
    active.finalized = true;
    active.projection.finalize(outcome.type === "done" ? "completed" : outcome.type);
    // v1 CursorAgentSdk.ts:822-839 and adapter.ts:993-1018: checkpoint context fill. Bounded so a
    // stuck checkpoint read can never hold back turn_finished.
    let timer: NodeJS.Timeout | undefined;
    try {
      const checkpoint = await Promise.race([
        this.checkpointStore.loadLatest(this.engineRef),
        new Promise<null>(resolve => { timer = setTimeout(() => resolve(null), CHECKPOINT_USAGE_TIMEOUT_MS); }),
      ]);
      const details = (checkpoint as { tokenDetails?: { usedTokens?: unknown; maxTokens?: unknown } } | null)?.tokenDetails;
      if (details && Number.isSafeInteger(details.usedTokens) && (details.usedTokens as number) >= 0 && Number.isSafeInteger(details.maxTokens) && (details.maxTokens as number) > 0) {
        this.host.emit({ type: "token_usage", turnId: active.run.id, usage: { usedTokens: details.usedTokens as number, maxTokens: details.maxTokens as number } });
      }
    } catch { this.host.log("debug", "Cursor context usage unavailable"); } finally { if (timer) clearTimeout(timer); }
    if (this.active === active) this.active = undefined;
    this.host.emit({ type: "turn_finished", turnId: active.run.id, outcome });
  }
  async steer(turnId: string, inputs: ReadonlyArray<EngineInput>) {
    const active = this.active;
    // v1 adapter.ts:1690-1695: a finishing turn takes no steer (its turn_finished is already on the way).
    if (!active || active.finalized || active.run.id !== turnId) return { status: "declined" as const, reason: "no matching active turn" };
    const text = inputs.map(i => i.text).join("\n");
    if (!text.trim() || inputs.some(i => i.attachments.length)) return { status: "declined" as const, reason: "Cursor steer requires text without attachments" };
    try {
      if ((await active.run.steer?.(text)) !== "complete_delivered") return { status: "declined" as const, reason: "Cursor declined steering" };
      // complete_delivered: the SDK put the text into the running run, so it is read on acceptance;
      // the goat2 contract wants every accepted steer settled before that turn's turn_finished.
      // The turn began finishing while the SDK took the text: it may be in Cursor, but it can no
      // longer be settled before turn_finished, so the outcome is unknown.
      if (active.finalized) return { status: "unknown" as const, reason: "Cursor turn finished during steering" };
      this.host.emit({ type: "steer_updated", turnId, inputIds: inputs.map(i => i.inputId), status: { type: "completed" } });
      return { status: "accepted" as const };
    }
    catch { return { status: "unknown" as const, reason: "Cursor steering failed" }; }
  }
  async interrupt(turnId: string) {
    const active = this.active;
    if (!active || active.run.id !== turnId) return;
    const pending = active.cancelPending ??= Promise.resolve().then(() => active.run.cancel()).then(() => { active.interrupted = true; return true; }, () => false);
    if (!await pending) {
      if (active.cancelPending === pending) delete active.cancelPending;
      throw new HelperError("transport", "Cursor could not interrupt the run.");
    }
    // v1 adapter.ts:1750-1772: settle even if the SDK never resolves wait after cancel.
    setTimeout(() => { if (!active.finalized) { this.interruptedPrompt = active.prompt; void this.finalize(active, { type: "interrupted" }); } }, 10_000).unref();
  }
  async answerRequest(_key: string, _answer: RequestAnswer) { throw new HelperError("bad_request", "Cursor SDK has no live approval or question callbacks"); }
  async setConfig(settings: TurnSettings) {
    if (settings.runtimeMode !== this.params.runtimeMode) throw new HelperError("unsupported", "Cursor cannot change runtime mode within a session");
    this.configured = settings;
  }
  async shutdown() {
    this.closed = true;
    // Under the server's 5 s shutdown grace: let a starting turn settle (it cancels a run it started late).
    if (this.admission) {
      let timer: NodeJS.Timeout | undefined;
      await Promise.race([this.admission, new Promise((resolve) => { timer = setTimeout(resolve, 4_000); timer.unref(); })]);
      if (timer) clearTimeout(timer);
    }
    let cancelError: unknown;
    try {
      const active = this.active;
      if (active) {
        active.interrupted = true;
        const cancelPromise = Promise.resolve().then(() => active.run.cancel());
        // Swallow any late rejection if the timeout wins so it never becomes an unhandled rejection.
        void cancelPromise.catch(() => {});
        await raceWithTimeout(cancelPromise, SHUTDOWN_CANCEL_TIMEOUT_MS);
      }
    } catch (error) {
      cancelError = error;
    } finally {
      try {
        this.agent.close();
      } catch (error) {
        cancelError ??= error;
      }
    }
    if (cancelError !== undefined) {
      throw new HelperError("transport", "Cursor could not close the agent.");
    }
  }
}

let preparing = false;
let sessionOpen = false;
export const cursorEngine: EngineModule = {
  async start(params, host) {
    if (preparing || sessionOpen) throw new HelperError("unavailable", "Cursor helper is busy or already has a session.");
    preparing = true;
    try {
      const scope = setupEnvironment(params);
      guardDiagnostics(host);
      const library = await sdk();
      const resolved = await resolveCursorKey(params.credentialPath, scope, library, host);
      const key = resolved?.apiKey;
      const options = makeCursorAgentOptions(params, key);
      // v1 CursorAgentSdk.ts:436-459: prime sandbox support before Full access.
      if (options.local?.sandboxOptions?.enabled === false) {
        try {
          const p = await library.createAgentPlatform({ workspaceRef: params.cwd });
          const release = await p.prewarmLocalWorkspace({ ...(key ? { apiKey: key } : {}), local: { cwd: params.cwd, settingSources: [], sandboxOptions: { enabled: true } } });
          await release();
        } catch { host.log("debug", "Cursor sandbox prewarm failed"); }
      }
      const shared = await library.createAgentPlatform({ workspaceRef: params.cwd });
      const platform = new library.CursorAgentPlatform(shared.store, shared.checkpointStore, shared.eventStore, shared.eventNotifier, params.cwd);
      const agent = params.resume === null ? await platform.createAgent(options) : await platform.resumeAgent(params.resume, options);
      sessionOpen = true;
      const loadCatalog = async () => key === undefined ? [] : fetchCursorCatalog(key).then((result) => result.models, () => { host.log("debug", "Cursor model catalog unavailable"); return []; });
      return new CursorSession(agent, platform, shared.checkpointStore, params, createSafeHost(host, { params, extraSecrets: [key] }), loadCatalog);
    } catch (error) {
      if (error instanceof HelperError) throw error;
      throw new HelperError("start_failed", "Cursor SDK could not open the agent.");
    } finally { preparing = false; }
  },
  async probe(params, host) {
    const status = await probeCursorStatus(params, host);
    // v1 driver.ts:451-470 scans with the instance environment: the host environment plus its launch env.
    return { ...status, ...probeCatalogFields(await cursorProbeCatalog(params.cwd, { ...hostEnvironment, ...params.launch?.env })) };
  },
  async authMethods(_params, _host) {
    return authController.methods();
  },
  async authStart(params, host) {
    setupEnvironment(params);
    guardDiagnostics(host);
    let library: Sdk;
    try {
      library = await sdk();
    } catch (error) {
      if (error instanceof HelperError) throw error;
      throw new HelperError("start_failed", "Could not load the Cursor SDK. Try signing in again.");
    }
    const login = library.Cursor?.auth?.login;
    if (typeof login !== "function") {
      throw new HelperError("unavailable", "Cursor SDK does not support browser sign-in.");
    }
    return authController.start(params, createSafeHost(host, { params }), {
      login: (options) => login(options),
      makePendingStore: () => defaultPendingStore(library.InMemoryCredentialStore),
      currentBackendUrl: () => process.env.CURSOR_BACKEND_URL,
      usesApiKey: () => Boolean(process.env.CURSOR_API_KEY?.trim()),
    });
  },
  async authCancel(params, _host) {
    return authController.cancel(params);
  },
  async authLogout(params, host) {
    const scope = setupEnvironment(params);
    guardDiagnostics(host);
    return authController.logout(params, { usesApiKey: () => scope.usesApiKey });
  },
  async generateText(params, host, parentSignal) {
    if (preparing || sessionOpen) {
      throw new HelperError("unavailable", "Cursor helper is busy or already has a session.");
    }
    preparing = true;
    const deadline = createDeadlineSignal(params.timeoutMs, parentSignal);
    try {
      const scope = setupEnvironment(params);
      guardDiagnostics(host);
      const library = await sdk();
      const resolved = await resolveCursorKey(params.credentialPath, scope, library, host);
      if (!resolved) {
        throw new HelperError("refused", "Sign in with Cursor or add CURSOR_API_KEY in provider settings.");
      }
      const apiKey = resolved.apiKey;
      const model = cursorSdkModelSelection({
        instanceId: params.instanceId ?? "cursor",
        model: params.model,
        ...(params.reasoningEffort?.trim()
          ? { options: [{ id: "reasoningEffort", value: params.reasoningEffort.trim() }] }
          : {}),
      });

      return await withTempDir("goat2-cursor-text-", async (tempCwd) => {
        const runOnce = async (sandboxEnabled: boolean): Promise<string> => {
          if (deadline.signal.aborted) {
            throw new HelperError(
              "transport",
              deadline.timedOut() ? "Cursor SDK request timed out." : "Cursor SDK request was cancelled.",
            );
          }
          const shared = await library.createAgentPlatform({ workspaceRef: tempCwd });
          const platform = new library.CursorAgentPlatform(
            shared.store,
            shared.checkpointStore,
            shared.eventStore,
            shared.eventNotifier,
            tempCwd,
          );
          let agent: SDKAgent | undefined;
          let run: Run | undefined;
          let toolAttempted = false;
          const chunks: string[] = [];

          const abortPromise = new Promise<never>((_, reject) => {
            const onAbort = () => {
              if (run) void run.cancel().catch(() => {});
              reject(
                new HelperError(
                  "transport",
                  deadline.timedOut() ? "Cursor SDK request timed out." : "Cursor SDK request was cancelled.",
                ),
              );
            };
            if (deadline.signal.aborted) {
              onAbort();
              return;
            }
            deadline.signal.addEventListener("abort", onAbort, { once: true });
          });
          void abortPromise.catch(() => {});

          try {
            agent = await Promise.race([
              platform.createAgent({
                apiKey,
                mode: "plan",
                model,
                tools: [],
                disallowedTools: ["mcp", "task"],
                mcpServers: {},
                local: {
                  cwd: tempCwd,
                  autoReview: false,
                  sandboxOptions: { enabled: sandboxEnabled },
                  settingSources: [],
                  enableAgentRetries: false,
                },
              }),
              abortPromise,
            ]);
            run = await Promise.race([
              agent.send(params.prompt, {
                model,
                mode: "plan",
                mcpServers: {},
                onDelta: ({ update }) => {
                  if (update.type === "text-delta") {
                    chunks.push(update.text);
                  } else if (
                    update.type === "tool-call-started" ||
                    update.type === "tool-call-completed"
                  ) {
                    toolAttempted = true;
                    if (run) void run.cancel().catch(() => {});
                  }
                },
              }),
              abortPromise,
            ]);
            const result = await Promise.race([run.wait(), abortPromise]);
            if (toolAttempted) {
              throw new HelperError("transport", "Cursor text generation attempted tools.");
            }
            if (result.status !== "finished") {
              if (result.status === "cancelled") {
                throw new HelperError("transport", "Cursor SDK request was cancelled.");
              }
              const classified = cursorFailure(result.error);
              const code =
                classified.auth || classified.kind === "usage_limit" ? "refused" : "transport";
              throw new HelperError(code, classified.message);
            }
            const rawText = (typeof result.result === "string" && result.result.trim()) || chunks.join("").trim();
            if (!rawText) {
              throw new HelperError("transport", "Cursor SDK returned empty output.");
            }
            return rawText;
          } finally {
            if (run && deadline.signal.aborted) {
              await Promise.race([
                run.cancel().catch(() => {}),
                new Promise((resolve) => {
                  const t = setTimeout(resolve, 2_000);
                  t.unref();
                }),
              ]);
            }
            try {
              agent?.close();
            } catch {
              // ignore close failures during teardown
            }
            const disposable = shared.store as { dispose?: () => Promise<void> } | undefined;
            if (typeof disposable?.dispose === "function") {
              await disposable.dispose().catch(() => {});
            }
          }
        };

        let rawText: string;
        try {
          rawText = await runOnce(true);
        } catch (error) {
          if (cursorSandboxUnsupported(error)) {
            rawText = await runOnce(false);
          } else {
            throw error;
          }
        }
        return { value: parseJsonReply(rawText, "Cursor SDK") };
      });
    } catch (error) {
      if (error instanceof HelperError) throw error;
      if (deadline.signal.aborted) {
        throw new HelperError(
          "transport",
          deadline.timedOut() ? "Cursor SDK request timed out." : "Cursor SDK request was cancelled.",
        );
      }
      const classified = cursorFailure(error);
      const code = classified.auth || classified.kind === "usage_limit" ? "refused" : "transport";
      throw new HelperError(code, classified.message);
    } finally {
      deadline.dispose();
      preparing = false;
    }
  },
};

async function probeCursorStatus(params: ProbeParams, host: EngineHost): Promise<ProbeResult> {
  if (preparing || sessionOpen) throw new HelperError("unavailable", "Cursor helper is busy or already has a session.");
  preparing = true;
  const startedAt = Date.now();
  try {
    const scope = setupEnvironment(params);
    guardDiagnostics(host);
    const checkedAt = host.now();
    let library: Sdk;
    try { library = await sdk(); } catch (error) {
      const unsupported = error instanceof HelperError && error.code === "unsupported";
      if (error instanceof HelperError && !unsupported) throw error;
      return { installed: false, version: null, status: "error", auth: { status: "unknown" }, models: [], checkedAt, message: unsupported ? error.message : "Cursor SDK could not be loaded.", usageClear: true };
    }
    const resolved = await resolveCursorKey(params.credentialPath, scope, library, host);
    if (!resolved) {
      return {
        installed: true,
        version: CURSOR_SDK_VERSION,
        status: "error",
        auth: { status: "unauthenticated", canLogout: false },
        models: [],
        checkedAt,
        message: "Sign in with Cursor or add CURSOR_API_KEY in provider settings.",
        usageClear: true,
      };
    }
    try {
      const { user, models: discovered } = await fetchCursorCatalog(resolved.apiKey);
      const remainingUsageMs = Math.min(
        CURSOR_USAGE_TIMEOUT_MS,
        Math.max(0, startedAt + 25_000 - Date.now()),
      );
      const usageOutcome =
        remainingUsageMs > 0
          ? await readCursorUsageLimits({
              providerInstanceId: params.instanceId ?? "cursor",
              checkedAt,
              resolved,
              allowServerLogins: scope.serverLogins,
              environment: process.env,
              timeoutMs: remainingUsageMs,
            })
          : undefined;
      return {
        installed: true,
        version: CURSOR_SDK_VERSION,
        status: discovered.length ? "ready" : "warning",
        auth: buildProbeAuth(resolved, user),
        models: discovered,
        checkedAt,
        ...(discovered.length === 0 ? { message: "Cursor SDK model discovery returned no built-in models." } : {}),
        ...(usageOutcome === undefined
          ? {}
          : usageOutcome.kind === "snapshot"
            ? { usage: usageOutcome.usage }
            : { usageClear: true }),
      };
    } catch (error) {
      if (error instanceof CursorCatalogError) {
        if (error.authenticationFailure) {
          const message = resolved.source === "browser"
            ? "Cursor sign-in expired or was rejected. Sign in again in provider settings."
            : resolved.source === "keychain"
              ? "Cursor Keychain credentials were rejected. Sign in with Cursor or add CURSOR_API_KEY in provider settings."
              : "Cursor SDK authentication failed. Check CURSOR_API_KEY.";
          return {
            installed: true,
            version: CURSOR_SDK_VERSION,
            status: "error",
            auth: { status: "unauthenticated", expired: true, canLogout: resolved.canLogout },
            models: [],
            checkedAt,
            message,
            usageClear: true,
          };
        }
        if (error.planRequired) {
          const message = resolved.source === "browser"
            ? "Cursor needs a paid plan to run in GOAT. Upgrade this account or sign in with a different one."
            : "Cursor needs a paid plan to run in GOAT. Upgrade the account that owns CURSOR_API_KEY or use a key from a paid account.";
          return {
            installed: true,
            version: CURSOR_SDK_VERSION,
            status: "error",
            auth: { status: "unknown", planRequired: true, canLogout: resolved.canLogout },
            models: [],
            checkedAt,
            message,
            usageClear: true,
          };
        }
      }
      const unauthenticated = cursorFailure(error).auth;
      return {
        installed: true,
        version: CURSOR_SDK_VERSION,
        status: "error",
        auth: { status: unauthenticated ? "unauthenticated" : "unknown", canLogout: resolved.canLogout },
        models: [],
        checkedAt,
        message: unauthenticated ? "Cursor SDK authentication failed." : "Cursor SDK catalog request failed.",
        ...(unauthenticated ? { usageClear: true } : {}),
      };
    }
  } finally { preparing = false; }
}
