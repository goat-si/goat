// Codecs mapping the host wire onto the unified `$` / `@` composer catalog (G37 + D-2026-12-01-Q):
// `rescan_global_skills` with `threadId`/`cwd`/`includeBuiltIn` answers the multi-root `globalSkills`
// inventory (`source`, `slug`) behind `$`, and zero-prompt `list_desktop_apps` answers `desktopApps`
// behind `@` Computer Use targets. Older hosts degrade to "unsupported" instead of failing.
// Shared by the web and the phone; pure, no DOM or React.
import type {
  CommandError,
  DesktopAppsListing,
  DesktopAppsUnavailableReason,
  GlobalSkillEntry,
  SkillSource,
} from "@goat2/contracts-rs";

// The composer catalog shapes.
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
  /** Canonical harness identifier. Harnesses without their own source kind travel as `agents` plus this. */
  readonly harnessId?: string | undefined;
  readonly alsoInHarnesses?: ReadonlyArray<string> | undefined;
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

export type ComposerSkillCatalogAnswer =
  | { readonly ok: true; readonly value: ComposerSkillCatalog }
  | { readonly ok: false; readonly unsupported: boolean; readonly error?: CommandError | undefined };

export type ComputerUseTargetsAnswer =
  | { readonly ok: true; readonly value: ComputerUseTargets }
  | { readonly ok: false; readonly unsupported: boolean; readonly error?: CommandError | undefined };

const VALID_SKILL_SOURCES: ReadonlySet<string> = new Set<SkillSourceKind>([
  "workspace",
  "goat",
  "antigravity",
  "codex",
  "claude",
  "agents",
  "builtIn",
]);

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

/** Null only when no source is named: a kind added by a newer host reads as `agents`, so its skills stay listed. */
function normalizeSkillSource(value: unknown): SkillSourceKind | null {
  if (typeof value !== "string" || value.trim().length === 0) return null;
  if (VALID_SKILL_SOURCES.has(value)) return value as SkillSourceKind;
  const lower = value.toLowerCase();
  if (lower === "builtin" || lower === "built_in" || lower === "built-in") return "builtIn";
  if (VALID_SKILL_SOURCES.has(lower)) return lower as SkillSourceKind;
  return "agents";
}

const toWireSkillSource = (source: SkillSourceKind): SkillSource => (source === "builtIn" ? "builtin" : source);

/** `normalizeSkillSource` in the wire spelling. */
export function parseWireSkillSource(value: unknown): SkillSource | null {
  const source = normalizeSkillSource(value);
  return source === null ? null : toWireSkillSource(source);
}

function nonEmptyString(value: unknown): string | undefined {
  return typeof value === "string" && value.trim().length > 0 ? value : undefined;
}

function parseNonEmptyStringList(value: unknown): string[] {
  if (!Array.isArray(value)) return [];
  const seen = new Set<string>();
  const out: string[] = [];
  for (const item of value) {
    const str = nonEmptyString(item)?.trim();
    if (!str) continue;
    const key = str.toLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(str);
  }
  return out;
}

const MAX_HARNESS_ID_LENGTH = 64;
const MAX_HARNESS_IDS = 32;

export function parseHarnessId(value: unknown): string | undefined {
  const id = nonEmptyString(value)?.trim();
  return id !== undefined && id.length <= MAX_HARNESS_ID_LENGTH ? id : undefined;
}

/** Harness id lists as one, in first-seen order: at most 32 valid ids, without repeats or the excluded id. */
export function mergeHarnessIds(exclude: string | undefined, ...lists: ReadonlyArray<unknown>): string[] {
  const seen = new Set<string>(exclude === undefined ? [] : [exclude.toLowerCase()]);
  const out: string[] = [];
  for (const list of lists) {
    if (!Array.isArray(list)) continue;
    for (const item of list) {
      if (out.length === MAX_HARNESS_IDS) return out;
      const id = parseHarnessId(item);
      if (id === undefined || seen.has(id.toLowerCase())) continue;
      seen.add(id.toLowerCase());
      out.push(id);
    }
  }
  return out;
}

function parseSkillSourceList(value: unknown, excludeSource: SkillSourceKind): SkillSourceKind[] {
  if (!Array.isArray(value)) return [];
  const seen = new Set<SkillSourceKind>();
  const out: SkillSourceKind[] = [];
  for (const item of value) {
    const normalized = normalizeSkillSource(item);
    if (!normalized || normalized === excludeSource || seen.has(normalized)) continue;
    seen.add(normalized);
    out.push(normalized);
  }
  return out;
}

/** Two alias lists as one: trimmed, without blanks, and without a second spelling that differs only in case. */
export function mergeSkillAliases(
  first: ReadonlyArray<string> | undefined,
  second: ReadonlyArray<string> | undefined,
): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const list of [first, second]) {
    if (!list) continue;
    for (const raw of list) {
      const trimmed = raw.trim();
      if (!trimmed) continue;
      const key = trimmed.toLowerCase();
      if (seen.has(key)) continue;
      seen.add(key);
      out.push(trimmed);
    }
  }
  return out;
}

/** Source lists as one, in first-seen order, without the excluded source. */
export function mergeSkillSources(
  exclude: SkillSourceKind,
  ...lists: ReadonlyArray<ReadonlyArray<SkillSourceKind> | undefined>
): SkillSourceKind[] {
  const seen = new Set<SkillSourceKind>();
  const out: SkillSourceKind[] = [];
  for (const list of lists) {
    if (!list) continue;
    for (const src of list) {
      if (src === exclude || seen.has(src)) continue;
      seen.add(src);
      out.push(src);
    }
  }
  return out;
}

function mergeDuplicateSkillEntry(
  first: ComposerSkillEntry,
  second: ComposerSkillEntry,
): ComposerSkillEntry {
  const extraSource = second.source !== first.source ? [second.source] : undefined;
  const aliases = mergeSkillAliases(first.aliases, second.aliases);
  const alsoIn = mergeSkillSources(first.source, first.alsoIn, second.alsoIn, extraSource);
  const shadowed = mergeSkillSources(
    first.source,
    first.shadowed,
    second.shadowed,
    first.alsoIn,
    second.alsoIn,
    extraSource,
  );
  const displayName = first.displayName ?? second.displayName;
  const description = first.description ?? second.description;
  const realpath = first.realpath ?? second.realpath;
  const contentHash = first.contentHash ?? second.contentHash;
  const pluginName = first.pluginName ?? second.pluginName;
  const harnessId = first.harnessId ?? (second.source === first.source ? second.harnessId : undefined);
  const alsoInHarnesses = mergeHarnessIds(harnessId, first.alsoInHarnesses, second.alsoInHarnesses, [second.harnessId]);
  return {
    ...first,
    ...(displayName !== undefined ? { displayName } : {}),
    ...(description !== undefined ? { description } : {}),
    ...(realpath !== undefined ? { realpath } : {}),
    ...(contentHash !== undefined ? { contentHash } : {}),
    ...(pluginName !== undefined ? { pluginName } : {}),
    ...(aliases.length > 0 ? { aliases } : {}),
    ...(alsoIn.length > 0 ? { alsoIn } : {}),
    ...(harnessId !== undefined ? { harnessId } : {}),
    ...(alsoInHarnesses.length > 0 ? { alsoInHarnesses } : {}),
    ...(shadowed.length > 0 ? { shadowed } : {}),
  };
}

/** One `GlobalSkillEntry`; disabled and model-only (`userInvocable: false`) skills never reach `$`. */
function parseSkillEntry(value: unknown): ComposerSkillEntry | null {
  if (!isRecord(value)) return null;
  if (value.enabled === false || value.userInvocable === false) return null;
  // `slug` is the exact `$` token the send path resolves; hosts before it only send `name`.
  const token = nonEmptyString(value.slug) ?? nonEmptyString(value.name);
  if (!token) return null;
  const source = normalizeSkillSource(value.source) ?? normalizeSkillSource(value.scope);
  if (!source) return null;
  const displayName = nonEmptyString(value.displayName);
  const description = nonEmptyString(value.description);
  const realpath = nonEmptyString(value.realpath);
  const contentHash = nonEmptyString(value.contentHash);
  const pluginName = nonEmptyString(value.pluginName);
  const aliases = parseNonEmptyStringList(value.aliases);
  const alsoIn = parseSkillSourceList(value.alsoIn, source);
  const harnessId = parseHarnessId(value.harnessId);
  const alsoInHarnesses = mergeHarnessIds(harnessId, value.alsoInHarnesses);
  const shadowed = mergeSkillSources(source, parseSkillSourceList(value.shadowed, source), alsoIn);
  return {
    pickBehavior: "skill-chip",
    name: token,
    ...(displayName !== undefined ? { displayName } : {}),
    ...(description !== undefined ? { description } : {}),
    source,
    path: typeof value.path === "string" ? value.path : "",
    ...(realpath !== undefined ? { realpath } : {}),
    ...(contentHash !== undefined ? { contentHash } : {}),
    ...(aliases.length > 0 ? { aliases } : {}),
    ...(pluginName !== undefined ? { pluginName } : {}),
    ...(alsoIn.length > 0 ? { alsoIn } : {}),
    ...(harnessId !== undefined ? { harnessId } : {}),
    ...(alsoInHarnesses.length > 0 ? { alsoInHarnesses } : {}),
    ...(shadowed.length > 0 ? { shadowed } : {}),
  };
}

/**
 * Maps a `rescan_global_skills` result (`{ globalSkills: GlobalSkillsInventory }`) onto the composer
 * catalog. Preserves same-named skills across different harnesses (e.g. Antigravity vs Codex);
 * collapses only exact physical duplicates (same non-empty `realpath`) or same `(source, harnessId, name)`, ignoring case.
 */
export function parseComposerSkillCatalog(value: unknown, cwd?: string | null): ComposerSkillCatalog | null {
  if (!isRecord(value)) return null;
  const inventory = isRecord(value.globalSkills) ? value.globalSkills : value;
  if (!Array.isArray(inventory.skills)) return null;
  const skills: ComposerSkillEntry[] = [];
  const indexByRealpath = new Map<string, number>();
  const indexBySourceName = new Map<string, number>();
  for (const item of inventory.skills) {
    const parsed = parseSkillEntry(item);
    if (!parsed) continue;
    const rpKey = parsed.realpath?.trim() || "";
    const sourceNameKey = JSON.stringify([parsed.source, parsed.harnessId?.toLowerCase(), parsed.name.trim().toLowerCase()]);
    const existing =
      (rpKey ? indexByRealpath.get(rpKey) : undefined) ?? indexBySourceName.get(sourceNameKey);
    if (existing === undefined) {
      const idx = skills.length;
      skills.push(parsed);
      indexBySourceName.set(sourceNameKey, idx);
      if (rpKey) indexByRealpath.set(rpKey, idx);
      continue;
    }
    const first = skills[existing];
    if (first) {
      skills[existing] = mergeDuplicateSkillEntry(first, parsed);
      if (rpKey && !indexByRealpath.has(rpKey)) {
        indexByRealpath.set(rpKey, existing);
      }
    }
  }
  return { ...(cwd ? { cwd } : {}), skills };
}

const UNAVAILABLE_REASON_TEXT: Readonly<Record<DesktopAppsUnavailableReason, string>> = {
  computer_use_disabled: "Computer use is off. Turn it on in Settings to mention apps.",
  unsupported_platform: "Computer use is not available on this machine.",
  permissions_needed: "Computer use needs Accessibility and Screen Recording permission.",
  helper_unavailable: "The computer use helper is not running.",
};

function parseDesktopWindow(value: unknown): CuWindow | null {
  if (!isRecord(value)) return null;
  const rawId = value.windowId;
  const windowId =
    typeof rawId === "number" && Number.isFinite(rawId) ? String(rawId) : nonEmptyString(rawId);
  if (windowId === undefined || typeof value.title !== "string") return null;
  return { windowId, title: value.title };
}

function parseTimestampMs(value: unknown): number | undefined {
  if (typeof value === "number") return Number.isFinite(value) ? value : undefined;
  if (typeof value !== "string") return undefined;
  const ms = Date.parse(value);
  return Number.isFinite(ms) ? ms : undefined;
}

/** One `DesktopAppEntry`: `id` (bundle id, or the name/executable fallback) is the CUA target id. */
function parseDesktopApp(value: unknown): CuApp | null {
  if (!isRecord(value)) return null;
  const id = nonEmptyString(value.id) ?? nonEmptyString(value.bundleId);
  const name = nonEmptyString(value.name);
  if (!id || !name) return null;
  const aliases = Array.isArray(value.aliases)
    ? value.aliases.filter((a): a is string => typeof a === "string" && a.trim().length > 0)
    : [];
  const windows = Array.isArray(value.windows)
    ? value.windows.map(parseDesktopWindow).filter((w): w is CuWindow => w !== null)
    : [];
  const lastUsedAt = parseTimestampMs(value.lastUsedAt);
  const useCount =
    typeof value.useCount === "number" && Number.isFinite(value.useCount) ? value.useCount : undefined;
  const bundlePath = nonEmptyString(value.path);
  const iconUrl = nonEmptyString(value.iconUrl) ?? nonEmptyString(value.iconDataUrl);
  return {
    bundleId: id,
    name,
    ...(bundlePath !== undefined ? { bundlePath } : {}),
    ...(iconUrl !== undefined ? { iconUrl } : {}),
    ...(aliases.length > 0 ? { aliases } : {}),
    running: value.running === true,
    ...(value.frontmost === true ? { frontmostBeforeGoat: true } : {}),
    ...(typeof value.alwaysAllowed === "boolean" ? { alwaysAllowed: value.alwaysAllowed } : {}),
    ...(lastUsedAt !== undefined ? { lastUsedAt } : {}),
    ...(useCount !== undefined ? { useCount } : {}),
    ...(windows.length > 0 ? { windows } : {}),
  };
}

/**
 * Maps a `list_desktop_apps` result (`{ desktopApps: DesktopAppsListing }`) onto `@` targets. A typed
 * `unavailableReason` (or Computer Use switched off) becomes the calm inline notice; the apps the host
 * still listed stay mentionable.
 */
export function parseComputerUseTargets(value: unknown): ComputerUseTargets | null {
  if (!isRecord(value)) return null;
  const listing = isRecord(value.desktopApps) ? value.desktopApps : value;
  if (!Array.isArray(listing.apps) || typeof listing.computerUseEnabled !== "boolean") return null;
  const apps = listing.apps.map(parseDesktopApp).filter((a): a is CuApp => a !== null);
  const code =
    nonEmptyString(listing.unavailableReason) ??
    (listing.computerUseEnabled ? undefined : "computer_use_disabled");
  if (code === undefined) return { status: "available", apps };
  return {
    status: "unavailable",
    reason:
      UNAVAILABLE_REASON_TEXT[code as DesktopAppsUnavailableReason] ??
      "Computer use is unavailable on this host.",
    settingsAction: code,
    apps,
  };
}

/** Rich default demo/test skills catalog for `fakeHost.ts`. */
export const DEFAULT_FAKE_COMPOSER_SKILLS: ReadonlyArray<ComposerSkillEntry> = [
  {
    name: "workspace-lint",
    displayName: "Workspace Lint",
    description: "Run repo typecheck and static ratchets",
    source: "workspace",
    path: ".agents/skills/workspace-lint/SKILL.md",
  },
  {
    name: "goat:review-pr",
    displayName: "Review PR",
    description: "Review pull request diffs with GOAT checklist",
    source: "goat",
    path: "~/.goat2/skills/review-pr/SKILL.md",
  },
  {
    name: "cxc-loop",
    displayName: "cxc-loop",
    description: "Scoped HOTL completion loops & PABCD discipline",
    source: "antigravity",
    path: "~/.antigravity/skills/cxc-loop/SKILL.md",
  },
  {
    name: "aside-jun",
    displayName: "aside-jun",
    description: "Use Aside's signed-in browser session",
    source: "codex",
    path: "~/.codex/skills/aside-jun/SKILL.md",
    shadowed: ["claude"],
  },
  {
    name: "claude-review",
    displayName: "Claude Review",
    description: "Deep architecture and security review",
    source: "claude",
    path: "~/.claude/skills/claude-review/SKILL.md",
  },
  {
    name: "agents-sync",
    displayName: "Agents Sync",
    description: "Synchronize shared agent skills across tools",
    source: "agents",
    path: "~/.agents/skills/agents-sync/SKILL.md",
  },
  {
    name: "goat-discipline",
    displayName: "Development discipline",
    description: "GOAT development verification and safety discipline",
    source: "builtIn",
    path: "goat:builtin/goat-discipline",
  },
  {
    name: "goat-docs",
    displayName: "GOAT docs",
    description: "Search and cite GOAT documentation",
    source: "builtIn",
    path: "goat:builtin/goat-docs",
  },
];

/** Rich default demo/test Computer Use targets for `fakeHost.ts`. */
export const DEFAULT_FAKE_COMPUTER_USE_TARGETS: ComputerUseTargets = {
  status: "available",
  apps: [
    {
      bundleId: "com.microsoft.VSCode",
      name: "Visual Studio Code",
      aliases: ["VSCode", "Code"],
      running: true,
      frontmostBeforeGoat: true,
      alwaysAllowed: true,
      useCount: 48,
      windows: [
        {
          windowId: "w-vsc-1",
          title: "goat2 — mentionRanking.ts",
          onScreen: true,
        },
      ],
    },
    {
      bundleId: "com.vscodium",
      name: "VSCodium",
      running: false,
      useCount: 2,
    },
    {
      bundleId: "com.google.Chrome",
      name: "Google Chrome",
      aliases: ["Chrome"],
      running: true,
      useCount: 64,
      windows: [
        {
          windowId: "w-chr-123",
          title: "PR #123: Unified composer mentions",
          onScreen: true,
        },
        {
          windowId: "w-chr-docs",
          title: "GOAT 2 PRD — Unified Composer",
          onScreen: true,
        },
      ],
    },
    {
      bundleId: "org.chromium.Chromium",
      name: "Chromium",
      running: false,
      useCount: 1,
    },
    {
      bundleId: "com.apple.Notes",
      name: "Notes",
      localizedName: "메모",
      aliases: ["Notes", "Apple Notes"],
      running: false,
      useCount: 18,
    },
    {
      bundleId: "com.apple.iCal",
      name: "Calendar",
      running: false,
      useCount: 12,
    },
    {
      bundleId: "com.apple.calculator",
      name: "Calculator",
      running: false,
      useCount: 10,
    },
  ],
};

/** The wire `GlobalSkillEntry` a host sends for one composer catalog entry (fakeHost scenes). */
export function composerSkillToWire(skill: ComposerSkillEntry): GlobalSkillEntry {
  const source = toWireSkillSource(skill.source);
  const alsoIn = skill.alsoIn?.map(toWireSkillSource);
  return {
    name: skill.name,
    path: skill.path,
    scope: source,
    enabled: true,
    ...(skill.displayName !== undefined ? { displayName: skill.displayName } : {}),
    ...(skill.description !== undefined ? { description: skill.description } : {}),
    source,
    slug: skill.name,
    ...(skill.realpath !== undefined ? { realpath: skill.realpath } : {}),
    ...(skill.contentHash !== undefined ? { contentHash: skill.contentHash } : {}),
    ...(skill.aliases && skill.aliases.length > 0 ? { aliases: [...skill.aliases] } : {}),
    ...(skill.pluginName !== undefined ? { pluginName: skill.pluginName } : {}),
    ...(alsoIn && alsoIn.length > 0 ? { alsoIn } : {}),
    ...(skill.harnessId !== undefined ? { harnessId: skill.harnessId } : {}),
    ...(skill.alsoInHarnesses && skill.alsoInHarnesses.length > 0 ? { alsoInHarnesses: [...skill.alsoInHarnesses] } : {}),
  };
}

/** Rich default zero-prompt `list_desktop_apps` answer for `fakeHost.ts` (wire shape). */
export const DEFAULT_FAKE_DESKTOP_APPS: DesktopAppsListing = {
  platform: "macos",
  computerUseEnabled: true,
  windowTitlesAvailable: true,
  apps: [
    {
      id: "com.microsoft.VSCode",
      name: "Visual Studio Code",
      bundleId: "com.microsoft.VSCode",
      path: "/Applications/Visual Studio Code.app",
      aliases: ["Visual Studio Code", "VSCode", "Code", "com.microsoft.VSCode"],
      running: true,
      frontmost: true,
      installed: true,
      alwaysAllowed: true,
      useCount: 48,
      windows: [{ windowId: 101, title: "goat2 — mentionRanking.ts" }],
    },
    { id: "com.vscodium", name: "VSCodium", bundleId: "com.vscodium", path: "/Applications/VSCodium.app", running: false, frontmost: false, installed: true, alwaysAllowed: false, useCount: 2 },
    {
      id: "com.google.Chrome",
      name: "Google Chrome",
      bundleId: "com.google.Chrome",
      path: "/Applications/Google Chrome.app",
      aliases: ["Google Chrome", "Chrome", "com.google.Chrome"],
      running: true,
      frontmost: false,
      installed: true,
      alwaysAllowed: false,
      lastUsedAt: "2026-12-01T09:30:00Z",
      useCount: 64,
      windows: [
        { windowId: 201, title: "PR #123: Unified composer mentions" },
        { windowId: 202, title: "GOAT 2 PRD — Unified Composer" },
      ],
    },
    { id: "org.chromium.Chromium", name: "Chromium", bundleId: "org.chromium.Chromium", path: "/Applications/Chromium.app", running: false, frontmost: false, installed: true, alwaysAllowed: false, useCount: 1 },
    {
      id: "com.apple.Notes",
      name: "메모",
      bundleId: "com.apple.Notes",
      path: "/System/Applications/Notes.app",
      aliases: ["메모", "Notes", "com.apple.Notes"],
      running: false,
      frontmost: false,
      installed: true,
      alwaysAllowed: false,
      useCount: 18,
    },
    { id: "com.apple.iCal", name: "Calendar", bundleId: "com.apple.iCal", path: "/System/Applications/Calendar.app", running: false, frontmost: false, installed: true, alwaysAllowed: false, useCount: 12 },
    { id: "com.apple.calculator", name: "Calculator", bundleId: "com.apple.calculator", path: "/System/Applications/Calculator.app", running: false, frontmost: false, installed: true, alwaysAllowed: false, useCount: 10 },
  ],
};
