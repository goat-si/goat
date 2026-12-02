import type { ModelSelection, ServerProviderModel } from "@goat/contracts";
import type * as ProviderAdapter from "@goat/provider-core/server/ProviderAdapter";
import type * as CodexSchema from "effect-codex-app-server/schema";

/** What one Codex turn start is built from. */
export interface CodexTurnStartInput {
  readonly nativeThreadId: string;
  readonly codexInput: ReadonlyArray<CodexSchema.V2TurnStartParams__UserInput>;
  readonly runtimePolicy: ProviderAdapter.ProviderAdapterV2RuntimePolicy;
  readonly modelSelection: ModelSelection;
  readonly models?: ReadonlyArray<ServerProviderModel>;
  readonly hasGoatMcp?: boolean;
  readonly browserToolsAvailable?: boolean;
  readonly deviceToolsAvailable?: boolean;
  /** The managed `cua-driver` MCP server is attached to this thread. */
  readonly computerUse?: boolean;
  readonly screenCode?: boolean;
  /** The installed screen-code SKILL.md the turn's screen entry points to. */
  readonly screenCodeSkillPath?: string | undefined;
  readonly computerUseDeferred?: boolean;
  /** This turn reloaded a conversation Codex held across a server restart. */
  readonly reloadedAfterRestart?: boolean;
  readonly subscriptionSharing?: boolean;
  readonly memoryContext?: ProviderAdapter.ProviderAdapterV2TurnInput["memoryContext"];
  readonly clearMemoryContext?: boolean;
  /** What the thread's MCP Apps want the agent to know (`ui/update-model-context`). */
  readonly appContext?: ProviderAdapter.ProviderAdapterV2TurnInput["appContext"];
  /** The user's `model_reasoning_summary` from the Codex config, when set. */
  readonly configuredReasoningSummary?: CodexSchema.V2TurnStartParams__ReasoningSummary;
  /** Set only for a model that offers Cyber Access; custom models never do. */
  readonly cyberAccess?: { readonly defaultProgram: string | undefined } | undefined;
}
