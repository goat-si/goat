// Wire types for the engine-helper stdio protocol. See ../PROTOCOL.md.
import type {
  ChatAttachment,
  ContentStreamKind,
  ItemId,
  ModelSelection,
  ProviderAuthMethod,
  ProviderAuthState,
  ProviderCapabilities,
  ProviderProbeResult,
  ProviderUsageSnapshot,
  RequestOutcome,
  RuntimeMode,
  ThreadTokenUsageSnapshot,
  TurnItemKnown,
} from "@goat2/contracts-rs";
import type { ProviderSkill, ProviderSlashCommand } from "./catalog.ts";
import type { SpeechBackendMode, SpeechBridgeEvent, SpeechFeedResult } from "./speech/index.ts";

export const PROTOCOL_VERSION = 1;

export const ENGINE_KINDS = ["cursor", "opencode", "muse", "fake"] as const;
export type EngineKind = (typeof ENGINE_KINDS)[number];

export type JsonObject = { [key: string]: unknown };

export interface McpEndpoint {
  readonly url: string;
  readonly bearerToken: string;
}

export type ExternalMcpServer =
  | {
      readonly name: string;
      readonly providerName: string;
      readonly transport: "stdio";
      readonly command: string;
      readonly args: ReadonlyArray<string>;
      readonly env: Readonly<Record<string, string>>;
    }
  | {
      readonly name: string;
      readonly providerName: string;
      readonly transport: "http";
      readonly url: string;
      readonly headers: Readonly<Record<string, string>>;
    };

export interface LaunchSpec {
  readonly binary?: string | null;
  readonly args?: ReadonlyArray<string>;
  readonly env?: Readonly<Record<string, string>>;
}

/** goat2-engine-api `Instructions`: text GOAT adds to the engine's own instructions. */
export interface Instructions {
  /** Appended to the engine's system prompt. */
  readonly appendSystemPrompt?: string | null;
  /** Put before the first user message of a new session, for engines without a system slot. */
  readonly firstMessagePreamble?: string | null;
}

/** goat2-engine-api `SessionSkills`: host-resolved skill roots and materialized built-in skill paths. */
export interface InitializeSkills {
  readonly skillDirs?: ReadonlyArray<string>;
  readonly builtInSkills?: ReadonlyArray<string>;
  readonly screenCodeSkillPath?: string | null;
  readonly browserSkillPath?: string | null;
  readonly computerUseSkillPath?: string | null;
}

export interface InitializeParams {
  readonly protocol: number;
  readonly engine: EngineKind;
  readonly threadId: string;
  readonly cwd: string;
  readonly resume: string | null;
  readonly modelSelection: ModelSelection;
  readonly runtimeMode: RuntimeMode;
  readonly mcp: McpEndpoint | null;
  readonly instructions: Instructions | null;
  readonly launch: LaunchSpec | null;
  /** Provider instance id (optional; defaults to modelSelection.instanceId or engine kind). */
  readonly instanceId?: string | null;
  /** Private file path for instance-scoped stored credentials (e.g. Cursor OAuth). */
  readonly credentialPath?: string | null;
  /** User-configured external MCP servers resolved by the host for this session. */
  readonly externalMcpServers?: ReadonlyArray<ExternalMcpServer>;
  /** Native subagent concurrency limit (`0` disables provider-native subagents). */
  readonly nativeSubagentLimit?: number | null;
  /** Optional interaction mode (`"plan"` or `"default"`) for engines that support plan mode. */
  readonly interactionMode?: "default" | "plan" | null;
  /** Optional external server URL (e.g. OpenCode external-server mode). */
  readonly serverUrl?: string | null;
  /** Optional external server password (secret; never logged). */
  readonly serverPassword?: string | null;
  /** Optional host-resolved skills configuration (readable skill dirs and built-in skill paths). */
  readonly skills?: InitializeSkills | null;
}

/** `probe`: install, version, sign-in state and models without a session. */
export interface ProbeParams {
  readonly protocol: number;
  readonly engine: EngineKind;
  readonly cwd: string | null;
  readonly launch: LaunchSpec | null;
  /** Provider instance id (optional; defaults to engine kind). */
  readonly instanceId?: string | null;
  /** Private file path for instance-scoped stored credentials (e.g. Cursor OAuth). */
  readonly credentialPath?: string | null;
  /** Optional external server URL (e.g. OpenCode external-server mode). */
  readonly serverUrl?: string | null;
  /** Optional external server password (secret; never logged). */
  readonly serverPassword?: string | null;
}

/** `generate_text`: one-shot structured JSON generation outside any session, without tools. */
export interface GenerateTextParams {
  readonly protocol: number;
  readonly engine: EngineKind;
  readonly model: string;
  readonly reasoningEffort: string | null;
  readonly prompt: string;
  readonly outputSchema: unknown;
  readonly cwd: string;
  readonly timeoutMs: number;
  readonly launch: LaunchSpec | null;
  /** Provider instance id (optional; defaults to engine kind). */
  readonly instanceId?: string | null;
  /** Private file path for instance-scoped stored credentials (e.g. Cursor OAuth). */
  readonly credentialPath?: string | null;
  /** Optional external server URL (e.g. OpenCode external-server mode). */
  readonly serverUrl?: string | null;
  /** Optional external server password (secret; never logged). */
  readonly serverPassword?: string | null;
}

export interface GenerateTextResult {
  readonly value: unknown;
}

/** Common target parameters for `auth.methods`, `auth.start`, `auth.cancel`, `auth.logout`. */
export interface AuthTargetParams {
  readonly protocol: number;
  readonly engine: EngineKind;
  readonly instanceId: string;
  readonly credentialPath: string | null;
  readonly launch: LaunchSpec | null;
}

export interface AuthStartParams extends AuthTargetParams {
  readonly methodId?: string | null;
  readonly flowId: string;
}

export interface AuthCancelParams extends AuthTargetParams {
  readonly flowId: string;
}

export interface AuthMethodsResult {
  readonly methods: ReadonlyArray<ProviderAuthMethod>;
}

/**
 * goat2-contracts `ProviderProbeResult` (v1 ServerProvider subset), plus optional capabilities
 * the engine selected (e.g. OpenCode's generation) and optional usage-limits update
 * (`usage` -> Snapshot, `usageClear: true` -> Clear, both absent -> Unchanged), plus the engine's
 * skills and slash commands (see ./catalog.ts `ProbeCatalog`; absent = not reported).
 */
export type ProbeResult = Omit<ProviderProbeResult, "skills" | "slashCommands"> & {
  readonly capabilities?: ProviderCapabilities | null;
  readonly usage?: ProviderUsageSnapshot | null;
  readonly usageClear?: boolean;
  readonly skills?: ReadonlyArray<ProviderSkill>;
  readonly slashCommands?: ReadonlyArray<ProviderSlashCommand>;
  readonly catalogError?: string;
};

export interface EngineInput {
  readonly inputId: string;
  readonly text: string;
  /** Each attachment carries the absolute `path` of its saved file, or null when the host could not find it. */
  readonly attachments: ReadonlyArray<ChatAttachment & { readonly path?: string | null }>;
}

/**
 * session.withdraw_memory (P0-01.8, GOAT 1 #3973): memory went off, or the thread's memory ceiling
 * changed, after the session started with GOAT memory in its instructions. instructions: the
 * session's instructions built without memory; null (or absent) means none at all.
 */
export interface WithdrawMemoryParams {
  readonly instructions?: Instructions | null;
}

export interface TurnSettings {
  readonly modelSelection: ModelSelection;
  readonly runtimeMode: RuntimeMode;
  readonly interactionMode?: "default" | "plan" | null;
}

export type TurnStartResult =
  | { readonly status: "accepted"; readonly turnId: string }
  | { readonly status: "declined" | "refused_unowned" | "unknown"; readonly reason: string };

export type SteerResult =
  | { readonly status: "accepted" }
  | { readonly status: "declined" | "refused_unowned" | "unknown"; readonly reason: string };

export interface RequestAnswer {
  readonly outcome: RequestOutcome;
  readonly text?: string | null;
  readonly answers?: JsonObject | null;
}

type DistributiveOmit<T, K extends PropertyKey> = T extends unknown ? Omit<T, K> : never;

/** A TurnItem as the helper emits it; the Rust driver fills the omitted fields. */
export type HelperItem = DistributiveOmit<
  TurnItemKnown,
  "threadId" | "runId" | "ordinal" | "providerThreadId"
>;

export type TurnOutcome =
  | { readonly type: "done" }
  | { readonly type: "failed"; readonly reason: string }
  | { readonly type: "interrupted" };

export interface SpeechStartParams {
  readonly sessionId: string;
  readonly sampleRateHz?: number;
  readonly locale?: string;
}

export interface SpeechStartResult {
  readonly sessionId: string;
  readonly activeMode: SpeechBackendMode;
  readonly maxBufferedBytes: number;
}

export interface SpeechFeedParams {
  readonly sessionId: string;
  readonly audioBase64: string;
}

export type SpeechFeedResponse = SpeechFeedResult;

export interface SpeechSessionParams {
  readonly sessionId: string;
}

export interface SpeechFinishResult {
  readonly sessionId: string;
  readonly text: string;
  readonly activeMode: SpeechBackendMode;
  readonly fallbackActive: boolean;
}

export interface SpeechCancelResult {
  readonly sessionId: string;
  readonly cancelled: true;
}

export type SpeechStatusResult =
  | {
      readonly available: false;
      readonly state: "unavailable";
      readonly reason: string;
      readonly activeSessions: 0;
    }
  | {
      readonly available: true;
      readonly state: "ready";
      readonly activeMode: SpeechBackendMode;
      readonly fallbackActive: boolean;
      readonly activeSessions: number;
      readonly maxBufferedBytes: number;
    };

export type RequestKind = "approval" | "question" | "signin";

export type EngineEvent =
  | { readonly type: "text_delta"; readonly turnId: string; readonly itemId: ItemId; readonly text: string }
  | {
      readonly type: "content_delta";
      readonly turnId: string;
      readonly itemId: ItemId;
      readonly streamKind: ContentStreamKind;
      readonly text: string;
    }
  | {
      readonly type: "item_completed";
      readonly turnId: string;
      readonly item: HelperItem;
      readonly locator: { readonly turnId: string; readonly itemId: string } | null;
    }
  | {
      readonly type: "request_opened";
      readonly turnId: string;
      readonly key: string;
      readonly itemId: ItemId | null;
      readonly kind: RequestKind;
      readonly summary: string;
      readonly item: HelperItem | null;
    }
  | { readonly type: "request_closed"; readonly key: string }
  | {
      /** A request outside any GOAT turn (v1 runless child approval, Pi dialog); lives until answered or closed. */
      readonly type: "session_request_opened";
      readonly key: string;
      readonly itemId: ItemId | null;
      readonly kind: RequestKind;
      readonly summary: string;
      readonly item: HelperItem | null;
    }
  | { readonly type: "continuation_requested"; readonly key: string; readonly text: string }
  | { readonly type: "continuation_withdrawn"; readonly key: string }
  | {
      readonly type: "auth_required";
      readonly turnId: string | null;
      readonly url: string | null;
      readonly message: string;
      /** Engine handle the host answers with request.answer (accepted/declined); null when none. */
      readonly key?: string | null;
    }
  | { readonly type: "auth_state"; readonly state: ProviderAuthState }
  | { readonly type: "token_usage"; readonly turnId: string | null; readonly usage: ThreadTokenUsageSnapshot }
  | { readonly type: "provider_usage"; readonly usage: ProviderUsageSnapshot }
  | {
      readonly type: "subagent_update";
      readonly turnId: string | null;
      readonly subagentId: string;
      readonly status: HelperItem["status"];
      readonly title: string | null;
      readonly progress: string | null;
    }
  | { readonly type: "turn_finished"; readonly turnId: string; readonly outcome: TurnOutcome }
  | {
      readonly type: "steer_updated";
      readonly turnId: string;
      readonly inputIds: ReadonlyArray<string>;
      readonly status: { readonly type: "completed" } | { readonly type: "cancelled"; readonly reason: string };
    }
  | { readonly type: "speech_event"; readonly event: SpeechBridgeEvent }
  | { readonly type: "exited"; readonly reason: string };

export type ErrorCode = "bad_request" | "unavailable" | "start_failed" | "unsupported" | "transport" | "refused";

export class HelperError extends Error {
  readonly code: ErrorCode;
  constructor(code: ErrorCode, message: string) {
    super(message);
    this.name = "HelperError";
    this.code = code;
  }
}

export type LogLevel = "debug" | "info" | "warn" | "error";
