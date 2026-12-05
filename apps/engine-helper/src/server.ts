// The helper's request loop: one engine session per process (see ../PROTOCOL.md).
import type { EngineHost, EngineModule, EngineSession } from "./engine.ts";
import {
  ENGINE_KINDS,
  HelperError,
  PROTOCOL_VERSION,
  type AuthCancelParams,
  type AuthStartParams,
  type AuthTargetParams,
  type EngineEvent,
  type EngineKind,
  type GenerateTextParams,
  type InitializeParams,
  type Instructions,
  type LogLevel,
  type ProbeParams,
  type SpeechCancelResult,
  type SpeechFeedResponse,
  type SpeechFinishResult,
  type SpeechStartResult,
  type SpeechStatusResult,
  type WithdrawMemoryParams,
} from "./protocol.ts";
import { SpeechWorkerBridge, type SpeechWorkerBridgeOptions } from "./speech/index.ts";

export type EngineLoaders = Readonly<Record<EngineKind, () => Promise<EngineModule>>>;

const NO_SPEECH_ENGINE_REASON = "No local speech engine configured";
const STRICT_BASE64_RE = /^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$/u;

export interface ServerOptions {
  readonly engines: EngineLoaders;
  /** Writes one protocol line (without the trailing LF). `done` runs once it is flushed. */
  readonly write: (line: string, done?: () => void) => void;
  /** Ends the process. */
  readonly exit: (code: number) => void;
  readonly now?: () => string;
  /** How long `shutdown` waits for the engine before exiting anyway. */
  readonly shutdownGraceMs?: number;
  /** Optional local speech transcription bridge or configuration. */
  readonly speech?: SpeechWorkerBridge | Omit<SpeechWorkerBridgeOptions, "onEvent">;
}

export interface HelperServer {
  handleLine(line: string): void;
  /** stdin closed: stop the engine and exit 0. */
  close(): Promise<void>;
  /** The engine or the process failed for good. */
  fail(reason: string): void;
  log(level: LogLevel, message: string): void;
}

type RequestFrame = { readonly id: number; readonly method: string; readonly params?: unknown };

function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/** session.withdraw_memory params (WithdrawMemoryParams): an object whose instructions are an object of strings or nulls, or null. */
function withdrawMemoryInstructions(raw: unknown): Instructions | null {
  if (!isObject(raw)) throw new HelperError("bad_request", "session.withdraw_memory params must be an object");
  const instructions: unknown = (raw as WithdrawMemoryParams).instructions ?? null;
  if (instructions === null) return null;
  if (!isObject(instructions)) throw new HelperError("bad_request", "instructions must be an object or null");
  const text = (field: keyof Instructions): string | null => {
    const value = instructions[field];
    if (value !== undefined && value !== null && typeof value !== "string") throw new HelperError("bad_request", `instructions.${field} must be a string or null`);
    return value ?? null;
  };
  return { appendSystemPrompt: text("appendSystemPrompt"), firstMessagePreamble: text("firstMessagePreamble") };
}

function validateInitializeSkills(skills: unknown): void {
  if (skills === undefined || skills === null) return;
  if (!isObject(skills)) {
    throw new HelperError("bad_request", "initialize skills must be an object");
  }
  for (const arrayField of ["skillDirs", "builtInSkills"] as const) {
    const value = skills[arrayField];
    if (value !== undefined && (!Array.isArray(value) || !value.every((entry) => typeof entry === "string"))) {
      throw new HelperError("bad_request", `initialize skills.${arrayField} must be an array of strings`);
    }
  }
  for (const pathField of ["screenCodeSkillPath", "browserSkillPath", "computerUseSkillPath"] as const) {
    const value = skills[pathField];
    if (value !== undefined && value !== null && typeof value !== "string") {
      throw new HelperError("bad_request", `initialize skills.${pathField} must be a string or null`);
    }
  }
}

function errorMessage(cause: unknown): string {
  if (cause instanceof Error) return cause.message;
  return typeof cause === "string" ? cause : "unknown error";
}

export function createServer(options: ServerOptions): HelperServer {
  const now = options.now ?? (() => new Date().toISOString());
  let session: EngineSession | undefined;
  let starting = false;
  let ended = false;
  const activeGenerations = new Set<{ controller: AbortController; done: Promise<void> }>();

  const send = (frame: unknown, done?: () => void) => {
    options.write(JSON.stringify(frame), done);
  };

  const log = (level: LogLevel, message: string) => {
    if (!ended) send({ log: { level, message } });
  };

  const emit = (event: EngineEvent) => {
    if (!ended) send({ event });
  };

  let speechBridge: SpeechWorkerBridge | undefined;
  let unsubscribeSpeechEvents: (() => void) | undefined;
  if (options.speech !== undefined) {
    if (options.speech instanceof SpeechWorkerBridge) {
      speechBridge = options.speech;
      unsubscribeSpeechEvents = speechBridge.addEventListener((event) => {
        emit({ type: "speech_event", event });
      });
    } else {
      speechBridge = new SpeechWorkerBridge({
        ...options.speech,
        onEvent: (event) => emit({ type: "speech_event", event }),
      });
    }
  }

  const requireSpeechBridge = (): SpeechWorkerBridge => {
    if (speechBridge === undefined) {
      throw new HelperError("unavailable", NO_SPEECH_ENGINE_REASON);
    }
    return speechBridge;
  };

  const requireSpeechSessionId = (params: Record<string, unknown>): string => {
    const raw = params.sessionId;
    if (typeof raw !== "string" || raw.trim().length === 0) {
      throw new HelperError("bad_request", "speech request requires non-empty sessionId");
    }
    return raw.trim();
  };

  const speechStatus = (): SpeechStatusResult => {
    if (speechBridge === undefined) {
      return {
        available: false,
        state: "unavailable",
        reason: NO_SPEECH_ENGINE_REASON,
        activeSessions: 0,
      };
    }
    return speechBridge.status();
  };

  const speechStart = (params: Record<string, unknown>): SpeechStartResult => {
    const bridge = requireSpeechBridge();
    const sessionId = requireSpeechSessionId(params);
    const sampleRateHz = params.sampleRateHz;
    if (sampleRateHz !== undefined && typeof sampleRateHz !== "number") {
      throw new HelperError("bad_request", "sampleRateHz must be a number");
    }
    const locale = params.locale;
    if (locale !== undefined && typeof locale !== "string") {
      throw new HelperError("bad_request", "locale must be a string");
    }
    try {
      bridge.startSession({
        sessionId,
        ...(sampleRateHz !== undefined ? { sampleRateHz } : {}),
        ...(locale !== undefined ? { locale } : {}),
      });
    } catch (cause) {
      throw new HelperError("bad_request", errorMessage(cause));
    }
    return {
      sessionId,
      activeMode: bridge.activeMode(),
      maxBufferedBytes: bridge.maxBufferedBytes(),
    };
  };

  const speechFeed = (params: Record<string, unknown>): SpeechFeedResponse => {
    const bridge = requireSpeechBridge();
    const sessionId = requireSpeechSessionId(params);
    const rawBase64 = params.audioBase64;
    if (typeof rawBase64 !== "string") {
      throw new HelperError("bad_request", "speech/feed requires audioBase64 string");
    }
    const trimmed = rawBase64.trim();
    if (trimmed.length === 0 || !STRICT_BASE64_RE.test(trimmed)) {
      throw new HelperError("bad_request", "audioBase64 must be non-empty valid base64");
    }
    const bytes = new Uint8Array(Buffer.from(trimmed, "base64"));
    try {
      return bridge.feedPcm16(sessionId, bytes);
    } catch (cause) {
      throw new HelperError("bad_request", errorMessage(cause));
    }
  };

  const speechFinish = async (params: Record<string, unknown>): Promise<SpeechFinishResult> => {
    const bridge = requireSpeechBridge();
    const sessionId = requireSpeechSessionId(params);
    try {
      const text = await bridge.finishSession(sessionId);
      return {
        sessionId,
        text,
        activeMode: bridge.activeMode(),
        fallbackActive: bridge.isFallbackActive(),
      };
    } catch (cause) {
      if (cause instanceof HelperError) throw cause;
      throw new HelperError("bad_request", errorMessage(cause));
    }
  };

  const speechCancel = async (params: Record<string, unknown>): Promise<SpeechCancelResult> => {
    const bridge = requireSpeechBridge();
    const sessionId = requireSpeechSessionId(params);
    await bridge.cancelSession(sessionId);
    return { sessionId, cancelled: true };
  };

  const fail = (reason: string) => {
    if (ended) return;
    ended = true;
    send({ event: { type: "exited", reason } }, () => options.exit(1));
  };

  const host: EngineHost = { emit, log, fail, now };

  const respond = (id: number, result: unknown) => {
    if (!ended) send({ id, result });
  };

  const respondError = (id: number, cause: unknown) => {
    const code = cause instanceof HelperError ? cause.code : "transport";
    if (!ended) send({ id, error: { code, message: errorMessage(cause) } });
  };

  const requireSession = (): EngineSession => {
    if (session === undefined) throw new HelperError("bad_request", "initialize first");
    return session;
  };

  const initialize = async (params: unknown) => {
    if (session !== undefined || starting) {
      throw new HelperError("bad_request", "already initialized");
    }
    starting = true;
    try {
      const [, module] = await loadEngine(params);
      if (isObject(params)) validateInitializeSkills(params.skills);
      try {
        session = await module.start(params as unknown as InitializeParams, host);
      } catch (cause) {
        if (cause instanceof HelperError) throw cause;
        throw new HelperError("start_failed", errorMessage(cause));
      }
      return { engineRef: session.engineRef, ...(session.unreadSteersCancelledOnExit ? { unreadSteersCancelledOnExit: true } : {}) };
    } finally {
      starting = false;
    }
  };

  const loadEngine = async (params: unknown): Promise<[EngineKind, EngineModule]> => {
    if (!isObject(params)) throw new HelperError("bad_request", "missing params");
    if (params.protocol !== PROTOCOL_VERSION) {
      throw new HelperError("bad_request", `unsupported protocol ${String(params.protocol)}`);
    }
    const engine = params.engine;
    if (typeof engine !== "string" || !(ENGINE_KINDS as ReadonlyArray<string>).includes(engine)) {
      throw new HelperError("bad_request", `unknown engine ${String(engine)}`);
    }
    try {
      return [engine as EngineKind, await options.engines[engine as EngineKind]()];
    } catch (cause) {
      throw new HelperError("unavailable", `${engine} SDK could not be loaded: ${errorMessage(cause)}`);
    }
  };

  const probe = async (params: unknown) => {
    const [engine, module] = await loadEngine(params);
    if (module.probe === undefined) throw new HelperError("unavailable", `${engine} has no probe`);
    return module.probe(params as unknown as ProbeParams, host);
  };

  const authMethods = async (params: unknown) => {
    const [engine, module] = await loadEngine(params);
    if (module.authMethods === undefined) throw new HelperError("unsupported", `${engine} does not support auth_methods`);
    return { methods: await module.authMethods(params as unknown as AuthTargetParams, host) };
  };

  const authStart = async (params: unknown) => {
    const [engine, module] = await loadEngine(params);
    if (module.authStart === undefined) throw new HelperError("unsupported", `${engine} does not support auth_start`);
    return module.authStart(params as unknown as AuthStartParams, host);
  };

  const authCancel = async (params: unknown) => {
    const [engine, module] = await loadEngine(params);
    if (module.authCancel === undefined) throw new HelperError("unsupported", `${engine} does not support auth_cancel`);
    return module.authCancel(params as unknown as AuthCancelParams, host);
  };

  const authLogout = async (params: unknown) => {
    const [engine, module] = await loadEngine(params);
    if (module.authLogout === undefined) throw new HelperError("unsupported", `${engine} does not support auth_logout`);
    return module.authLogout(params as unknown as AuthTargetParams, host);
  };

  const generateText = async (params: unknown) => {
    const [engine, module] = await loadEngine(params);
    if (module.generateText === undefined) {
      throw new HelperError("unsupported", `${engine} does not support generate_text`);
    }
    const req = params as unknown as GenerateTextParams;
    if (typeof req.prompt !== "string" || typeof req.model !== "string") {
      throw new HelperError("bad_request", "generate_text requires prompt and model");
    }
    const controller = new AbortController();
    let resolveDone!: () => void;
    const entry = {
      controller,
      done: new Promise<void>((resolve) => {
        resolveDone = resolve;
      }),
    };
    activeGenerations.add(entry);
    try {
      return await module.generateText(req, host, controller.signal);
    } finally {
      activeGenerations.delete(entry);
      resolveDone();
    }
  };

  const dispatch = async (frame: RequestFrame): Promise<unknown> => {
    const params = isObject(frame.params) ? frame.params : {};
    switch (frame.method) {
      case "initialize":
        return initialize(frame.params);
      case "probe":
        return probe(frame.params);
      case "auth.methods":
        return authMethods(frame.params);
      case "auth.start":
        return authStart(frame.params);
      case "auth.cancel":
        return authCancel(frame.params);
      case "auth.logout":
        return authLogout(frame.params);
      case "generate_text":
        return generateText(frame.params);
      case "turn.start":
        return requireSession().startTurn(
          (params.inputs ?? []) as never,
          params.settings as never,
        );
      case "turn.steer":
        return requireSession().steer(String(params.turnId ?? ""), (params.inputs ?? []) as never);
      case "turn.continue": {
        const current = requireSession();
        if (current.startContinuation === undefined) {
          return { status: "declined", reason: "this engine does not offer continuations" };
        }
        return current.startContinuation(String(params.key ?? ""), (params.inputs ?? []) as never, params.settings as never);
      }
      case "turn.interrupt":
        await requireSession().interrupt(String(params.turnId ?? ""));
        return {};
      case "request.answer":
        await requireSession().answerRequest(String(params.key ?? ""), params.answer as never);
        return {};
      case "session.withdraw_memory": {
        const current = requireSession();
        await current.withdrawMemory(withdrawMemoryInstructions(frame.params));
        return {};
      }
      case "session.set_config": {
        const current = requireSession();
        if (current.setConfig === undefined) {
          throw new HelperError("unsupported", "this engine cannot change model or runtime mode inside a session");
        }
        if (!isObject(params.settings)) throw new HelperError("bad_request", "missing settings");
        await current.setConfig(params.settings as never);
        return {};
      }
      case "speech/status":
        return speechStatus();
      case "speech/start":
        return speechStart(params);
      case "speech/feed":
        return speechFeed(params);
      case "speech/finish":
        return speechFinish(params);
      case "speech/cancel":
        return speechCancel(params);
      case "shutdown":
        await stopSession();
        return {};
      default:
        throw new HelperError("bad_request", `unknown method ${frame.method}`);
    }
  };

  const stopSession = async () => {
    const grace = options.shutdownGraceMs ?? 5_000;
    const pending: Array<Promise<unknown>> = [];
    for (const entry of activeGenerations) {
      entry.controller.abort(new Error("shutdown"));
      pending.push(entry.done);
    }
    const current = session;
    if (current !== undefined) {
      pending.push(
        current.shutdown().catch((cause) => log("warn", `engine shutdown failed: ${errorMessage(cause)}`)),
      );
    }
    if (speechBridge !== undefined) {
      const bridgeToDispose = speechBridge;
      speechBridge = undefined;
      pending.push(
        bridgeToDispose
          .dispose()
          .catch((cause) => log("warn", `speech bridge dispose failed: ${errorMessage(cause)}`))
          .finally(() => {
            unsubscribeSpeechEvents?.();
            unsubscribeSpeechEvents = undefined;
          }),
      );
    }
    if (pending.length === 0) return;
    let timer: NodeJS.Timeout | undefined;
    await Promise.race([
      Promise.allSettled(pending),
      new Promise<void>((resolve) => {
        timer = setTimeout(resolve, grace);
      }),
    ]);
    if (timer !== undefined) clearTimeout(timer);
  };

  const handleLine = (raw: string) => {
    const line = raw.endsWith("\r") ? raw.slice(0, -1) : raw;
    if (line.trim() === "" || ended) return;
    let frame: unknown;
    try {
      frame = JSON.parse(line);
    } catch {
      log("warn", `dropping non-JSON line (${line.length} chars)`);
      return;
    }
    if (!isObject(frame) || typeof frame.id !== "number" || typeof frame.method !== "string") {
      log("warn", `dropping frame without id/method (${line.length} chars)`);
      return;
    }
    const request = frame as RequestFrame;
    dispatch(request).then(
      (result) => {
        if (request.method === "shutdown") {
          if (ended) return;
          ended = true;
          send({ id: request.id, result }, () => options.exit(0));
          return;
        }
        respond(request.id, result);
      },
      (cause) => respondError(request.id, cause),
    );
  };

  const close = async () => {
    if (ended) return;
    await stopSession();
    if (ended) return;
    ended = true;
    options.exit(0);
  };

  return { handleLine, close, fail, log };
}
