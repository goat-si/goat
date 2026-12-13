import { useWebT } from "../i18n/index";
// Seam (P3-W): v1 apps/web/src/components/RightPanelTab.tsx @916b5ccc1b2, adapted: an optional tooltip text (a side chat
// tab's "Side N · <parent title>", PRD part3/side-chat.md section 3) and an optional unread dot on the icon (same section).
// P13 Wave A: panelTabKeyAction takes the keyboard event and ignores a key that belongs to an IME composition.
// Everything else verbatim; relative imports point at the
// lifted modules. docs/PROVENANCE.md bridge table.
import { ArtifactsIcon } from "../artifacts/ArtifactIcons.tsx";
import { GalleryIcon } from "../media-gen/icons.tsx";
import type { SourceControlProviderKind } from "@goat2/contracts";
import { pullRequestTabReference } from "./pullRequestTabReference";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/models";
import { useProjects, useServerConfigs, useThreadShells } from "~/state/entities";
import { visibleThreadPullRequests } from "../forge/visibleThreadPullRequests";
import { isImeComposingEvent, type ImeKeyEventLike } from "../ui-state/ime.ts";
import { threadPullRequestKeysEqual } from "@goat2/client-runtime/thread-pull-requests";
import type {
  EnvironmentId,
  PreviewSessionSnapshot,
  PullRequestState,
} from "@goat2/contracts";
import {
  closestCenter,
  DndContext,
  type DragEndEvent,
  PointerSensor,
  useSensor,
  useSensors,
} from "@dnd-kit/core";
import { restrictToFirstScrollableAncestor, restrictToHorizontalAxis } from "@dnd-kit/modifiers";
import { horizontalListSortingStrategy, SortableContext, useSortable } from "@dnd-kit/sortable";
import { CSS } from "@dnd-kit/utilities";
import {
  BrowserUseIcon as Globe2,
  PhoneUseIcon as Smartphone,
} from "./icons/SurfaceUseIcons.tsx";
import {
  FileDiffIcon as FileDiff,
  FilesIcon as Files,
  MessagesSquareIcon,
  TerminalIcon as TerminalSquare,
  XIcon,
  VolumeIcon,
  VolumeOffIcon,
  UsersIcon,
} from "~/components/solar";
import { type MouseEvent as ReactMouseEvent, type ReactNode } from "react";

import type { DesktopPreviewOverlay } from "~/previewStateStore";
import type { RightPanelSurface } from "~/rightPanelStore";
import { cn } from "~/lib/utils";
import { usePerceivedPerfPrewarm } from "~/hooks/usePerceivedPerfPrewarm";
import { AndroidIcon, AppleIcon } from "~/components/Icons";
import { Tooltip, TooltipPopup, TooltipTrigger } from "~/components/ui/tooltip";
import { faviconUrlForOrigin } from "~/lib/favicon";
import { useDeviceState } from "~/state/device";
import { useSharedPullRequestSummary } from "~/state/pullRequests";

import { FaviconImage } from "./preview/PreviewFaviconIcon";
import { previewBridge } from "./preview/previewBridge";
import { PierreEntryIcon } from "./chat/PierreEntryIcon";
import { resolvePullRequestState } from "./pullRequest/pullRequestPresentation";
import { PullRequestGlyph } from "~/components/pullRequest/pullRequestIcons";

/** Forgejo serves pull requests on its web host; other forges key the host from the repository. */
function pullRequestHostOf(
  identity: {
    readonly canonicalKey?: string | undefined;
    readonly locator?: { readonly remoteUrl: string } | undefined;
  },
  kind: SourceControlProviderKind,
): string {
  if (kind === "forgejo") {
    try {
      const remote = new URL(identity.locator?.remoteUrl ?? "");
      if (remote.protocol === "http:" || remote.protocol === "https:") {
        return remote.host.toLowerCase();
      }
    } catch {
      // SSH remotes do not name the web host.
    }
  }
  const host = identity.canonicalKey?.split("/")[0]?.trim();
  return host === undefined || host.length === 0 ? kind : host.toLowerCase();
}

export interface PullRequestTabStatus {
  projectId: string;
  repository: string;
  number: number;
  state: PullRequestState;
  isDraft: boolean;
}

export type PullRequestTabStatusSeed = Pick<PullRequestTabStatus, "state" | "isDraft">;

const TAB_DRAG_MODIFIERS = [restrictToHorizontalAxis, restrictToFirstScrollableAncestor];

export type TabAudioState = "none" | "audible" | "muted";

export function tabAudioState(overlay: DesktopPreviewOverlay | null): TabAudioState {
  if (!overlay || (!overlay.audible && !overlay.audioMuted)) return "none";
  return overlay.audioMuted ? "muted" : "audible";
}

function PreviewFavicon({ capturedUrl, url }: { capturedUrl: string | null; url: string | null }) {
  const publicProviderUrl = faviconUrlForOrigin(url, 32);
  return (
    <FaviconImage
      sources={[capturedUrl, publicProviderUrl]}
      fallback={<Globe2 className="size-3 shrink-0" />}
      className="size-3 shrink-0 rounded-sm object-contain"
    />
  );
}

function sameOrigin(left: string, right: string): boolean {
  try {
    return new URL(left).origin === new URL(right).origin;
  } catch {
    return false;
  }
}

export function previewFaviconOf(
  surface: RightPanelSurface,
  sessions: Readonly<Record<string, PreviewSessionSnapshot>>,
  desktopByTabId: Readonly<Record<string, DesktopPreviewOverlay>>,
): { url: string | null; capturedUrl: string | null } {
  const snapshot =
    surface.kind === "preview" && surface.resourceId ? sessions[surface.resourceId] : null;
  const url = !snapshot || snapshot.navStatus._tag === "Idle" ? null : snapshot.navStatus.url;
  const favicon = snapshot ? (desktopByTabId[snapshot.tabId]?.favicon ?? null) : null;
  const capturedUrl = favicon && url && sameOrigin(favicon.pageUrl, url) ? favicon.dataUrl : null;
  return { url, capturedUrl };
}

function SurfaceIcon({
  surface,
  previewUrl,
  previewCapturedUrl,
  theme,
  environmentId,
  pullRequestStatusSeed,
}: {
  surface: RightPanelSurface;
  previewUrl: string | null;
  previewCapturedUrl: string | null;
  theme: "light" | "dark";
  environmentId: EnvironmentId | null;
  pullRequestStatusSeed: PullRequestTabStatusSeed | undefined;
}) {
  switch (surface.kind) {
    case "agents":
      return <UsersIcon className="size-3 shrink-0" />;
    case "preview":
      return <PreviewFavicon capturedUrl={previewCapturedUrl} url={previewUrl} />;
    case "diff":
      return <FileDiff className="size-3 shrink-0" />;
    case "files":
      return <Files className="size-3 shrink-0" />;
    case "file":
      return (
        <PierreEntryIcon
          pathValue={surface.relativePath}
          kind="file"
          theme={theme}
          className="size-3"
        />
      );
    case "terminal":
      return <TerminalSquare className="size-3 shrink-0" />;
    case "pull-request":
      return (
        <PullRequestSurfaceIcon
          surface={surface}
          environmentId={environmentId}
          seed={pullRequestStatusSeed}
        />
      );
    case "pull-requests":
      return <PullRequestGlyph.link className="size-3 shrink-0" />;
    case "side-chat":
      return <MessagesSquareIcon className="size-3 shrink-0" />;
    case "artifact":
      return <ArtifactsIcon size={12} />;
    case "media":
      return <GalleryIcon className="size-3 shrink-0" />;
    case "device":
      return surface.target?.platform === "ios" ? (
        <AppleIcon className="size-3 shrink-0" />
      ) : surface.target?.platform === "android" ? (
        <AndroidIcon className="size-3 shrink-0" />
      ) : (
        <Smartphone className="size-3 shrink-0" />
      );
  }
}

export function resolvePullRequestTabLink(
  threads: readonly Pick<EnvironmentThreadShell, "environmentId" | "pullRequests">[],
  environmentId: EnvironmentId | null,
  host: string | null,
  reference: { repository: string; number: number },
) {
  if (environmentId === null || host === null) return undefined;
  const target = { host, repository: reference.repository, number: reference.number };
  let newest: EnvironmentThreadShell["pullRequests"][number] | undefined;
  for (const thread of threads) {
    if (thread.environmentId !== environmentId) continue;
    for (const link of visibleThreadPullRequests(thread.pullRequests)) {
      if (!threadPullRequestKeysEqual(link, target)) continue;
      if (
        newest === undefined ||
        (link.snapshot?.syncedAt ?? "") > (newest.snapshot?.syncedAt ?? "")
      )
        newest = link;
    }
  }
  return newest;
}

function PullRequestSurfaceIcon({
  surface,
  environmentId,
  seed,
}: {
  surface: Extract<RightPanelSurface, { kind: "pull-request" }>;
  environmentId: EnvironmentId | null;
  seed: PullRequestTabStatusSeed | undefined;
}) {
  const resolvedEnvironmentId =
    (surface.environmentId as EnvironmentId | undefined) ?? environmentId;
  const projects = useProjects();
  const configs = useServerConfigs();
  const capabilities =
    resolvedEnvironmentId === null
      ? undefined
      : configs.get(resolvedEnvironmentId)?.environment.capabilities;
  const threads = useThreadShells(capabilities?.threadPullRequests === true);
  const project = projects.find(
    (entry) => entry.environmentId === resolvedEnvironmentId && entry.id === surface.projectId,
  );
  const identity = project?.repositoryIdentity;
  const host =
    surface.host ??
    (identity?.provider
      ? pullRequestHostOf(identity, identity.provider as SourceControlProviderKind)
      : null);
  const linkedSnapshot =
    capabilities?.threadPullRequests === true
      ? (resolvePullRequestTabLink(threads, resolvedEnvironmentId, host, surface)?.snapshot ?? null)
      : null;
  const reference = pullRequestTabReference(surface);
  const sharedSummary = useSharedPullRequestSummary(resolvedEnvironmentId, reference, false);
  const status = linkedSnapshot ?? sharedSummary ?? seed ?? null;
  if (status === null) {
    return <PullRequestGlyph.pullRequest className="size-3 shrink-0 text-muted-foreground" />;
  }
  const presentation = resolvePullRequestState({
    state: status.state,
    isDraft: status.isDraft ?? seed?.isDraft ?? false,
  });
  return <presentation.Icon className={cn("size-3 shrink-0", presentation.toneClassName)} />;
}

export type PanelTabKeyAction =
  | { readonly type: "focus"; readonly index: number }
  | { readonly type: "activate" }
  | { readonly type: "close" };

/** What the panel tab rule reads from a keydown: the key and its IME composition flags. */
export type PanelTabKeyEvent = ImeKeyEventLike & { readonly key: string };

/**
 * Keyboard behavior for the panel tab list. Arrows move focus without opening the tab, since a
 * browser or terminal surface is costly to start; Enter or Space opens it and Delete closes it.
 * A key that belongs to an IME composition does nothing.
 */
export function panelTabKeyAction(
  event: PanelTabKeyEvent,
  index: number,
  count: number,
): PanelTabKeyAction | null {
  if (count === 0 || isImeComposingEvent(event)) return null;
  switch (event.key) {
    case "ArrowRight":
      return { type: "focus", index: (index + 1) % count };
    case "ArrowLeft":
      return { type: "focus", index: (index - 1 + count) % count };
    case "Home":
      return { type: "focus", index: 0 };
    case "End":
      return { type: "focus", index: count - 1 };
    case "Enter":
    case " ":
      return { type: "activate" };
    case "Delete":
    case "Backspace":
      return { type: "close" };
    default:
      return null;
  }
}

export function SortableTabList(props: {
  surfaces: readonly RightPanelSurface[];
  onMove: ((surfaceId: string, toIndex: number) => void) | undefined;
  children: ReactNode;
  onDragStart: () => void;
}) {
  const sensors = useSensors(useSensor(PointerSensor, { activationConstraint: { distance: 6 } }));
  const surfaceIds = props.surfaces.map((surface) => surface.id);
  const { onMove, surfaces } = props;
  const handleDragEnd = ({ active, over }: DragEndEvent) => {
    if (!over || active.id === over.id) return;
    const toIndex = surfaces.findIndex((surface) => surface.id === over.id);
    if (toIndex >= 0) onMove?.(String(active.id), toIndex);
  };
  return (
    <DndContext
      sensors={sensors}
      collisionDetection={closestCenter}
      modifiers={TAB_DRAG_MODIFIERS}
      onDragEnd={handleDragEnd}
      onDragStart={props.onDragStart}
      // The drag announcer (role=status) lives on body: inside the tab list it is a child a tablist may not have.
      accessibility={{ container: document.body }}
    >
      <SortableContext items={surfaceIds} strategy={horizontalListSortingStrategy}>
        {props.children}
      </SortableContext>
    </DndContext>
  );
}

interface RightPanelTabHandlers {
  onActivate: (surface: RightPanelSurface) => void;
  onPrewarm?: ((surface: RightPanelSurface) => void) | undefined;
  onClose: (surface: RightPanelSurface, pointer: boolean) => void;
  onAuxClick: (event: ReactMouseEvent, surface: RightPanelSurface) => void;
  onContextMenu: (event: ReactMouseEvent, surface: RightPanelSurface) => void;
  onStartRename: (surfaceId: string) => void;
  onFinishRename: (surfaceId: string, title: string) => void;
}

// Chromium on Linux only suppresses primary-selection paste when mouseup is cancelled.
function preventTabMiddleButtonDefault(event: ReactMouseEvent) {
  if (event.button !== 1) return;
  event.preventDefault();
}

// One tab owns its sortable state and receives only its own values, so the
// compiled subtree is reused unless this tab's surface, title or state changed.
// The handlers must be stable: the tab list re-renders on every parent render.
export function RightPanelTab(
  props: RightPanelTabHandlers & {
    surface: RightPanelSurface;
    width: number;
    dragDisabled: boolean;
    active: boolean;
    pending: boolean;
    title: string;
    audio: TabAudioState;
    /** A browser tab whose page sleeps to save memory; it wakes when shown. */
    sleeping?: boolean | undefined;
    canToggleAudio: boolean;
    audioRuntimeTabId: string | null;
    previewUrl: string | null;
    previewCapturedUrl: string | null;
    theme: "light" | "dark";
    environmentId: EnvironmentId | null;
    pullRequestStatusSeed: PullRequestTabStatusSeed | undefined;
    renaming: boolean;
    canRename: boolean;
    ownsDesktopTitleBar: boolean;
    tabId: string;
    panelId: string;
    /** GOAT 2: tooltip text instead of the title (side chat tabs). */
    tooltip?: string | undefined;
    /** GOAT 2: an answer not seen yet (a hidden Side tab): the blue #0169CC dot on the icon (PRD part3/side-chat.md section 3). */
    unread?: boolean | undefined;
  },
) {
  const t = useWebT();
  const {
    surface,
    title,
    audio,
    audioRuntimeTabId,
    onActivate,
    onPrewarm,
    onClose,
    onAuxClick,
    onContextMenu,
    onStartRename,
    onFinishRename,
  } = props;
  const narrow = props.width < 120;
  const { listeners, setNodeRef, transform, transition, isDragging } = useSortable({
    id: surface.id,
    disabled: props.dragDisabled,
  });
  const prewarm = usePerceivedPerfPrewarm({
    hook: "right-panel-tab",
    key: `${surface.kind}:${surface.id}`,
    prewarm: () => onPrewarm?.(surface),
    enabled: !props.active && !isDragging && onPrewarm !== undefined,
  });
  const content = (
    <>
      <span
        className={cn(
          "relative flex shrink-0 items-center justify-center",
          narrow ? "size-4" : "size-5",
          props.sleeping && "opacity-50",
        )}
        data-sleeping={props.sleeping ? "" : undefined}
      >
        <SurfaceIcon
          surface={surface}
          previewUrl={props.previewUrl}
          previewCapturedUrl={props.previewCapturedUrl}
          theme={props.theme}
          environmentId={props.environmentId}
          pullRequestStatusSeed={props.pullRequestStatusSeed}
        />
        {props.pending ? (
          <span
            className="absolute -right-0.5 -bottom-0.5 size-1.5 rounded-full bg-current"
            aria-hidden
          />
        ) : null}
        {props.unread ? (
          <span
            data-unread-dot=""
            className="absolute -top-0.5 -right-0.5 size-1.5 rounded-full"
            style={{ backgroundColor: "var(--goat2-accent-blue, #0169CC)" }}
            aria-hidden
          />
        ) : null}
      </span>
      {props.renaming ? (
        <input
          aria-label={t("rightPanel.deviceTabName")}
          className="min-w-0 flex-1 rounded-sm bg-background px-1 outline-none ring-1 ring-inset ring-ring"
          defaultValue={title}
          ref={(element) => {
            element?.focus();
            element?.select();
          }}
          onBlur={(event) => onFinishRename(surface.id, event.currentTarget.value)}
          onClick={(event) => event.stopPropagation()}
          onKeyDown={(event) => {
            event.stopPropagation();
            if (event.nativeEvent.isComposing || event.keyCode === 229) return;
            if (event.key === "Enter") event.currentTarget.blur();
            if (event.key === "Escape") {
              event.currentTarget.value = title;
              event.currentTarget.blur();
            }
          }}
        />
      ) : (
        <Tooltip>
          <TooltipTrigger render={<span className="min-w-0 flex-1 truncate">{title}</span>} />
          <TooltipPopup>
            {surface.kind === "device" ? (
              <DeviceTabTooltip
                surface={surface}
                environmentId={props.environmentId}
                title={title}
              />
            ) : (
              props.sleeping ? (
                <div className="flex flex-col gap-0.5">
                  <span>{props.tooltip ?? title}</span>
                  <span className="text-muted-foreground">{t("rightPanel.tabSleeping")}</span>
                </div>
              ) : (
                (props.tooltip ?? title)
              )
            )}
          </TooltipPopup>
        </Tooltip>
      )}
    </>
  );
  return (
    // The tab and its mouse-only audio / close buttons are siblings, so the tab holds no interactive descendants
    // (WCAG 4.1.2); the wrapper carries the tab's look. Keyboard: Delete or Backspace on the tab closes it.
    <div
      role="presentation"
      data-right-panel-tab=""
      ref={(node) => {
        setNodeRef(node);
        return prewarm.ref(node);
      }}
      style={{ width: props.width, transform: CSS.Translate.toString(transform), transition }}
      // Pointer handling stays on the whole visual tab (its padding included), as before the split; the buttons stop
      // their own events.
      onClick={() => onActivate(surface)}
      onDoubleClick={() => {
        if (surface.kind === "device" && props.canRename) onStartRename(surface.id);
      }}
      onMouseDown={preventTabMiddleButtonDefault}
      onMouseUp={preventTabMiddleButtonDefault}
      onAuxClick={(event) => onAuxClick(event, surface)}
      onContextMenu={(event) => onContextMenu(event, surface)}
      {...listeners}
      onPointerEnter={(event) => {
        (listeners as { readonly onPointerEnter?: (e: typeof event) => void } | undefined)?.onPointerEnter?.(event);
        prewarm.onPointerEnter(event);
      }}
      onPointerLeave={(event) => {
        (listeners as { readonly onPointerLeave?: (e: typeof event) => void } | undefined)?.onPointerLeave?.(event);
        prewarm.onPointerLeave(event);
      }}
      onPointerDown={(event) => {
        (listeners as { readonly onPointerDown?: (e: typeof event) => void } | undefined)?.onPointerDown?.(event);
        prewarm.onPointerDown();
      }}
      onFocus={(event) => {
        (listeners as { readonly onFocus?: (e: typeof event) => void } | undefined)?.onFocus?.(event);
        prewarm.onFocus(event);
      }}
      onBlur={(event) => {
        (listeners as { readonly onBlur?: (e: typeof event) => void } | undefined)?.onBlur?.(event);
        prewarm.onBlur();
      }}
      className={cn(
        "cursor-pointer group/tab flex h-8 shrink-0 select-none items-center rounded-(--control-radius) text-sm transition-colors",
        narrow ? "gap-1 px-1.5" : "gap-1.5 pr-2.5 pl-1.5",
        props.ownsDesktopTitleBar && "[-webkit-app-region:no-drag]",
        props.active
          ? "bg-accent text-foreground ring-1 ring-inset ring-border"
          : "text-muted-foreground hover:bg-accent/60 hover:text-foreground active:bg-accent/80",
        isDragging && "relative z-10 shadow-sm",
      )}
    >
      <div
        role="tab"
        id={props.tabId}
        aria-label={title}
        aria-selected={props.active}
        aria-description={[props.unread ? t("rightPanel.newAnswer") : null, audio === "muted" ? t("rightPanel.audioMuted") : audio === "audible" ? t("rightPanel.audioPlaying") : null, props.sleeping ? t("rightPanel.tabSleeping") : null].filter(Boolean).join(", ") || undefined}
        aria-controls={props.active ? props.panelId : undefined}
        tabIndex={props.active ? 0 : -1}
        data-active-tab={props.active}
        aria-keyshortcuts={props.canToggleAudio && audioRuntimeTabId ? "Delete Backspace M" : "Delete Backspace"}
        className={cn(
          "flex h-8 min-w-0 flex-1 items-center rounded-(--control-radius) outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring",
          narrow ? "gap-1" : "gap-1.5",
        )}
      >
        {content}
      </div>
      {audio === "none" || !audioRuntimeTabId ? null : (
        <Tooltip>
          <TooltipTrigger
            render={
              <button
                type="button"
                tabIndex={-1}
                aria-hidden="true"
                className={cn(
                  "cursor-pointer flex shrink-0 items-center justify-center rounded-md hover:bg-muted",
                  narrow ? "size-4" : "size-5",
                )}
                onPointerDown={(event) => event.stopPropagation()}
                aria-label={audio === "muted" ? t("rightPanel.unmuteTitle", { title }) : t("rightPanel.muteTitle", { title })}
                onClick={(event) => {
                  event.stopPropagation();
                  void previewBridge
                    ?.setAudioMuted(audioRuntimeTabId, audio !== "muted")
                    .catch(() => undefined);
                }}
              >
                {audio === "muted" ? (
                  <VolumeOffIcon className="size-3.5" />
                ) : (
                  <VolumeIcon className="size-3.5" />
                )}
              </button>
            }
          />
          <TooltipPopup>{audio === "muted" ? t("browser.preview.unmuteTab") : t("browser.preview.muteTab")}</TooltipPopup>
        </Tooltip>
      )}
      <button
        type="button"
        aria-label={t("rightPanel.closeTitle", { title })}
        tabIndex={-1}
        aria-hidden="true"
        className={cn(
          "flex size-5 shrink-0 cursor-pointer items-center justify-center rounded-md hover:bg-muted focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring",
          !props.active &&
            (narrow
              ? "invisible"
              : "invisible group-hover/tab:visible group-focus-within/tab:visible [@media(hover:none)]:visible"),
        )}
        onPointerDown={(event) => event.stopPropagation()}
        onClick={(event) => {
          event.stopPropagation();
          onClose(surface, event.detail > 0 && !window.matchMedia("(pointer: coarse)").matches);
        }}
      >
        <XIcon className="size-3.5" />
      </button>
    </div>
  );
}

function DeviceTabTooltip(props: {
  surface: Extract<RightPanelSurface, { kind: "device" }>;
  environmentId: EnvironmentId | null;
  title: string;
}) {
  const t = useWebT();
  const target = props.surface.target;
  const { state } = useDeviceState(target ? props.environmentId : null);
  const device = target
    ? state.devices.find((entry) => entry.hostId === target.hostId && entry.id === target.deviceId)
    : undefined;
  const host = target ? state.hosts.find((entry) => entry.id === target.hostId) : undefined;
  return (
    <div className="flex flex-col gap-0.5">
      <span>{props.title}</span>
      {target ? (
        <span className="text-muted-foreground">
          {host?.label ?? t("rightPanel.deviceHost")} ·{" "}
          {device?.version ?? (target.platform === "ios" ? "iOS" : "Android")}
        </span>
      ) : null}
    </div>
  );
}
