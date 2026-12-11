import type { UsageProviderKind } from "@goat2/contracts";
import { useUniwindTheme } from "../../lib/useUniwindTheme";

export const PROVIDER_ORDER: readonly UsageProviderKind[] = [
  "codex",
  "claude",
  "grok",
  "cursor",
  "opencode",
  "antigravity",
  "pi",
  "omo",
  "muse",
];

export function usageProviderKind(driver: string): UsageProviderKind | null {
  if (driver === "claudeAgent") return "claude";
  return PROVIDER_ORDER.find((kind) => kind === driver) ?? null;
}

export const PROVIDER_LABEL: Record<UsageProviderKind, string> = {
  claude: "Claude Code",
  codex: "Codex",
  grok: "Grok Build",
  cursor: "Cursor",
  opencode: "OpenCode",
  antigravity: "Antigravity",
  pi: "Pi",
  omo: "OmO",
  muse: "Muse Code",
};

export function useProviderColors(): Record<UsageProviderKind, string> {
  const theme = useUniwindTheme();
  return {
    claude: theme["--color-attention"],
    codex: theme["--color-foreground"],
    grok: theme["--color-foreground-secondary"],
    cursor: theme["--color-foreground-muted"],
    opencode: theme["--color-update-foreground"],
    antigravity: theme["--color-pr-merged"],
    pi: theme["--color-status-online"],
    omo: theme["--color-warning-foreground"],
    muse: theme["--color-focus"],
  };
}

export function useUsageMixColors() {
  const theme = useUniwindTheme();
  return {
    input: theme["--color-foreground-muted"],
    cacheRead: theme["--color-subtle-strong"],
    cacheWrite: theme["--color-foreground-secondary"],
    output: theme["--color-foreground"],
    other: theme["--color-foreground-tertiary"],
    standard: theme["--color-border"],
    fast: theme["--color-attention"],
    ultrafast: theme["--color-danger-foreground"],
  };
}
