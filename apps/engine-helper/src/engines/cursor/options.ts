import type { AgentOptions, McpServerConfig, ModelSelection as SdkModelSelection } from "@cursor/sdk";
import type { ProviderOptionDescriptor, ServerProviderModel } from "@goat2/contracts-rs";
import type { InitializeParams } from "../../protocol.ts";
import { knownRuntimeMode } from "../../runtimeMode.ts";
export { redactableExternalMcpSecrets } from "../../redact.ts";

// v1 packages/shared/src/model.ts:292-320 getProviderOptionCurrentValue, for dispatch (no reported selection).
function currentValue(descriptor: ProviderOptionDescriptor): string | boolean | undefined {
  if (descriptor.type === "boolean") return descriptor.currentValue;
  return descriptor.currentValue || descriptor.options.find((option) => option.isDefault)?.id;
}

// v1 sdkModel.ts:8-17, 79-106: explicit values are forwarded even without a catalog; with the model's
// catalog entry, every unset option gets its current value and Fast stays off until the user picks it
// (some Cursor plans reject runs that leave a catalog parameter unset, and Cursor's own default is Fast on).
export function cursorSdkModelSelection(selection: InitializeParams["modelSelection"], models: ReadonlyArray<ServerProviderModel> = []): SdkModelSelection {
  const explicit = selection.options ?? [];
  const descriptors = models.find((model) => model.slug === selection.model)?.capabilities?.optionDescriptors ?? [];
  const defaults = descriptors.flatMap((descriptor) => {
    if (explicit.some((option) => option.id === descriptor.id)) return [];
    const value = descriptor.id === "fastMode" ? false : currentValue(descriptor);
    return value === undefined ? [] : [{ id: descriptor.id, value }];
  });
  const params = [...explicit, ...defaults].map((option) => ({
    id: ({ contextWindow: "context", fastMode: "fast" } as Record<string, string>)[option.id] ?? option.id,
    value: String(option.value),
  }));
  return { id: selection.model === "auto" ? "default" : selection.model, ...(params.length ? { params } : {}) };
}

// v1 agentOptions.ts:15-44, 46-65, 67-96, 105-141 & provider-core/src/server/goatMcpServers.ts:5-17.
export function cursorMcpServers(params: InitializeParams): Record<string, McpServerConfig> | undefined {
  const servers: Record<string, McpServerConfig> = {};
  for (const server of params.externalMcpServers ?? []) {
    if (server.providerName.toLowerCase() === "goat") continue;
    servers[server.providerName] =
      server.transport === "stdio"
        ? { type: "stdio", command: server.command, args: [...server.args], env: { ...server.env } }
        : { type: "http", url: server.url, headers: { ...server.headers } };
  }
  if (params.mcp !== null) {
    // Built-in "goat" is assigned LAST so it always wins over any external entry.
    servers["goat"] = {
      type: "http",
      url: params.mcp.url,
      headers: { Authorization: `Bearer ${params.mcp.bearerToken}` },
    };
  }
  return Object.keys(servers).length === 0 ? undefined : servers;
}

/**
 * Cursor can drop its `task` tool but has no concurrency cap, so a limit of zero
 * switches native subagents off and any other limit leaves them uncapped.
 * Mirrors v1 `packages/v1/provider-cursor/src/server/agentOptions.ts:78-84`.
 */
export const cursorSubagentsDisabled = (
  params: Pick<InitializeParams, "nativeSubagentLimit">,
): boolean => params.nativeSubagentLimit === 0;

export function cursorAgentMode(
  interactionMode: InitializeParams["interactionMode"],
): "plan" | "agent" {
  return interactionMode === "plan" ? "plan" : "agent";
}

export function makeCursorAgentOptions(params: InitializeParams, apiKey?: string): AgentOptions {
  const runtimeMode = knownRuntimeMode(params.runtimeMode);
  const autoReview = runtimeMode === "approval-required" || runtimeMode === "auto";
  const sandboxEnabled = runtimeMode !== "full-access" && !(process.platform === "win32" && autoReview);
  const settingSources = ["user", "team", "mdm", "plugins"] as const;
  const mcpServers = cursorMcpServers(params);
  return {
    model: cursorSdkModelSelection(params.modelSelection),
    name: `GOAT ${params.threadId}`,
    mode: cursorAgentMode(params.interactionMode),
    ...(apiKey === undefined ? {} : { apiKey }),
    ...(cursorSubagentsDisabled(params) ? { disallowedTools: ["task"] } : {}),
    local: {
      // Do not pass params.skills.skillDirs into local.dirs: Cursor treats local.dirs as
      // multi-root workspace folders (widening write scope) and does not scan <dataDir>/builtin-skills.
      cwd: params.cwd,
      autoReview,
      settingSources: runtimeMode === "full-access" && !sandboxEnabled && !autoReview
        ? ["project", ...settingSources] : [...settingSources],
      sandboxOptions: { enabled: sandboxEnabled },
      enableAgentRetries: true,
    },
    ...(mcpServers === undefined ? {} : { mcpServers }),
  };
}
