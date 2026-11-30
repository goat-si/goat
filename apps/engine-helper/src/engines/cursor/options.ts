import type { AgentOptions, McpServerConfig, ModelSelection as SdkModelSelection } from "@cursor/sdk";
import type { ProviderOptionDescriptor, ServerProviderModel } from "@goat2/contracts-rs";
import type { ExternalMcpServer, InitializeParams } from "../../protocol.ts";
import { knownRuntimeMode } from "../../runtimeMode.ts";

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

const SECRET_ENV_NAME = /token|secret|passw|session|cookie|credential|authoriz|^auth$|api[-_]?key|csrf|xsrf|otp|cvc|cvv/i;
const MIN_REDACTABLE_SECRET_LEN = 8;

/** Non-poisoning external MCP secret values for Cursor's output redactor (mirrors goat2-engine-api). */
export function redactableExternalMcpSecrets(servers: ReadonlyArray<ExternalMcpServer> | undefined): string[] {
  const out: string[] = [];
  for (const server of servers ?? []) {
    if (server.transport === "http") {
      for (const value of Object.values(server.headers)) {
        if (value.trim().length >= MIN_REDACTABLE_SECRET_LEN) out.push(value);
      }
    } else {
      for (const [key, value] of Object.entries(server.env)) {
        if (value.trim().length >= MIN_REDACTABLE_SECRET_LEN && SECRET_ENV_NAME.test(key)) {
          out.push(value);
        }
      }
    }
  }
  return out;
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

export function makeCursorAgentOptions(params: InitializeParams, apiKey?: string): AgentOptions {
  const runtimeMode = knownRuntimeMode(params.runtimeMode);
  const autoReview = runtimeMode === "approval-required" || runtimeMode === "auto";
  const sandboxEnabled = runtimeMode !== "full-access" && !(process.platform === "win32" && autoReview);
  const settingSources = ["user", "team", "mdm", "plugins"] as const;
  const mcpServers = cursorMcpServers(params);
  return {
    model: cursorSdkModelSelection(params.modelSelection),
    name: `GOAT ${params.threadId}`,
    mode: "agent",
    ...(apiKey === undefined ? {} : { apiKey }),
    local: {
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
