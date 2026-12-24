// P15 + standalone surface popouts: parses and builds popout URLs under /popout/thread/<encoded thread id>
// (apps/desktop/src/window/threadPopoutWindow.ts threadPopoutUrl). Kept pure and dependency-free so main.tsx
// and HostProvider.tsx stay small and out of heavy feature chunks.
import type { DesktopThreadPopoutRef } from "../env.d.ts";

export const THREAD_POPOUT_PATH_PREFIX = "/popout/thread/";
const BAD_ID = /[\s\u0000-\u001f\u007f/\\?#]/u;
const CONTROL_CHARS = /[\u0000-\u001f\u007f]/u;

export type PopoutSurfaceKind = "file" | "diff" | "terminal";
export type PopoutDiffScope = "branch" | "uncommitted" | "staged" | "unstaged" | "pr" | "turn" | "thread";

const SURFACE_KINDS: ReadonlySet<string> = new Set<PopoutSurfaceKind>(["file", "diff", "terminal"]);
const DIFF_SCOPES: ReadonlySet<string> = new Set<PopoutDiffScope>([
  "branch",
  "uncommitted",
  "staged",
  "unstaged",
  "pr",
  "turn",
  "thread",
]);

/** Structurally assignable to DesktopThreadPopoutRef so desktop preload IPC needs no extra casts. */
export interface DesktopSurfacePopoutRef extends DesktopThreadPopoutRef {
  readonly surface: PopoutSurfaceKind;
  readonly environmentId: string;
  readonly targetPath?: string;
  readonly terminalId?: string;
  readonly diffScope?: PopoutDiffScope;
  readonly baseRef?: string;
  readonly turnId?: string;
  readonly cwd?: string;
}

export type PopoutLocation =
  | ({ readonly kind: "thread" } & DesktopThreadPopoutRef)
  | ({ readonly kind: "artifact" } & ArtifactPopoutRef)
  | ({ readonly kind: "surface" } & DesktopSurfacePopoutRef);

/** An artifact on a page of its own. */
export interface ArtifactPopoutRef {
  readonly artifactId: string;
  readonly machineId: string | null;
  /** The version to show; null shows the latest. */
  readonly version: number | null;
}

const ARTIFACT_ID = /^art_[0-9a-f]{32}$/;
const ARTIFACT_VERSION = /^[1-9][0-9]{0,8}$/;

/** The desktop bridge's reference of an artifact page: its id takes the path segment a thread's id has. */
export function desktopArtifactPopoutRef(ref: ArtifactPopoutRef) {
  return {
    threadId: ref.artifactId,
    machineId: ref.machineId,
    surface: "artifact" as const,
    ...(ref.version !== null ? { version: ref.version } : {}),
  };
}

/** /popout/thread/<artifact id>?surface=artifact[&machine=][&version=], as threadPopoutUrl builds it on desktop. */
export function buildArtifactPopoutPath(ref: ArtifactPopoutRef): string {
  const params = new URLSearchParams();
  if (ref.machineId !== null) params.set("machine", ref.machineId);
  params.set("surface", "artifact");
  if (ref.version !== null) params.set("version", String(ref.version));
  return `${THREAD_POPOUT_PATH_PREFIX}${encodeURIComponent(ref.artifactId)}?${params.toString()}`;
}

function isValidPopoutId(value: string, max: number): boolean {
  return (
    value.length > 0 &&
    value.length <= max &&
    value !== "." &&
    value !== ".." &&
    !value.startsWith(":remote:") &&
    !BAD_ID.test(value)
  );
}

/** Validates a workspace-relative target path (rejects traversal, absolute roots, home prefixes, control chars). */
export function isValidSurfaceTargetPath(value: string): boolean {
  const trimmed = value.trim();
  if (
    trimmed.length === 0 ||
    trimmed !== value ||
    trimmed === "." ||
    value.length > 2048 ||
    CONTROL_CHARS.test(value) ||
    trimmed.startsWith("/") ||
    trimmed.startsWith("\\") ||
    trimmed.startsWith("~") ||
    trimmed.endsWith("/") ||
    trimmed.endsWith("\\") ||
    /^[A-Za-z]:/u.test(trimmed)
  ) {
    return false;
  }
  for (const segment of trimmed.split(/[\\/]/u)) {
    if (segment === "" || segment === ".") continue;
    if (/^[. ]+$/u.test(segment) && (segment.match(/\./gu)?.length ?? 0) >= 2) return false;
  }
  return true;
}

function isValidCwd(value: string): boolean {
  return value.trim().length > 0 && value.length <= 2048 && !CONTROL_CHARS.test(value);
}

function isValidBaseRef(value: string): boolean {
  return value.trim().length > 0 && value.length <= 256 && !CONTROL_CHARS.test(value) && !/\s/u.test(value);
}

function fnv1aHex(input: string): string {
  let hash = 0x811c9dc5;
  for (let i = 0; i < input.length; i += 1) {
    hash ^= input.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193);
  }
  return (hash >>> 0).toString(16).padStart(8, "0");
}

export const DEFAULT_POPOUT_ENVIRONMENT_ID = "goat2-local";

/** Parses either a thread popout or a standalone file/diff/terminal popout URL; fails closed on invalid params. */
export function parsePopoutLocation(pathname: string | undefined, search: string | undefined): PopoutLocation | null {
  if (typeof pathname !== "string" || !pathname.startsWith(THREAD_POPOUT_PATH_PREFIX)) return null;
  const encoded = pathname.slice(THREAD_POPOUT_PATH_PREFIX.length);
  if (encoded.length === 0 || encoded.includes("/")) return null;
  let threadId: string;
  try {
    threadId = decodeURIComponent(encoded);
  } catch {
    return null;
  }
  if (!isValidPopoutId(threadId, 256)) return null;

  const params = new URLSearchParams(search ?? "");
  const machineRaw = params.get("machine");
  const surfaceRaw = params.get("surface");
  if (surfaceRaw === null) {
    const machineId = machineRaw !== null && isValidPopoutId(machineRaw, 128) ? machineRaw : null;
    return { kind: "thread", threadId, machineId };
  }
  // Surface popouts fail closed on a malformed ?machine= so they never silently target the local machine.
  let machineId: string | null = null;
  if (machineRaw !== null) {
    if (!isValidPopoutId(machineRaw, 128)) return null;
    machineId = machineRaw;
  }
  if (surfaceRaw === "artifact") {
    const version = params.get("version");
    if (!ARTIFACT_ID.test(threadId) || (version !== null && !ARTIFACT_VERSION.test(version))) return null;
    return { kind: "artifact", artifactId: threadId, machineId, version: version === null ? null : Number(version) };
  }
  if (!SURFACE_KINDS.has(surfaceRaw)) return null;
  const surface = surfaceRaw as PopoutSurfaceKind;

  const envRaw = params.get("env");
  let environmentId = DEFAULT_POPOUT_ENVIRONMENT_ID;
  if (envRaw !== null) {
    if (!isValidPopoutId(envRaw, 128)) return null;
    environmentId = envRaw;
  }

  if (surface === "file") {
    const targetPath = params.get("path");
    if (targetPath === null || !isValidSurfaceTargetPath(targetPath)) return null;
    return { kind: "surface", threadId, machineId, surface: "file", environmentId, targetPath };
  }

  if (surface === "terminal") {
    const terminalId = params.get("terminalId");
    if (terminalId === null || !isValidPopoutId(terminalId, 256)) return null;
    const cwd = params.get("cwd");
    if (cwd !== null && !isValidCwd(cwd)) return null;
    return {
      kind: "surface",
      threadId,
      machineId,
      surface: "terminal",
      environmentId,
      terminalId,
      ...(cwd !== null ? { cwd } : {}),
    };
  }

  const targetPath = params.get("path");
  if (targetPath !== null && !isValidSurfaceTargetPath(targetPath)) return null;
  const diffScopeRaw = params.get("scope");
  if (diffScopeRaw !== null && !DIFF_SCOPES.has(diffScopeRaw)) return null;
  const baseRef = params.get("baseRef");
  if (baseRef !== null && !isValidBaseRef(baseRef)) return null;
  const turnId = params.get("turnId");
  if (turnId !== null && !isValidPopoutId(turnId, 256)) return null;

  return {
    kind: "surface",
    threadId,
    machineId,
    surface: "diff",
    environmentId,
    ...(targetPath !== null ? { targetPath } : {}),
    ...(diffScopeRaw !== null ? { diffScope: diffScopeRaw as PopoutDiffScope } : {}),
    ...(baseRef !== null ? { baseRef } : {}),
    ...(turnId !== null ? { turnId } : {}),
  };
}

/**
 * The popped-out thread ref for HostProvider outbox/cache isolation, or null when the URL is not a valid popout.
 * Plain thread popouts keep their exact { threadId, machineId }; standalone surface popouts receive a unique
 * per-surface synthetic key so HostProvider uses cache: null and never collides with main or thread-popout outboxes.
 */
export function parseThreadPopoutLocation(pathname: string | undefined, search: string | undefined): DesktopThreadPopoutRef | null {
  const parsed = parsePopoutLocation(pathname, search);
  if (parsed === null) return null;
  if (parsed.kind === "thread") return { threadId: parsed.threadId, machineId: parsed.machineId };
  if (parsed.kind === "artifact") return { threadId: `__surface__:artifact:${parsed.artifactId}`, machineId: parsed.machineId };
  const discriminator = fnv1aHex(
    JSON.stringify([
      parsed.environmentId,
      parsed.targetPath ?? "",
      parsed.terminalId ?? "",
      parsed.diffScope ?? "",
      parsed.turnId ?? "",
    ]),
  );
  return {
    threadId: `__surface__:${parsed.surface}:${parsed.threadId}:${discriminator}`,
    machineId: parsed.machineId,
  };
}

/** Builds a relative /popout/thread/<id>?surface=... path for a standalone surface popout. */
export function buildSurfacePopoutPath(ref: DesktopSurfacePopoutRef): string {
  const params = new URLSearchParams();
  if (ref.machineId !== null) params.set("machine", ref.machineId);
  params.set("surface", ref.surface);
  if (ref.environmentId) params.set("env", ref.environmentId);
  if (ref.targetPath !== undefined) params.set("path", ref.targetPath);
  if (ref.terminalId !== undefined) params.set("terminalId", ref.terminalId);
  if (ref.diffScope !== undefined) params.set("scope", ref.diffScope);
  if (ref.baseRef !== undefined) params.set("baseRef", ref.baseRef);
  if (ref.turnId !== undefined) params.set("turnId", ref.turnId);
  if (ref.cwd !== undefined) params.set("cwd", ref.cwd);
  return `${THREAD_POPOUT_PATH_PREFIX}${encodeURIComponent(ref.threadId)}?${params.toString()}`;
}
