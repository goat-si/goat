import { MAX_SCRIPT_ID_LENGTH, SCRIPT_RUN_COMMAND_PATTERN } from "@goat2/contracts";
import { inferProjectTitleFromPath as clientInferProjectTitleFromPath } from "@goat2/client/project-paths";
import type {
  ClosedModelSelection,
  KnownProjectIcon,
  MachineRef,
  Project,
  ProjectIconColor,
  ProjectScript,
  ProjectScriptIcon,
} from "@goat2/contracts-rs";
import * as Schema from "effect/Schema";
import type { CommandBody } from "../../host/wire.ts";
import { webT } from "../../i18n/index.ts";

export { MAX_SCRIPT_ID_LENGTH };
const isScriptRunCommand = Schema.is(SCRIPT_RUN_COMMAND_PATTERN);
const LUCIDE_NAME_PATTERN = /^[a-z0-9]+(?:-[a-z0-9]+)*$/;
const MONOGRAM_PATTERN = /^[\p{L}\p{N}][\p{L}\p{N}\p{M}\u200c\u200d]*$/u;

export function projectRemovalQuestion(name: string): string {
  return webT("settings.projects.removeQuestion", { name });
}

export function sortProjectsForPicker(projects: ReadonlyArray<Project>): ReadonlyArray<Project> {
  return [...projects].sort((a, b) => {
    const aArchived = a.archivedAt ? 1 : 0;
    const bArchived = b.archivedAt ? 1 : 0;
    if (aArchived !== bArchived) return aArchived - bArchived;
    const aPinned = a.pinnedAt ? 0 : 1;
    const bPinned = b.pinnedAt ? 0 : 1;
    if (aPinned !== bPinned) return aPinned - bPinned;
    return a.title.localeCompare(b.title);
  });
}

export function projectOptionLabel(project: Pick<Project, "title" | "pinnedAt" | "archivedAt">): string {
  const title = project.title;
  if (project.pinnedAt && project.archivedAt) return webT("settings.projects.optionPinnedArchived", { title });
  if (project.pinnedAt) return webT("settings.projects.optionPinned", { title });
  if (project.archivedAt) return webT("settings.projects.optionArchived", { title });
  return title;
}

export function inferProjectTitleFromPath(rawPath: string): string {
  const trimmed = rawPath.trim();
  if (!trimmed || /^[\\/]+$/.test(trimmed)) return "";
  return clientInferProjectTitleFromPath(trimmed);
}

export interface CreateProjectDraft {
  readonly mode: "folder" | "title";
  readonly workspaceRoot: string;
  readonly title: string;
  readonly createWorkspaceRootIfMissing: boolean;
  readonly machine?: MachineRef | null;
}

export type CreateProjectCommandResult =
  | { readonly ok: true; readonly command: CommandBody }
  | { readonly ok: false; readonly error: string };

/**
 * Builds the exact host command for creating or opening a project.
 * Enforces real goat2-host constraints:
 * - Title-only `create_project` accepts ONLY `{ title }` (plus optional `machine`).
 * - Folder `create_project` never includes `defaultModelSelection`.
 * - Opening an existing folder without a custom title or create-if-missing uses `open_project_folder`.
 */
export function buildCreateProjectCommand(draft: CreateProjectDraft): CreateProjectCommandResult {
  const machineField = draft.machine ? { machine: draft.machine } : {};
  if (draft.mode === "title") {
    const title = draft.title.trim();
    if (!title) return { ok: false, error: webT("settings.projects.errTitleRequired") };
    return { ok: true, command: { type: "create_project", title, ...machineField } };
  }

  const workspaceRoot = draft.workspaceRoot.trim();
  if (!workspaceRoot) return { ok: false, error: webT("settings.projects.errFolderRequired") };

  const customTitle = draft.title.trim();
  if (!customTitle && !draft.createWorkspaceRootIfMissing) {
    return { ok: true, command: { type: "open_project_folder", workspaceRoot, ...machineField } };
  }

  const inferredTitle = customTitle || inferProjectTitleFromPath(workspaceRoot);
  if (!inferredTitle) return { ok: false, error: webT("settings.projects.errFolderTitleRequired") };

  return {
    ok: true,
    command: {
      type: "create_project",
      title: inferredTitle,
      workspaceRoot,
      ...(draft.createWorkspaceRootIfMissing ? { createWorkspaceRootIfMissing: true } : {}),
      ...machineField,
    },
  };
}

export type CloneProtocol = "https" | "ssh";

export interface CloneRepositoryDraft {
  readonly repository: string;
  readonly protocol: CloneProtocol;
  readonly destination: string;
  readonly title: string;
}

export interface ResolvedCloneTarget {
  readonly cloneUrl: string;
  readonly repoName: string;
  readonly destinationPath: string;
  readonly projectTitle: string;
  readonly gitCloneCommand: string;
}

export type ParseCloneRepositoryResult =
  | { readonly ok: true; readonly target: ResolvedCloneTarget }
  | { readonly ok: false; readonly reason: "invalid_repo" | "missing_destination" };

const SCP_SSH_REPO_PATTERN = /^git@([A-Za-z0-9._-]+):([A-Za-z0-9._\-/~]+)$/;
const OWNER_REPO_SHORTHAND_PATTERN = /^([A-Za-z0-9][A-Za-z0-9._-]{0,99})\/([A-Za-z0-9._-]+)$/;

function stripGitSuffix(name: string): string {
  return name.endsWith(".git") ? name.slice(0, -4) : name;
}

function quoteShellArg(arg: string): string {
  if (/^[A-Za-z0-9_./:@%+=,-]+$/.test(arg)) return arg;
  return `'${arg.replaceAll("'", "'\\''")}'`;
}

function resolveRepositoryUrl(
  rawRepo: string,
  protocol: CloneProtocol,
): { readonly cloneUrl: string; readonly repoName: string } | null {
  const trimmed = rawRepo.trim();
  if (!trimmed || /\s/.test(trimmed)) return null;

  if (/^(?:https?|ssh|git|file):\/\//i.test(trimmed)) {
    try {
      if (trimmed.includes("\\") || trimmed.includes("::")) return null;
      const parsed = new URL(trimmed);
      // Check the supplied path before URL normalization can remove a traversal.
      const rawPath = trimmed.slice(trimmed.indexOf("://") + 3).split(/[?#]/, 1)[0] ?? "";
      if (decodeURIComponent(rawPath).split("/").some((part) => part === "." || part === "..")) return null;
      parsed.password = "";
      if (parsed.protocol !== "ssh:") parsed.username = "";
      parsed.search = "";
      parsed.hash = "";
      const cleanPath = parsed.pathname.replace(/^\/+|\/+$/g, "");
      if ((!parsed.hostname && parsed.protocol !== "file:") || !cleanPath) return null;
      const segments = cleanPath.split("/").filter(Boolean);
      const last = segments[segments.length - 1];
      if (!last) return null;
      const repoName = stripGitSuffix(last);
      if (!repoName) return null;
      const cloneUrl =
        protocol === "ssh" && (parsed.protocol === "https:" || parsed.protocol === "http:")
          ? `git@${parsed.hostname}:${cleanPath.endsWith(".git") ? cleanPath : `${cleanPath}.git`}`
          : parsed.href;
      return { cloneUrl, repoName };
    } catch {
      return null;
    }
  }

  const scpMatch = SCP_SSH_REPO_PATTERN.exec(trimmed);
  if (scpMatch) {
    const host = scpMatch[1] ?? "";
    const repoPath = scpMatch[2] ?? "";
    const cleanPath = repoPath.replace(/^\/+|\/+$/g, "");
    const segments = cleanPath.split("/").filter(Boolean);
    const last = segments[segments.length - 1];
    if (!host || !last) return null;
    const repoName = stripGitSuffix(last);
    if (!repoName) return null;
    const cloneUrl =
      protocol === "https"
        ? `https://${host}/${cleanPath.endsWith(".git") ? cleanPath : `${cleanPath}.git`}`
        : trimmed;
    return { cloneUrl, repoName };
  }

  const shorthandMatch = OWNER_REPO_SHORTHAND_PATTERN.exec(trimmed);
  if (shorthandMatch) {
    const owner = shorthandMatch[1] ?? "";
    const rawName = shorthandMatch[2] ?? "";
    if (owner.includes("..") || rawName.includes("..") || rawName.startsWith("-")) {
      return null;
    }
    const repoName = stripGitSuffix(rawName);
    if (!repoName || repoName === "." || repoName === ".." || repoName.startsWith("-")) {
      return null;
    }
    const cloneUrl =
      protocol === "ssh"
        ? `git@github.com:${owner}/${repoName}.git`
        : `https://github.com/${owner}/${repoName}.git`;
    return { cloneUrl, repoName };
  }

  return null;
}

export function parseCloneRepositoryInput(draft: CloneRepositoryDraft): ParseCloneRepositoryResult {
  const resolved = resolveRepositoryUrl(draft.repository, draft.protocol);
  if (!resolved) {
    return { ok: false, reason: "invalid_repo" };
  }
  const destinationPath = draft.destination.trim();
  if (!destinationPath) {
    return { ok: false, reason: "missing_destination" };
  }
  const projectTitle =
    draft.title.trim() || inferProjectTitleFromPath(destinationPath) || resolved.repoName;
  const gitCloneCommand = `git clone -- ${quoteShellArg(resolved.cloneUrl)} ${quoteShellArg(destinationPath)}`;
  return {
    ok: true,
    target: {
      cloneUrl: resolved.cloneUrl,
      repoName: resolved.repoName,
      destinationPath,
      projectTitle,
      gitCloneCommand,
    },
  };
}

export function toClosedModelSelection(value: {
  readonly instanceId: string;
  readonly model: string;
  readonly options?: ReadonlyArray<{ readonly id: string; readonly value: string | boolean }> | null;
}): ClosedModelSelection {
  return {
    instanceId: value.instanceId,
    model: value.model,
    ...(value.options && value.options.length > 0
      ? { options: value.options.map((opt) => ({ id: opt.id, value: opt.value })) }
      : {}),
  };
}

export interface ProjectIconColorSpec {
  readonly value: ProjectIconColor;
  readonly label: string;
  readonly swatch: string;
  readonly tint: string;
  readonly fg: string;
}

export const PROJECT_ICON_COLORS: ReadonlyArray<ProjectIconColorSpec> = [
  { value: "gray", get label() { return webT("settings.projects.color.gray"); }, swatch: "hsl(220 9% 46%)", tint: "hsla(220, 9%, 46%, 0.14)", fg: "hsl(220 12% 38%)" },
  { value: "red", get label() { return webT("settings.projects.color.red"); }, swatch: "hsl(0 72% 51%)", tint: "hsla(0, 72%, 51%, 0.14)", fg: "hsl(0 72% 44%)" },
  { value: "orange", get label() { return webT("settings.projects.color.orange"); }, swatch: "hsl(25 95% 53%)", tint: "hsla(25, 95%, 53%, 0.14)", fg: "hsl(24 90% 42%)" },
  { value: "amber", get label() { return webT("settings.projects.color.amber"); }, swatch: "hsl(38 92% 50%)", tint: "hsla(38, 92%, 50%, 0.15)", fg: "hsl(34 88% 38%)" },
  { value: "yellow", get label() { return webT("settings.projects.color.yellow"); }, swatch: "hsl(48 92% 48%)", tint: "hsla(48, 92%, 48%, 0.16)", fg: "hsl(42 86% 34%)" },
  { value: "lime", get label() { return webT("settings.projects.color.lime"); }, swatch: "hsl(84 78% 42%)", tint: "hsla(84, 78%, 42%, 0.15)", fg: "hsl(84 74% 33%)" },
  { value: "green", get label() { return webT("settings.projects.color.green"); }, swatch: "hsl(142 71% 45%)", tint: "hsla(142, 71%, 45%, 0.14)", fg: "hsl(142 71% 34%)" },
  { value: "emerald", get label() { return webT("settings.projects.color.emerald"); }, swatch: "hsl(160 84% 39%)", tint: "hsla(160, 84%, 39%, 0.14)", fg: "hsl(160 84% 31%)" },
  { value: "teal", get label() { return webT("settings.projects.color.teal"); }, swatch: "hsl(173 80% 40%)", tint: "hsla(173, 80%, 40%, 0.14)", fg: "hsl(173 80% 31%)" },
  { value: "cyan", get label() { return webT("settings.projects.color.cyan"); }, swatch: "hsl(189 94% 43%)", tint: "hsla(189, 94%, 43%, 0.14)", fg: "hsl(191 88% 33%)" },
  { value: "sky", get label() { return webT("settings.projects.color.sky"); }, swatch: "hsl(199 89% 48%)", tint: "hsla(199, 89%, 48%, 0.14)", fg: "hsl(200 88% 38%)" },
  { value: "blue", get label() { return webT("settings.projects.color.blue"); }, swatch: "hsl(217 91% 60%)", tint: "hsla(217, 91%, 60%, 0.14)", fg: "hsl(221 83% 48%)" },
  { value: "indigo", get label() { return webT("settings.projects.color.indigo"); }, swatch: "hsl(239 84% 67%)", tint: "hsla(239, 84%, 67%, 0.14)", fg: "hsl(243 75% 52%)" },
  { value: "violet", get label() { return webT("settings.projects.color.violet"); }, swatch: "hsl(258 90% 66%)", tint: "hsla(258, 90%, 66%, 0.14)", fg: "hsl(262 80% 52%)" },
  { value: "purple", get label() { return webT("settings.projects.color.purple"); }, swatch: "hsl(271 81% 56%)", tint: "hsla(271, 81%, 56%, 0.14)", fg: "hsl(271 76% 47%)" },
  { value: "fuchsia", get label() { return webT("settings.projects.color.fuchsia"); }, swatch: "hsl(292 84% 61%)", tint: "hsla(292, 84%, 61%, 0.14)", fg: "hsl(292 78% 46%)" },
  { value: "pink", get label() { return webT("settings.projects.color.pink"); }, swatch: "hsl(330 81% 60%)", tint: "hsla(330, 81%, 60%, 0.14)", fg: "hsl(330 78% 46%)" },
  { value: "rose", get label() { return webT("settings.projects.color.rose"); }, swatch: "hsl(350 89% 60%)", tint: "hsla(350, 89%, 60%, 0.14)", fg: "hsl(347 77% 48%)" },
];

export function projectIconColorSpec(color: ProjectIconColor): ProjectIconColorSpec {
  return PROJECT_ICON_COLORS.find((item) => item.value === color) ?? PROJECT_ICON_COLORS[0] as ProjectIconColorSpec;
}

export const CURATED_LUCIDE_ICONS: ReadonlyArray<{ readonly name: string; readonly label: string }> = [
  { name: "folder", get label() { return webT("settings.projects.symbol.folder"); } },
  { name: "code", get label() { return webT("settings.projects.symbol.code"); } },
  { name: "terminal", get label() { return webT("settings.projects.symbol.terminal"); } },
  { name: "rocket", get label() { return webT("settings.projects.symbol.rocket"); } },
  { name: "globe", get label() { return webT("settings.projects.symbol.globe"); } },
  { name: "database", get label() { return webT("settings.projects.symbol.database"); } },
  { name: "cpu", get label() { return webT("settings.projects.symbol.cpu"); } },
  { name: "box", get label() { return webT("settings.projects.symbol.box"); } },
  { name: "layers", get label() { return webT("settings.projects.symbol.layers"); } },
  { name: "wrench", get label() { return webT("settings.projects.symbol.wrench"); } },
  { name: "book", get label() { return webT("settings.projects.symbol.book"); } },
  { name: "sparkles", get label() { return webT("settings.projects.symbol.sparkles"); } },
];

export function countGraphemes(value: string): number {
  if (typeof Intl !== "undefined" && "Segmenter" in Intl) {
    const segmenter = new Intl.Segmenter(undefined, { granularity: "grapheme" });
    let count = 0;
    for (const _segment of segmenter.segment(value)) {
      count += 1;
    }
    return count;
  }
  return Array.from(value).length;
}

export function deriveProjectMonogram(title: string): string {
  const words = title
    .trim()
    .split(/[\s\-_/]+/)
    .filter(Boolean);
  if (words.length >= 2) {
    const first = Array.from(words[0] ?? "")[0] ?? "";
    const second = Array.from(words[1] ?? "")[0] ?? "";
    return `${first}${second}`.toUpperCase();
  }
  const chars = Array.from(words[0] ?? title.trim());
  return chars.slice(0, 2).join("").toUpperCase() || "P";
}

export function validateProjectIcon(icon: KnownProjectIcon): string | null {
  switch (icon.kind) {
    case "monogram": {
      const text = icon.text.trim();
      if (!text) return webT("settings.projects.iconErr.monogramEmpty");
      if (text.length > 32 || countGraphemes(text) > 2) return webT("settings.projects.iconErr.monogramTooLong");
      if (!MONOGRAM_PATTERN.test(text)) return webT("settings.projects.iconErr.monogramStart");
      return null;
    }
    case "emoji": {
      const emoji = icon.emoji.trim();
      if (!emoji) return webT("settings.projects.iconErr.emojiEmpty");
      if (emoji.length > 32) return webT("settings.projects.iconErr.emojiTooLong");
      return null;
    }
    case "lucide": {
      const name = icon.name.trim();
      if (!name) return webT("settings.projects.iconErr.symbolEmpty");
      if (name.length > 64 || !LUCIDE_NAME_PATTERN.test(name)) {
        return webT("settings.projects.iconErr.symbolInvalid");
      }
      return null;
    }
  }
}

export function normalizeProjectIcon(icon: KnownProjectIcon): KnownProjectIcon {
  switch (icon.kind) {
    case "monogram":
      return { kind: "monogram", text: icon.text.trim(), color: icon.color };
    case "emoji":
      return { kind: "emoji", emoji: icon.emoji.trim() };
    case "lucide":
      return { kind: "lucide", name: icon.name.trim(), color: icon.color };
  }
}

export const PROJECT_SCRIPT_ICONS: ReadonlyArray<{ readonly value: ProjectScriptIcon; readonly label: string }> = [
  { value: "play", get label() { return webT("settings.projects.scriptIcon.play"); } },
  { value: "test", get label() { return webT("settings.projects.scriptIcon.test"); } },
  { value: "lint", get label() { return webT("settings.projects.scriptIcon.lint"); } },
  { value: "configure", get label() { return webT("settings.projects.scriptIcon.configure"); } },
  { value: "build", get label() { return webT("settings.projects.scriptIcon.build"); } },
  { value: "debug", get label() { return webT("settings.projects.scriptIcon.debug"); } },
];

export interface ScriptDraft {
  readonly name: string;
  readonly command: string;
  readonly icon: ProjectScriptIcon;
  readonly runOnWorktreeCreate: boolean;
  /** Matches host semantics: `async === false` waits for setup before the agent starts. */
  readonly waitForSetup: boolean;
  readonly runOnSettle: boolean;
  readonly stopOnSettle: boolean;
  readonly runAsCheck: boolean;
  readonly checkInSharedCheckout: boolean;
  readonly previewUrl: string;
  readonly autoOpenPreview: boolean;
}

export function emptyScriptDraft(): ScriptDraft {
  return {
    name: "",
    command: "",
    icon: "play",
    runOnWorktreeCreate: false,
    waitForSetup: false,
    runOnSettle: false,
    stopOnSettle: false,
    runAsCheck: false,
    checkInSharedCheckout: false,
    previewUrl: "",
    autoOpenPreview: false,
  };
}

export function draftFromProjectScript(script: ProjectScript): ScriptDraft {
  return {
    name: script.name,
    command: script.command,
    icon: script.icon,
    runOnWorktreeCreate: script.runOnWorktreeCreate,
    waitForSetup: script.runOnWorktreeCreate && script.async === false,
    runOnSettle: script.runOnSettle === true,
    stopOnSettle: script.stopOnSettle === true,
    runAsCheck: script.runAsCheck === true,
    checkInSharedCheckout: script.runAsCheck === true && script.checkInSharedCheckout === true,
    previewUrl: script.previewUrl ?? "",
    autoOpenPreview: Boolean(script.previewUrl) && script.autoOpenPreview === true,
  };
}

export function validateScriptDraft(draft: ScriptDraft): string | null {
  if (!draft.name.trim()) return webT("settings.projects.scripts.errNameRequired");
  if (!draft.command.trim()) return webT("settings.projects.scripts.errCommandRequired");
  return null;
}

export function isValidProjectScriptId(id: string): boolean {
  return isScriptRunCommand(`script.${id}.run`);
}

export function nextProjectScriptId(name: string, existingIds: Iterable<string>): string {
  const taken = new Set(existingIds);
  const cleaned = name
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
  const base =
    cleaned.length === 0
      ? "script"
      : cleaned.length <= MAX_SCRIPT_ID_LENGTH
        ? cleaned
        : cleaned.slice(0, MAX_SCRIPT_ID_LENGTH).replace(/-+$/g, "") || "script";
  if (!taken.has(base)) return base;

  for (let suffix = 2; suffix < 10_000; suffix += 1) {
    const suffixText = `-${suffix}`;
    const prefix = base.slice(0, Math.max(1, MAX_SCRIPT_ID_LENGTH - suffixText.length)).replace(/-+$/g, "") || "s";
    const candidate = `${prefix}${suffixText}`;
    if (!taken.has(candidate)) return candidate;
  }
  return `script-${Date.now()}`.slice(0, MAX_SCRIPT_ID_LENGTH);
}

export function buildProjectScriptFromDraft(id: string, draft: ScriptDraft): ProjectScript {
  const previewUrl = draft.previewUrl.trim();
  return {
    id,
    name: draft.name.trim(),
    command: draft.command.trim(),
    icon: draft.icon,
    runOnWorktreeCreate: draft.runOnWorktreeCreate,
    ...(draft.runOnWorktreeCreate && draft.waitForSetup ? { async: false } : {}),
    ...(draft.runOnSettle ? { runOnSettle: true } : {}),
    ...(draft.stopOnSettle ? { stopOnSettle: true } : {}),
    ...(draft.runAsCheck ? { runAsCheck: true } : {}),
    ...(draft.runAsCheck && draft.checkInSharedCheckout ? { checkInSharedCheckout: true } : {}),
    ...(previewUrl
      ? {
          previewUrl,
          ...(draft.autoOpenPreview ? { autoOpenPreview: true } : {}),
        }
      : {}),
  };
}

export type ExclusiveScriptRole = "runOnWorktreeCreate" | "runOnSettle" | "runAsCheck";

export function findRoleOwner(
  scripts: ReadonlyArray<ProjectScript>,
  role: ExclusiveScriptRole,
  excludeId?: string | null,
): ProjectScript | null {
  return (
    scripts.find((script) => {
      if (excludeId && script.id === excludeId) return false;
      return script[role] === true;
    }) ?? null
  );
}

function releaseClaimedRoles(script: ProjectScript, saved: ProjectScript): ProjectScript {
  const releaseSetup = saved.runOnWorktreeCreate && script.runOnWorktreeCreate;
  const releaseSettle = saved.runOnSettle === true && script.runOnSettle === true;
  const releaseCheck = saved.runAsCheck === true && script.runAsCheck === true;
  if (!releaseSetup && !releaseSettle && !releaseCheck) return script;

  const updated: ProjectScript = {
    id: script.id,
    name: script.name,
    command: script.command,
    icon: script.icon,
    runOnWorktreeCreate: releaseSetup ? false : script.runOnWorktreeCreate,
  };
  if (!releaseSetup && script.async !== undefined) updated.async = script.async;
  if (!releaseSettle && script.runOnSettle === true) updated.runOnSettle = true;
  if (script.stopOnSettle === true) updated.stopOnSettle = true;
  if (!releaseCheck && script.runAsCheck === true) {
    updated.runAsCheck = true;
    if (script.checkInSharedCheckout === true) updated.checkInSharedCheckout = true;
  }
  if (script.previewUrl) {
    updated.previewUrl = script.previewUrl;
    if (script.autoOpenPreview === true) updated.autoOpenPreview = true;
  }
  return updated;
}

export function upsertProjectScript(
  scripts: ReadonlyArray<ProjectScript>,
  draft: ScriptDraft,
  editingId: string | null,
  existingIds?: Iterable<string>,
): { readonly nextScripts: Array<ProjectScript>; readonly saved: ProjectScript } {
  const takenIds = existingIds ?? scripts.map((s) => s.id);
  const id = editingId ?? nextProjectScriptId(draft.name, takenIds);
  const saved = buildProjectScriptFromDraft(id, draft);
  if (editingId) {
    const nextScripts = scripts.map((existing) =>
      existing.id === editingId ? saved : releaseClaimedRoles(existing, saved),
    );
    return { nextScripts, saved };
  }
  const nextScripts = [...scripts.map((existing) => releaseClaimedRoles(existing, saved)), saved];
  return { nextScripts, saved };
}

export function scriptBadgeLabels(script: ProjectScript): ReadonlyArray<string> {
  const labels: string[] = [];
  if (script.runOnWorktreeCreate) {
    labels.push(script.async === false ? webT("settings.projects.badge.setupWaits") : webT("settings.projects.badge.setup"));
  }
  if (script.runOnSettle) labels.push(webT("settings.projects.badge.onSettle"));
  if (script.stopOnSettle) labels.push(webT("settings.projects.badge.stopOnSettle"));
  if (script.runAsCheck) {
    labels.push(script.checkInSharedCheckout ? webT("settings.projects.badge.checkShared") : webT("settings.projects.badge.check"));
  }
  if (script.previewUrl) {
    labels.push(script.autoOpenPreview ? webT("settings.projects.badge.previewAutoOpen") : webT("settings.projects.badge.preview"));
  }
  return labels;
}
