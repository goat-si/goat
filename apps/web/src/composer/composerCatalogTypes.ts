// Shared TypeScript contract types for the GOAT 2 unified $ / @ composer (G37 + D-2026-12-01-Q).
// View model for the host reads (`rescan_global_skills` multi-root inventory / `list_desktop_apps`) while staying
// strictly under apps/web/** with graceful fallback for older hosts.

export type SkillSourceKind =
  | "workspace"
  | "goat"
  | "antigravity"
  | "codex"
  | "claude"
  | "agents"
  | "builtIn";

export interface MentionLatchRecord {
  /** Decayed latch strength `u` in [0, 10]. */
  readonly u: number;
  /** Epoch ms when `u` was last updated. */
  readonly updatedAt: number;
}

export interface MentionUsageMetadata {
  /** Pick timestamps (epoch ms) recorded for this item. */
  readonly pickTimestamps?: ReadonlyArray<number> | undefined;
  /** Most recent pick timestamp (epoch ms). */
  readonly lastUsedAt?: number | undefined;
  /** Learned query latches keyed by folded query (<= 32 chars). */
  readonly latches?: Readonly<Record<string, MentionLatchRecord>> | undefined;
}

export interface ComposerSkillEntry {
  readonly pickBehavior?: "provider-text" | "skill-chip" | undefined;
  readonly name: string;
  readonly displayName?: string | undefined;
  readonly description?: string | undefined;
  readonly source: SkillSourceKind;
  readonly path: string;
  readonly realpath?: string | undefined;
  readonly contentHash?: string | undefined;
  readonly aliases?: ReadonlyArray<string> | undefined;
  readonly pluginName?: string | undefined;
  readonly alsoIn?: ReadonlyArray<SkillSourceKind> | undefined;
  readonly shadowed?: ReadonlyArray<SkillSourceKind> | undefined;
  readonly usage?: MentionUsageMetadata | undefined;
}

export interface ComposerSkillCatalog {
  readonly cwd?: string | undefined;
  readonly skills: ReadonlyArray<ComposerSkillEntry>;
  readonly roots?: ReadonlyArray<string> | undefined;
}

export interface CuWindow {
  readonly windowId: string;
  readonly title: string;
  readonly onScreen?: boolean | undefined;
  readonly lastFocusedAt?: number | undefined;
}

export interface CuApp {
  readonly bundleId: string;
  readonly name: string;
  readonly bundlePath?: string | undefined;
  readonly iconUrl?: string | undefined;
  readonly localizedName?: string | undefined;
  readonly aliases?: ReadonlyArray<string> | undefined;
  readonly running: boolean;
  readonly frontmostBeforeGoat?: boolean | undefined;
  readonly hidden?: boolean | undefined;
  readonly alwaysAllowed?: boolean | undefined;
  readonly lastUsedAt?: number | undefined;
  readonly useCount?: number | undefined;
  readonly windows?: ReadonlyArray<CuWindow> | undefined;
  readonly usage?: MentionUsageMetadata | undefined;
}

export interface ComputerUseTargets {
  readonly status: "available" | "unavailable";
  readonly reason?: string | undefined;
  readonly settingsAction?: string | undefined;
  readonly apps: ReadonlyArray<CuApp>;
  readonly truncated?: boolean | undefined;
}

export const SKILL_SOURCE_LABELS: Readonly<Record<SkillSourceKind, string>> = {
  workspace: "Workspace",
  goat: "GOAT",
  antigravity: "Antigravity",
  codex: "Codex",
  claude: "Claude",
  agents: "Agents",
  builtIn: "Built in",
};

export function extractBundleIdAlias(bundleId: string): string | null {
  const trimmed = bundleId.trim();
  if (!trimmed) return null;
  const lastDot = trimmed.lastIndexOf(".");
  const segment = lastDot >= 0 ? trimmed.slice(lastDot + 1) : trimmed;
  return segment.length > 0 ? segment : null;
}
