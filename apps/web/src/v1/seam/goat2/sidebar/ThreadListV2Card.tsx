// GOAT 2 port (lane F, owner 2026-11-30, docs/DECISIONS.md: desktop thread rows are GOAT 1's mobile ThreadListV2 card as
// is). A DOM translation of v1 mobile @916b5ccc1b2, element by element in the same order with the same classes and sizes;
// View/Text/Pressable become div/span/button and SymbolView the Solar icon v1 web draws for the same meaning:
//   apps/mobile/src/features/threads/thread-list-v2-items.tsx:845-1110 (cardContent), :1132-1136 (a receding card at
//     0.55), :328-336 with thread-list-v2-row-appearance.ts THREAD_LIST_V2_SIDEBAR_ROW_STYLE (the sidebar pane card:
//     12 px radius, 12 px across, 10 px down; the row's v1 desktop surface draws its hover and selection),
//   thread-list-v2-row-meta.tsx (STATUS_LABEL_BY_STATUS, DONE_STATUS_LABEL, ThreadListV2WorkingSpinner,
//     ThreadListV2WorktreeGlyph, ThreadListV2RowOrigin, TITLE_FAVICON_SIZE / _OFFSET / TITLE_TEXT_INSET),
//   thread-row-emphasis.ts (shouldRecedeThreadRow), thread-list-pane-clock.tsx (ThreadListV2Duration),
//   threadListV2ListItems.ts:220-239 (the time label), lib/time.ts (relativeTime, msUntilRelativeTimeChange),
//   threadListV2.ts:72-86 (resolveThreadListV2ProviderDrivers), lib/modelOptions.ts:25-36 (providerInstanceNameLabel),
//   state/thread-pr-presentation.ts (the PR badge: number in mono, state colour, muted when draft or unknown),
//   components/ProjectFavicon.tsx + lib/projectIcon.ts (the favicon, else the project's glyph, else its monogram).
// GOAT 2 differences: status colours follow docs/DECISIONS.md "Color" (blue #0169CC for what needs you, Input / Approval /
// Request; Working, Waiting and Done grey; v1's own colours for Failed and Limited), the favicon comes from
// projectFavicon.ts, and the mobile-only queued-message icon has no GOAT 2 source yet. The row's interaction (open,
// selection, context menu, rename, tooltip) stays v1 desktop SidebarThreadRow's, which renders this card in its place.
import { createContext, use, useEffect, useState, type ReactNode } from "react";
import type { EnvironmentProject } from "@goat/client-runtime/state/shell";
import {
  formatWorkingDurationLabel,
  resolveThreadProviderStack,
  resolveThreadWorkingStartedAt,
  threadOriginLabel,
} from "@goat/client-runtime/state/models";
import { resolveThreadActivityTimestamp } from "@goat/client-runtime/state/thread-sort";
import { ProjectIconColor, type ProjectIconOverride } from "@goat/contracts";
import { textDirection } from "@goat/shared/textDirection";
import {
  BellIcon,
  CircleAlertIcon,
  CircleCheckIcon,
  CircleDotIcon,
  FolderIcon,
  GitBranchIcon,
  MessageCircleQuestionIcon,
  PinIcon,
  ShieldAlertIcon,
  UserRoundIcon,
} from "../../../components/solar";
import { EnvironmentMachineIcon } from "../../../components/EnvironmentMachineIcon";
import { ProviderInstanceIcon } from "../../../components/chat/ProviderInstanceIcon";
import { prStatusIndicator } from "../../../components/ThreadStatusIndicators";
import type { SidebarRowCardState } from "../../../components/sidebar/SidebarThreadRow";
import { cn } from "../../../lib/utils";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { useProjectFaviconUrl } from "./projectFavicon.ts";

// thread-list-v2-row-meta.tsx:127-131.
const TITLE_FAVICON_SIZE = 15;
const TITLE_FAVICON_OFFSET = 4;
const TITLE_TEXT_INSET = TITLE_FAVICON_SIZE + 8;
// thread-list-v2-row-appearance.ts THREAD_LIST_V2_MONO_FONT ("Menlo").
const MONO_FONT = "Menlo, ui-monospace, monospace";
// docs/DECISIONS.md "Color": GOAT's one needs-you blue.
const NEEDS_YOU = "text-[#0169CC]";
const QUIET = "text-muted-foreground";
const TERTIARY = "text-muted-foreground";

type CardStatus = "approval" | "input" | "request" | "working" | "waiting" | "failed" | "limited";
type StatusIconName = "approval" | "input" | "request" | "working" | "waiting" | "failed" | "done";
interface StatusLabel {
  readonly label: string;
  readonly icon: StatusIconName;
  readonly className: string;
}
// thread-list-v2-row-meta.tsx STATUS_LABEL_BY_STATUS (:18-61) and DONE_STATUS_LABEL (:62-67).
const STATUS_LABEL_BY_STATUS: Record<CardStatus, StatusLabel> = {
  approval: { label: "Approval", icon: "approval", className: NEEDS_YOU },
  input: { label: "Input", icon: "input", className: NEEDS_YOU },
  request: { label: "Request", icon: "request", className: NEEDS_YOU },
  working: { label: "Working", icon: "working", className: QUIET },
  waiting: { label: "Waiting", icon: "waiting", className: QUIET },
  failed: { label: "Failed", icon: "failed", className: "text-destructive-foreground" },
  limited: { label: "Limited", icon: "failed", className: "text-warning-foreground" },
};
const DONE_STATUS_LABEL: StatusLabel = { label: "Done", icon: "done", className: QUIET };

function cardStatusOf(status: string): CardStatus | null {
  return status in STATUS_LABEL_BY_STATUS ? (status as CardStatus) : null;
}

/** lib/time.ts relativeTime. */
export function relativeTime(input: string, nowMs: number = Date.now()): string {
  const timestamp = Date.parse(input);
  if (Number.isNaN(timestamp)) return "<1m";
  const deltaSeconds = Math.max(0, Math.floor((nowMs - timestamp) / 1000));
  if (deltaSeconds < 60) return "<1m";
  const deltaMinutes = Math.floor(deltaSeconds / 60);
  if (deltaMinutes < 60) return deltaMinutes + "m";
  const deltaHours = Math.floor(deltaMinutes / 60);
  if (deltaHours < 24) return deltaHours + "h";
  return Math.floor(deltaHours / 24) + "d";
}

/** lib/time.ts msUntilRelativeTimeChange. */
function msUntilRelativeTimeChange(input: string, nowMs: number = Date.now()): number | null {
  const timestamp = Date.parse(input);
  if (Number.isNaN(timestamp)) return null;
  const elapsedMs = Math.max(0, nowMs - timestamp);
  const unitMs = elapsedMs < 3_600_000 ? 60_000 : elapsedMs < 86_400_000 ? 3_600_000 : 86_400_000;
  const nextChangeMs = timestamp + (Math.floor(elapsedMs / unitMs) + 1) * unitMs;
  return Math.min(nextChangeMs - nowMs, 86_400_000);
}

/** The time label, re-read when it next changes (mobile re-renders rows on a minute tick). */
function TimeLabel(props: { readonly at: string; readonly className: string }) {
  const [nowMs, setNowMs] = useState(() => Date.now());
  useEffect(() => {
    const wait = msUntilRelativeTimeChange(props.at, nowMs);
    if (wait === null) return;
    const id = setTimeout(() => setNowMs(Date.now()), Math.max(1000, wait + 50));
    return () => clearTimeout(id);
  }, [props.at, nowMs]);
  return <span className={props.className}>{relativeTime(props.at, nowMs)}</span>;
}

/** use-visible-second-clock.ts: a second clock that rests while the window is hidden. */
function useVisibleSecondClock(active: boolean): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!active) return;
    const id = setInterval(() => {
      if (typeof document === "undefined" || document.visibilityState === "visible") setNow(Date.now());
    }, 1000);
    return () => clearInterval(id);
  }, [active]);
  return now;
}

/** thread-list-pane-clock.tsx ThreadListV2Duration: elapsed time after a Working or Waiting label. */
function Duration(props: { readonly startedAt: string | null }) {
  const startedAtMs = Date.parse(props.startedAt ?? "");
  const nowMs = useVisibleSecondClock(Number.isFinite(startedAtMs));
  if (!Number.isFinite(startedAtMs)) return null;
  return (
    <>
      {" "}
      <span className="font-bold tabular-nums">{formatWorkingDurationLabel(nowMs - startedAtMs)}</span>
    </>
  );
}

/** thread-list-v2-row-meta.tsx ThreadListV2WorkingSpinner: 13 px. */
function WorkingSpinner(props: { readonly className: string }) {
  return (
    <svg aria-hidden viewBox="0 0 16 16" width={13} height={13} fill="none" className={cn("shrink-0 motion-safe:animate-spin", props.className)}>
      <circle cx="8" cy="8" r="6" stroke="currentColor" strokeWidth="2" opacity="0.25" />
      <path d="M8 2a6 6 0 0 1 6 6" stroke="currentColor" strokeWidth="2" strokeLinecap="round" />
    </svg>
  );
}

// exclamationmark.shield, questionmark.bubble, person.crop.circle, circle.dashed.inset.filled, exclamationmark.circle,
// checkmark.circle (13 pt).
function StatusIcon(props: { readonly icon: StatusIconName; readonly className: string }) {
  const className = cn("size-[13px] shrink-0", props.className);
  switch (props.icon) {
    case "approval": return <ShieldAlertIcon aria-hidden className={className} />;
    case "input": return <MessageCircleQuestionIcon aria-hidden className={className} />;
    case "request": return <UserRoundIcon aria-hidden className={className} />;
    case "waiting": return <CircleDotIcon aria-hidden className={className} />;
    case "failed": return <CircleAlertIcon aria-hidden className={className} />;
    case "done": return <CircleCheckIcon aria-hidden className={className} />;
    case "working": return <WorkingSpinner className={props.className} />;
  }
}

// lib/projectIcon.ts: projectMonogram, projectMonogramColor, projectAutoMonogram, resolveProjectIconGlyph, countGlyphs.
type ProjectIconGlyph =
  | { readonly kind: "emoji"; readonly emoji: string }
  | { readonly kind: "monogram"; readonly text: string; readonly color: ProjectIconColor };
const SINGLE_GLYPH_SCRIPT = /^[\p{scx=Han}\p{scx=Hiragana}\p{scx=Katakana}\p{scx=Hangul}]/u;
function countGlyphs(text: string): number {
  return Array.from(text.replace(/\p{M}/gu, "")).length;
}
export function projectMonogram(projectName: string): string {
  const words = projectName.normalize("NFKC").trim().match(/[\p{L}\p{N}]+/gu) ?? [];
  const firstWord = words[0];
  if (!firstWord) return "PR";
  const glyphs = Array.from(firstWord);
  const first = glyphs[0] ?? "P";
  if (SINGLE_GLYPH_SCRIPT.test(first)) return first;
  const second =
    glyphs.slice(1).find((glyph) => /\p{N}/u.test(glyph)) ??
    (words.length > 1 ? Array.from(words.at(-1) ?? "")[0] : glyphs.at(-1)) ??
    first;
  return Array.from((first + second).toUpperCase()).slice(0, 2).join("");
}
function projectMonogramColor(projectName: string): ProjectIconColor {
  const seed = projectName.normalize("NFKC").trim().toLocaleLowerCase("en-US") || "project";
  let index = 0;
  for (const glyph of seed) index = (index * 31 + (glyph.codePointAt(0) ?? 0)) % ProjectIconColor.literals.length;
  return ProjectIconColor.literals[index] ?? "blue";
}
function projectAutoMonogram(projectTitle: string): ProjectIconGlyph | null {
  if (!projectTitle.trim()) return null;
  return { kind: "monogram", text: projectMonogram(projectTitle), color: projectMonogramColor(projectTitle) };
}
function resolveProjectIconGlyph(icon: ProjectIconOverride | null | undefined, projectTitle: string): ProjectIconGlyph | null {
  switch (icon?.kind) {
    case "emoji": return { kind: "emoji", emoji: icon.emoji };
    case "monogram": return { kind: "monogram", text: icon.text, color: icon.color };
    case "lucide": return { kind: "monogram", text: projectMonogram(projectTitle), color: icon.color };
    default: return null;
  }
}
// lib/projectIcon.ts PROJECT_ICON_COLOR_CLASSES (text and background).
const PROJECT_ICON_COLOR_CLASSES: Record<ProjectIconColor, string> = {
  gray: "text-gray-500 bg-gray-500/15", red: "text-red-500 bg-red-500/15", orange: "text-orange-500 bg-orange-500/15",
  amber: "text-amber-500 bg-amber-500/15", yellow: "text-yellow-500 bg-yellow-500/15", lime: "text-lime-500 bg-lime-500/15",
  green: "text-green-500 bg-green-500/15", emerald: "text-emerald-500 bg-emerald-500/15", teal: "text-teal-500 bg-teal-500/15",
  cyan: "text-cyan-500 bg-cyan-500/15", sky: "text-sky-500 bg-sky-500/15", blue: "text-blue-500 bg-blue-500/15",
  indigo: "text-indigo-500 bg-indigo-500/15", violet: "text-violet-500 bg-violet-500/15",
  purple: "text-purple-500 bg-purple-500/15", fuchsia: "text-fuchsia-500 bg-fuchsia-500/15",
  pink: "text-pink-500 bg-pink-500/15", rose: "text-rose-500 bg-rose-500/15",
};

/** ProjectFavicon.tsx ProjectIconGlyphView. */
function GlyphView(props: { readonly glyph: ProjectIconGlyph; readonly size: number }) {
  const { glyph, size } = props;
  if (glyph.kind === "emoji") {
    return (
      <span aria-hidden className="flex items-center justify-center" style={{ width: size, height: size, fontSize: size * 0.8, lineHeight: size + "px" }}>
        {glyph.emoji}
      </span>
    );
  }
  return (
    <span
      aria-hidden
      data-project-monogram=""
      className={cn("flex items-center justify-center overflow-hidden whitespace-nowrap font-mono font-bold", PROJECT_ICON_COLOR_CLASSES[glyph.color])}
      style={{ width: size, height: size, borderRadius: size * 0.25, fontSize: size * (countGlyphs(glyph.text) === 1 ? 0.6 : 0.515625), lineHeight: size + "px" }}
    >
      {glyph.text}
    </span>
  );
}

/** components/ProjectFavicon.tsx: the project's chosen icon, else its favicon, else its monogram, else a folder. */
function CardProjectFavicon(props: { readonly project: EnvironmentProject; readonly size: number; readonly lookUp: boolean }) {
  const { project, size } = props;
  const glyph = resolveProjectIconGlyph(project.projectIcon, project.title);
  const client = useOptionalHostClient();
  const faviconUrl = useProjectFaviconUrl(glyph === null && props.lookUp ? client : null, project.workspaceRoot, project.faviconPath);
  const [failedUrl, setFailedUrl] = useState<string | null>(null);
  const [loadedUrl, setLoadedUrl] = useState<string | null>(null);
  if (glyph !== null) return <GlyphView glyph={glyph} size={size} />;
  const url = faviconUrl !== null && faviconUrl !== failedUrl ? faviconUrl : null;
  const showImage = url !== null && loadedUrl === url;
  const fallback = showImage ? null : projectAutoMonogram(project.title);
  return (
    <span className="relative flex items-center justify-center" style={{ width: size, height: size }}>
      {showImage ? null : fallback ? (
        <GlyphView glyph={fallback} size={size} />
      ) : (
        <FolderIcon aria-hidden className="text-muted-foreground" style={{ width: size, height: size }} />
      )}
      {url !== null ? (
        <img
          key={url}
          src={url}
          alt={project.title + " favicon"}
          data-project-favicon=""
          className={cn("object-contain", showImage ? "" : "absolute opacity-0")}
          style={{ width: size, height: size, borderRadius: size * 0.16 }}
          onLoad={() => setLoadedUrl(url)}
          onError={() => setFailedUrl(url)}
        />
      ) : null}
    </span>
  );
}

/** Threads whose card runs in a worktree (the shell keeps worktreePath unset; cardShell.ts). Set by the list. */
export const ThreadListV2WorktreeKeys = createContext<ReadonlySet<string>>(new Set());

function ThreadListV2Card(row: SidebarRowCardState) {
  const { props } = row;
  const thread = props.thread;
  const project = props.project;
  const worktreeKeys = use(ThreadListV2WorktreeKeys);
  const inWorktree = worktreeKeys.has(thread.environmentId + ":" + thread.id) || Boolean(thread.worktreePath?.trim());
  // The open thread is mobile's selected row.
  const selected = props.isActive;
  const status = cardStatusOf(row.status);
  const workingLabel = status === null ? undefined : STATUS_LABEL_BY_STATUS[status];
  const showsWoke = status === null && row.isWoke;
  const statusLabel =
    (status === "working" && workingLabel !== undefined && thread.goal?.status === "active"
      ? { ...workingLabel, label: "Goal" }
      : workingLabel) ?? (status === null && row.isUnread ? DONE_STATUS_LABEL : undefined);
  // thread-row-emphasis.ts shouldRecedeThreadRow.
  const recede = !selected && (status === "working" || status === "waiting");
  const showsTime = status === null && !row.isUnread && !row.isWoke;
  const titleTextInset = project ? TITLE_TEXT_INSET : 0;
  // threadListV2.ts resolveThreadListV2ProviderDrivers + the current instance.
  const entries = props.providerEntryByInstanceId;
  const stack = resolveThreadProviderStack(thread);
  const previousDrivers = row.providerEntry === null
    ? []
    : stack.slice(0, -1).flatMap((instanceId) => {
        const driver = entries.get(instanceId)?.driverKind;
        return driver === undefined ? [] : [driver];
      });
  const provider = row.providerEntry;
  const providerNameLabel =
    provider !== null && row.showInstanceBadge && provider.driverKind === "acpRegistry" && !provider.acpRegistryIconUrl
      ? provider.displayName
      : null;
  const pr = row.pr;
  const prStatus = pr ? prStatusIndicator(pr, row.prProvider) : null;
  const prMuted = pr !== null && (pr.state === "open" && pr.isDraft === true);
  const isRemote = thread.environmentId !== props.currentEnvironmentId;
  const folder = sidebarFolder(project?.workspaceRoot) ?? project?.title ?? props.projectDisplayName ?? null;
  const origin = [folder, threadOriginLabel(thread.source)].filter(Boolean).join(" · ");
  const lastError = thread.runtime?.lastError ?? null;

  const content = (
    <>
      <div className="flex flex-row items-start gap-2">
        {project ? (
          <div className="shrink-0" style={{ marginTop: TITLE_FAVICON_OFFSET }}>
            <CardProjectFavicon project={project} size={TITLE_FAVICON_SIZE} lookUp={!isRemote} />
          </div>
        ) : null}
        {row.renameInput ?? (
          <span
            dir={textDirection(thread.title)}
            className={cn(
              "line-clamp-2 min-w-0 flex-1 text-base leading-[22px] break-words text-foreground",
              !recede && "font-medium",
              row.isRegeneratingTitle && "opacity-55",
            )}
          >
            {thread.title}
          </span>
        )}
        {row.isRegeneratingTitle ? (
          <span role="status" className="sr-only">Regenerating title</span>
        ) : null}
        <div className="flex shrink-0 flex-row items-center gap-1.5" style={{ marginTop: 3 }}>
          {row.showPin ? <PinIcon aria-hidden className={cn("size-[11px] shrink-0", TERTIARY)} /> : null}
          {showsWoke ? (
            <button
              type="button"
              aria-label="Dismiss Woke notification"
              onClick={row.onAcknowledgeWoke}
              className="-m-2.5 flex cursor-pointer flex-row items-center gap-1 p-2.5 text-warning-foreground hover:opacity-60"
            >
              <BellIcon aria-hidden className="size-[13px] shrink-0" />
              <span className="text-xs font-bold">Woke</span>
            </button>
          ) : statusLabel ? (
            <div className="flex flex-row items-center gap-1" data-card-status={statusLabel.label}>
              <span
                role={props.isRouteThread ? undefined : "status"}
                className={cn("text-xs font-bold whitespace-nowrap", (status === "working" || status === "waiting") && "tabular-nums", statusLabel.className)}
              >
                {statusLabel.label}
                {status === "working" || status === "waiting" ? (
                  <Duration startedAt={status === "working" ? resolveThreadWorkingStartedAt(thread) : (thread.latestRun?.completedAt ?? null)} />
                ) : null}
              </span>
              <StatusIcon icon={statusLabel.icon} className={statusLabel.className} />
            </div>
          ) : showsTime ? (
            <TimeLabel at={resolveThreadActivityTimestamp(thread) ?? thread.createdAt} className={cn("text-xs tabular-nums whitespace-nowrap", TERTIARY)} />
          ) : null}
        </div>
      </div>
      <div className="mt-1 flex flex-row items-center gap-2" style={{ paddingLeft: titleTextInset }}>
        {inWorktree ? <GitBranchIcon aria-hidden data-card-worktree="" className={cn("size-[11px] shrink-0", TERTIARY)} /> : null}
        {(status === "failed" || status === "limited") && lastError ? (
          <span className={cn("min-w-0 flex-1 truncate text-xs", status === "limited" ? "text-warning-foreground" : "text-destructive-foreground")}>
            {lastError}
          </span>
        ) : (
          <span className={cn("min-w-0 flex-1 truncate text-xs", TERTIARY)}>{origin}</span>
        )}
        {pr ? (
          <button
            type="button"
            aria-label={prStatus ? prStatus.label + " #" + pr.number : "#" + pr.number}
            onClick={(event) => {
              event.stopPropagation();
              row.onOpenPullRequest(event);
            }}
            className="-m-2.5 flex shrink-0 cursor-pointer flex-row items-center gap-1 p-2.5 hover:opacity-60"
          >
            {prStatus ? <prStatus.Icon aria-hidden className={cn("size-3 shrink-0", prMuted ? QUIET : prStatus.colorClass)} /> : null}
            <span className={cn("text-xs", prMuted || !prStatus ? QUIET : prStatus.colorClass)} style={{ fontFamily: MONO_FONT }}>
              {String(pr.number)}
            </span>
          </button>
        ) : null}
        {props.environmentLabel ? (
          <span className="flex min-w-0 max-w-[40%] shrink flex-row items-center gap-1">
            <EnvironmentMachineIcon
              kind={props.environmentMachine}
              className={cn("size-[11px] shrink-0", props.environmentHueClassName ?? TERTIARY)}
            />
            <span className={cn("shrink truncate text-xs", TERTIARY)}>{props.environmentLabel}</span>
          </span>
        ) : null}
        {provider ? (
          <span className="flex shrink-0 flex-row items-center">
            {previousDrivers.map((driver, index) => (
              // oxlint-disable-next-line react/no-array-index-key -- Provider history can repeat a driver; these decorative icons have no local state.
              <span key={driver + ":" + index} className="-mr-1 opacity-30">
                <ProviderInstanceIcon driverKind={driver} displayName={driver} showBadge={false} badgeContent="none" iconClassName="size-3 shrink-0" />
              </span>
            ))}
            <ProviderInstanceIcon
              driverKind={provider.driverKind}
              displayName={provider.displayName}
              accentColor={provider.accentColor}
              acpRegistryAgentId={provider.acpRegistryAgentId}
              acpRegistryIconUrl={provider.acpRegistryIconUrl}
              showBadge={row.showInstanceBadge}
              badgeContent="none"
              badgeClassName="h-2 min-w-2 px-0"
              iconClassName="size-3.5 shrink-0"
            />
            {providerNameLabel ? (
              <span className={cn("ml-1.5 max-w-[140px] truncate text-xs", TERTIARY)}>{providerNameLabel}</span>
            ) : null}
          </span>
        ) : null}
      </div>
    </>
  );
  return (
    <div data-thread-card="" className="relative z-10 rounded-xl px-3 py-2.5">
      {recede ? <div style={{ opacity: 0.55 }}>{content}</div> : content}
    </div>
  );
}

/** thread-list-v2-label.ts folderName. */
function sidebarFolder(path: string | null | undefined): string | null {
  if (!path?.trim()) return null;
  const segments = path.split(/[\\/]+/).filter(Boolean);
  const last = segments.at(-1);
  return last === undefined || (segments.length === 1 && /^[a-z]:$/i.test(last)) ? null : last;
}

/** SidebarThreadRow's renderCard: one stable function, so the memoized row keeps its identity. */
export function renderThreadListV2Card(row: SidebarRowCardState): ReactNode {
  return <ThreadListV2Card {...row} />;
}
