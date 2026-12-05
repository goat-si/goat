// The seam every SDK engine implements inside the helper.
import type { ProviderAuthMethod, ProviderAuthState } from "@goat2/contracts-rs";
import type {
  AuthCancelParams,
  AuthStartParams,
  AuthTargetParams,
  EngineEvent,
  EngineInput,
  GenerateTextParams,
  Instructions,
  GenerateTextResult,
  InitializeParams,
  LogLevel,
  ProbeParams,
  ProbeResult,
  RequestAnswer,
  SteerResult,
  TurnSettings,
  TurnStartResult,
} from "./protocol.ts";

/** What an engine may do towards the host. */
export interface EngineHost {
  emit(event: EngineEvent): void;
  log(level: LogLevel, message: string): void;
  /** The engine is gone for good (process died, SDK closed). Emits `exited` and ends the helper. */
  fail(reason: string): void;
  /** ISO-8601 now; injectable for tests. */
  now(): string;
}

/** One live engine session for one GOAT thread. */
export interface EngineSession {
  /** The engine's own session id (Cursor agent id, OpenCode session id, Muse thread id). */
  readonly engineRef: string;
  /**
   * True when the engine takes back, on its next start, accepted steers still waiting in its inbox
   * (OpenCode 2 cancels GOAT steers left in its durable inbox on resume). If the helper dies, the
   * Rust driver reports every accepted steer without steer_updated as SteerUpdated Cancelled
   * before Exited, so the host requeues it. That includes a steer the engine delivered just before
   * the helper died, whose steer_updated was not yet written: it is in the session history and a
   * requeue can repeat it, so engines write steer_updated as soon as they see a delivery.
   * Otherwise an accepted steer without steer_updated counts as read.
   */
  readonly unreadSteersCancelledOnExit?: boolean;
  startTurn(inputs: ReadonlyArray<EngineInput>, settings: TurnSettings): Promise<TurnStartResult>;
  steer(turnId: string, inputs: ReadonlyArray<EngineInput>): Promise<SteerResult>;
  interrupt(turnId: string): Promise<void>;
  answerRequest(key: string, answer: RequestAnswer): Promise<void>;
  /**
   * Change model or runtime mode inside the running session. The host calls it only when the
   * engine's capabilities allow an in-session switch. Engines without it answer `unsupported`.
   */
  setConfig?(settings: TurnSettings): Promise<void>;
  /**
   * Run a continuation this session offered with continuation_requested. Engines without it, or
   * that no longer hold the key, answer declined; the host then drops the input.
   */
  startContinuation?(key: string, inputs: ReadonlyArray<EngineInput>, settings: TurnSettings): Promise<TurnStartResult>;
  /**
   * session.withdraw_memory (P0-01.8, GOAT 1 #3973): replace every copy of GOAT's instructions this
   * session keeps for later provider calls (held for the next prompt, or server state the provider
   * reads on its own) with `instructions`, built without GOAT memory; null means none. Resolve
   * once the replacement is in place; reject when it could not be (the host then stops the
   * session). Instructions already sent stay in the provider's history: the host restarts the
   * session before its next turn.
   */
  withdrawMemory(instructions: Instructions | null): Promise<void>;
  shutdown(): Promise<void>;
}

export interface EngineModule {
  start(params: InitializeParams, host: EngineHost): Promise<EngineSession>;
  /** Install, version, sign-in and models without starting a session (v1 provider status probe). */
  probe?(params: ProbeParams, host: EngineHost): Promise<ProbeResult>;
  /** Sign-in methods advertised by this engine (v1 providerAuth.*). */
  authMethods?(params: AuthTargetParams, host: EngineHost): Promise<ReadonlyArray<ProviderAuthMethod>>;
  /** Start a sign-in flow; later phases stream as `auth_state` events. */
  authStart?(params: AuthStartParams, host: EngineHost): Promise<ProviderAuthState>;
  /** Cancel an in-flight sign-in flow. */
  authCancel?(params: AuthCancelParams, host: EngineHost): Promise<ProviderAuthState>;
  /** Clear stored sign-in credentials for an instance. */
  authLogout?(params: AuthTargetParams, host: EngineHost): Promise<ProviderAuthState>;
  /** One-shot structured JSON generation without tools or workspace mutation. */
  generateText?(params: GenerateTextParams, host: EngineHost, signal: AbortSignal): Promise<GenerateTextResult>;
}
