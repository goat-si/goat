// Moved to @goat2/client (Cut 2A): the web seam imports it from there; v1 callers keep this path.
export * from "@goat2/client/claude-compaction";

// Only v1 tests call these, so they stay with v1 instead of shipping in @goat2/client without a caller.
export function formatClaudeResumeCompactionQuestion(input: {
  readonly ageMinutes: number;
  readonly estimatedTokens: number;
}): string {
  const ageLabel =
    input.ageMinutes >= 60
      ? `${Math.floor(input.ageMinutes / 60)}h ${input.ageMinutes % 60}m`
      : `${input.ageMinutes}m`;
  return `This session is ${ageLabel} old and uses ${input.estimatedTokens.toLocaleString("en-US")} tokens. Compact it before continuing?`;
}
