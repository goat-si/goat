import type { ModelSelection, ProviderInstanceId } from "@goat2/contracts";
import { createModelSelection } from "@goat2/client/runtime/shared/model";

export * from "@goat2/client/runtime/shared/model";

// Only tests call the functions below, so they stay here instead of shipping in @goat2/client without a caller.
export function pickModelSelection(
  current: ModelSelection | null | undefined,
  instanceId: ProviderInstanceId,
  model: string,
  fallback?: ModelSelection | null,
): ModelSelection {
  if (current?.instanceId === instanceId && current.model === model) return current;
  if (fallback?.instanceId === instanceId && fallback.model === model) return fallback;
  return createModelSelection(instanceId, model);
}

export function applyClaudePromptEffortPrefix(
  text: string,
  effort: string | null | undefined,
): string {
  const trimmed = text.trim();
  if (!trimmed) {
    return trimmed;
  }
  // Prefixing slash commands prevents Claude invocation; command names allow any token without a second slash.
  if (effort !== "ultrathink" || /^\/[^\s/]+(?:\s|$)/u.test(trimmed)) {
    return trimmed;
  }
  if (trimmed.startsWith("Ultrathink:")) {
    return trimmed;
  }
  return `Ultrathink:\n${trimmed}`;
}
