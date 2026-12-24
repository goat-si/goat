import { prefersReducedMotion } from "~/lib/reducedMotion.ts";
import type { DraftSshDestination } from "../composerDraftStore";
import { findSavedSshWorktreeOption, type SavedSshWorktreeOption } from "../lib/sshWorktree";
import { WorkspaceMenuItems } from "./WorkspaceMenuItems";
import { writeTextToClipboard } from "../hooks/useCopyToClipboard";
import { formatFilePathForClipboard } from "@goat2/client/media-actions";
import { readLocalApi } from "../localApi";
import { stackedThreadToast, toastManager } from "./ui/toast";
import { useWebT, webT } from "~/timeline/webI18n";
import { ComposerContextLabel } from "./ComposerContextLabel";
import { scopeProjectRef } from "@goat2/client/scoped-refs";
import type { EnvironmentId, ProjectId, ThreadId } from "@goat2/contracts";
import {
  ChevronDownIcon,
  FolderGitIcon as FolderGit2Icon,
  FolderGitIcon,
  FolderIcon,
  PlusIcon,
  ScaleIcon,
} from "~/components/solar";
import {
  type Ref,
  type MouseEvent as ReactMouseEvent,
  memo,
  useImperativeHandle,
  useRef,
  useState,
} from "react";
import { flushSync } from "react-dom";

import { type DraftId } from "../composerDraftStore";
import { EnvironmentMachineIcon } from "./EnvironmentMachineIcon";
import { useProject } from "../state/entities";
import {
  ADD_TO_MACHINE_LABEL_CLASS,
  type EnvMode,
  type EnvironmentOption,
  resolveContextStripLabelsCompact,
  resolveCurrentWorkspaceLabel,
  resolveWorkspaceChipLabel,
  resolveSshWorkspaceLabel,
  shouldShowEnvironmentIndicator,
} from "./BranchToolbar.logic";
import {
  BranchToolbarBranchSelector,
  type BranchToolbarBranchSelectorHandle,
} from "./BranchToolbarBranchSelector";
import { BranchToolbarEnvironmentSelector } from "./BranchToolbarEnvironmentSelector";
import { openAddProjectToMachine } from "./AddProjectToMachineDialog";
import { type AddProjectTarget, useAddProjectTargets } from "../hooks/useAddProjectTargets";
import { type MachineWithoutProject, machineArrivalLabel } from "../lib/runOnArrival";
import { BranchToolbarEnvModeSelector } from "./BranchToolbarEnvModeSelector";
import { ThreadDetailsControl } from "./chat/ThreadDetailsControl";
import {
  THREAD_DETAILS_PANEL_ICON_CLASS,
  THREAD_DETAILS_PANEL_LOCKED_ROW_CLASS,
} from "./chat/threadDetailsPanelStyles";
import { ComposerControl } from "./chat/ComposerControl";
import {
  Menu,
  MenuGroup,
  MenuGroupLabel,
  MenuItem,
  MenuPopup,
  MenuRadioGroup,
  MenuRadioItem,
  MenuSeparator,
  MenuSub,
  MenuSubPopup,
  MenuSubTrigger,
  MenuTrigger,
} from "./ui/menu";
import { Separator } from "./ui/separator";
import { Tooltip, TooltipPopup, TooltipTrigger } from "./ui/tooltip";
import { ComposerSurface } from "./chat/ComposerSurface";
import { useComposerMenuProps } from "./chat/composerEventScope";
import { measureRestingComposerControls } from "./chat/restingComposerControlsMeasurement";
import { resolveRestingComposerControlsNaturalWidth } from "./composerFooterLayout";
import { cn } from "~/lib/utils";
import { observeResize } from "~/lib/observeResize";

export interface BranchToolbarHandle {
  openBranchPicker: () => void;
}

const EMPTY_SSH_OPTIONS: ReadonlyArray<SavedSshWorktreeOption> = [];
const EMPTY_MACHINES: readonly MachineWithoutProject[] = [];

interface BranchToolbarProps {
  sshDestination?: DraftSshDestination | null | undefined;
  sshOptions?: ReadonlyArray<SavedSshWorktreeOption> | undefined;
  sshDisabledReason?: string | null | undefined;
  onSshDestinationChange?: ((destination: DraftSshDestination) => void) | undefined;

  layout?: "composer" | "panel";
  panelSection?: "all" | "workspace" | "branch";
  forceNewWorktree?: boolean;
  ref?: Ref<BranchToolbarHandle>;
  environmentId: EnvironmentId;
  threadId: ThreadId;
  projectId: ProjectId;
  worktreePath: string | null;
  isServerThread: boolean;
  showGitControls: boolean;
  draftId?: DraftId;
  onEnvModeChange: (mode: EnvMode) => void;
  envMode: EnvMode;
  activeThreadBranchOverride?: string | null;
  onActiveThreadBranchOverrideChange?: (branch: string | null) => void;
  startFromOrigin: boolean;
  onStartFromOriginChange: (startFromOrigin: boolean) => void;
  autoEnvironmentLabel?: string | undefined;
  onAutoEnvironment?: (() => void) | undefined;
  envLocked: boolean;
  onCheckoutPullRequestRequest?: (reference: string) => void;
  onComposerFocusRequest?: () => void;
  availableEnvironments?: readonly EnvironmentOption[];
  /** Connected machines without this project; picking one brings the project there. */
  environmentsWithoutProject?: readonly MachineWithoutProject[];
  onEnvironmentChange?: (environmentId: EnvironmentId) => void;
  composerControlsHostRef?: (element: HTMLDivElement | null) => void;
  contextStripVisible?: boolean;
  /**
   * GOAT 2: pack the workspace and branch controls at the strip's start. The New chat footer flattens this strip into
   * its own, whose trailing Open terminal ghost owns the right end (mux.css grows it); v1's grow + ml-auto split the
   * free space with that ghost and left the branch picker in the middle of the strip.
   */
  packStart?: boolean;
}

function showWorkspaceContextMenu(event: ReactMouseEvent, workspacePath: string) {
  const api = readLocalApi();
  if (!api) return;
  event.preventDefault();
  event.stopPropagation();
  void api.contextMenu
    .show([{ id: "copy-path", label: webT("sidebar.workspace.copyFullPath"), icon: "copy" }], {
      x: event.clientX,
      y: event.clientY,
    })
    .then((action) => {
      if (action !== "copy-path") return;
      const clipboardPath = formatFilePathForClipboard(workspacePath);
      void writeTextToClipboard(clipboardPath, "workspace path").then(
        (didCopy) => {
          if (didCopy) {
            toastManager.add({
              type: "success",
              title: webT("sidebar.copied.path"),
              description: clipboardPath,
            });
          }
        },
        (error: unknown) => {
          toastManager.add(
            stackedThreadToast({
              type: "error",
              title: webT("sidebar.workspace.copyPathFailed"),
              description:
                error instanceof Error ? error.message : webT("sidebar.workspace.copyErrorFallback"),
            }),
          );
        },
      );
    });
}

interface RunContextSelectorProps {
  sshDestination?: DraftSshDestination | null | undefined;
  sshOptions?: ReadonlyArray<SavedSshWorktreeOption> | undefined;
  sshDisabledReason?: string | null | undefined;
  onSshDestinationChange?: ((destination: DraftSshDestination) => void) | undefined;

  displayMode?: "toolbar" | "panel";
  workspaceRoot?: string;
  forceNewWorktree: boolean;
  /** False when the folder has no repository a worktree could come from. */
  offersWorkspaceModes: boolean;
  autoEnvironmentLabel?: string | undefined;
  onAutoEnvironment?: (() => void) | undefined;
  envLocked: boolean;
  envModeLocked: boolean;
  environmentId: EnvironmentId;
  availableEnvironments: readonly EnvironmentOption[] | undefined;
  environmentsWithoutProject: readonly MachineWithoutProject[];
  onArriveOnMachine: ((machine: MachineWithoutProject) => void) | undefined;
  showEnvironmentPicker: boolean;
  showEnvironmentIndicator: boolean;
  onEnvironmentChange: ((environmentId: EnvironmentId) => void) | undefined;
  effectiveEnvMode: EnvMode;
  activeWorktreePath: string | null;
  onEnvModeChange: (mode: EnvMode) => void;
  addTargets: readonly AddProjectTarget[];
  onAddToMachine: (environmentId: EnvironmentId) => void;
}

const RunContextSelector = memo(function RunContextSelector({
  displayMode = "toolbar",
  workspaceRoot,
  forceNewWorktree: requestedForceNewWorktree,
  offersWorkspaceModes,
  autoEnvironmentLabel,
  onAutoEnvironment,
  envLocked,
  envModeLocked,
  environmentId,
  availableEnvironments,
  environmentsWithoutProject,
  showEnvironmentPicker,
  showEnvironmentIndicator,
  onEnvironmentChange,
  effectiveEnvMode: requestedEnvMode,
  activeWorktreePath,
  onEnvModeChange,
  sshDestination = null,
  sshOptions = EMPTY_SSH_OPTIONS,
  sshDisabledReason = null,
  onSshDestinationChange,
  addTargets,
  onAddToMachine,
  onArriveOnMachine,
}: RunContextSelectorProps) {
  const t = useWebT();
  const composerFloatingLayerProps = useComposerMenuProps();
  const activeEnvironment =
    availableEnvironments?.find((env) => env.environmentId === environmentId) ?? null;
  // A folder no worktree can come from runs threads in place, whatever mode was requested.
  const forceNewWorktree = offersWorkspaceModes && requestedForceNewWorktree;
  const effectiveEnvMode = offersWorkspaceModes ? requestedEnvMode : "local";
  const WorkspaceIcon =
    effectiveEnvMode === "worktree"
      ? FolderGit2Icon
      : activeWorktreePath && offersWorkspaceModes
        ? FolderGitIcon
        : FolderIcon;
  const workspaceLabel = resolveSshWorkspaceLabel({
    sshSelected: sshDestination !== null,
    savedLabel: findSavedSshWorktreeOption(sshOptions, sshDestination)?.label ?? null,
    workspaceLabel: resolveWorkspaceChipLabel({
      forceNewWorktree,
      activeWorktreePath,
      effectiveEnvMode,
      activeEnvironment,
    }, t),
  }, t);
  const isPanel = displayMode === "panel";
  const workspaceModesLocked = envModeLocked || !offersWorkspaceModes;
  const isLocked = envLocked || (workspaceModesLocked && (!isPanel || !showEnvironmentPicker));
  const workspacePath =
    forceNewWorktree || (effectiveEnvMode === "worktree" && !activeWorktreePath)
      ? null
      : (activeWorktreePath ?? workspaceRoot);
  const handleContextMenu = (event: ReactMouseEvent) => {
    if (isPanel && workspacePath) {
      showWorkspaceContextMenu(event, workspacePath);
    }
  };
  const workspaceIcon = (
    <Tooltip>
      <TooltipTrigger render={<span className="inline-flex shrink-0" />}>
        <WorkspaceIcon
          className={isPanel ? THREAD_DETAILS_PANEL_ICON_CLASS : "size-3 shrink-0 mx-0!"}
        />
      </TooltipTrigger>
      <TooltipPopup>
        {isPanel
          ? forceNewWorktree
            ? t("thread.runContext.eachModelWorktree")
            : (workspacePath ?? workspaceLabel)
          : workspaceLabel}
      </TooltipPopup>
    </Tooltip>
  );
  const environmentIcon = (
    <Tooltip>
      <TooltipTrigger render={<span className="inline-flex shrink-0" />}>
        {autoEnvironmentLabel ? (
          <ScaleIcon
            className={isPanel ? THREAD_DETAILS_PANEL_ICON_CLASS : "size-3 shrink-0 mx-0!"}
            aria-hidden="true"
          />
        ) : (
          <EnvironmentMachineIcon
            kind={activeEnvironment?.machine ?? "server"}
            // Wide machine glyphs need a little more box to match the square row icons.
            className={
              isPanel
                ? cn(THREAD_DETAILS_PANEL_ICON_CLASS, "-mx-px size-4.5")
                : "size-3 shrink-0 mx-0!"
            }
          />
        )}
      </TooltipTrigger>
      <TooltipPopup>{autoEnvironmentLabel ?? activeEnvironment?.label ?? t("newThread.runOn")}</TooltipPopup>
    </Tooltip>
  );
  const runContextLabel = isPanel
    ? t("thread.runContext.label", {
        context: [autoEnvironmentLabel ?? activeEnvironment?.label, workspaceLabel].filter(Boolean).join(", "),
      })
    : undefined;
  const icon = !showEnvironmentIndicator ? (
    workspaceIcon
  ) : isPanel ? (
    environmentIcon
  ) : (
    // Button's SVG margins consume 4px of the gap; mx-0! restores the intended 2px.
    <span className="inline-flex shrink-0 items-center gap-0.5">
      {environmentIcon}
      {workspaceIcon}
    </span>
  );
  const triggerContent = (
    <>
      {icon}
      {isPanel ? (
        <ComposerContextLabel displayMode={displayMode} collapseWhenCompact={false}>
          {workspaceLabel}
        </ComposerContextLabel>
      ) : (
        // The strip cuts this label when it is short of room, so hovering it shows the whole text.
        <Tooltip>
          <TooltipTrigger render={<span className="inline-flex min-w-0" />}>
            <ComposerContextLabel collapseWhenCompact={false}>{workspaceLabel}</ComposerContextLabel>
          </TooltipTrigger>
          <TooltipPopup side="top">{workspaceLabel}</TooltipPopup>
        </Tooltip>
      )}
      {/* Trailing in the panel, so every row label starts on the same edge. */}
      {isPanel && showEnvironmentIndicator ? workspaceIcon : null}
    </>
  );

  if (isLocked) {
    return (
      <span
        className={cn(
          "inline-flex h-7 min-w-0 max-w-[48%] flex-initial items-center justify-start gap-1 rounded-md border border-transparent px-1.75 font-normal text-foreground/70 text-xs sm:h-6 dark:text-muted-foreground",
          isPanel && "max-w-full",
          isPanel && THREAD_DETAILS_PANEL_LOCKED_ROW_CLASS,
        )}
        onContextMenu={handleContextMenu}
        aria-label={runContextLabel}
        data-composer-context-control
      >
        {triggerContent}
      </span>
    );
  }

  return (
    <Menu>
      <MenuTrigger
        render={isPanel ? <ThreadDetailsControl part="select" /> : <ComposerControl size="xs" />}
        className={isPanel ? undefined : "min-w-0 max-w-[48%] flex-initial justify-start"}
        onContextMenu={handleContextMenu}
        onMouseDownCapture={
          isPanel
            ? (event) => {
                if (event.button !== 0 || event.ctrlKey) event.stopPropagation();
              }
            : undefined
        }
        aria-label={runContextLabel}
        data-composer-context-control
        data-composer-shortcut={[
          showEnvironmentPicker && !envLocked ? "composer.host" : "",
          !workspaceModesLocked ? "composer.workspace" : "",
        ].join(" ")}
      >
        {triggerContent}
        {!isPanel ? <ChevronDownIcon className="size-3 shrink-0 mx-0!" /> : null}
      </MenuTrigger>
      <MenuPopup
        align="start"
        side={isPanel ? "bottom" : "top"}
        className={isPanel ? "w-(--anchor-width)" : undefined}
        {...(!isPanel ? composerFloatingLayerProps : {})}
      >
        {/* Workspace comes first so a long machine list cannot push it out of reach. */}
        {offersWorkspaceModes ? (
          <WorkspaceMenuItems
            envMode={effectiveEnvMode}
            locked={envModeLocked}
            forceNewWorktree={forceNewWorktree}
            localLabel={resolveCurrentWorkspaceLabel(activeWorktreePath, t)}
            sshDestination={sshDestination}
            sshOptions={sshOptions}
            sshDisabledReason={sshDisabledReason}
            onEnvModeChange={onEnvModeChange}
            onSshDestinationChange={(destination) => onSshDestinationChange?.(destination)}
          />
        ) : null}
        {availableEnvironments &&
        ((showEnvironmentPicker && onEnvironmentChange) || addTargets.length > 0) ? (
          <>
            {offersWorkspaceModes ? <MenuSeparator /> : null}
            <MenuGroup>
              <MenuGroupLabel>{t("newThread.runOn")}</MenuGroupLabel>
              <MenuRadioGroup
                value={autoEnvironmentLabel ? "auto" : environmentId}
                onValueChange={(value) =>
                  value === "auto"
                    ? onAutoEnvironment?.()
                    : onEnvironmentChange?.(value as EnvironmentId)
                }
              >
                {onAutoEnvironment && (
                  <MenuRadioItem
                    value="auto"
                    disabled={envLocked}
                    closeOnClick
                    onClick={() => {
                      if (autoEnvironmentLabel) onAutoEnvironment?.();
                    }}
                  >
                    <span className="flex min-w-0 items-center gap-1.5">
                      <ScaleIcon className="size-3" aria-hidden="true" />
                      <span className="min-w-0 truncate">
                        {autoEnvironmentLabel ?? t("thread.runContext.autoBalance")}
                      </span>
                    </span>
                  </MenuRadioItem>
                )}
                {availableEnvironments.map((env) => (
                  <MenuRadioItem
                    key={env.environmentId}
                    disabled={
                      envLocked || (!onEnvironmentChange && env.environmentId !== environmentId)
                    }
                    value={env.environmentId}
                    closeOnClick
                  >
                    <span className="flex min-w-0 items-center gap-1.5">
                      <EnvironmentMachineIcon kind={env.machine} className="size-3" />
                      <span className="min-w-0 truncate">{env.label}</span>
                    </span>
                  </MenuRadioItem>
                ))}
              </MenuRadioGroup>
              {environmentsWithoutProject.map((env) => (
                <MenuItem
                  key={env.environmentId}
                  disabled={envLocked || !onArriveOnMachine || env.arrival.kind === "unavailable"}
                  closeOnClick
                  onClick={() => onArriveOnMachine?.(env)}
                >
                  <span className="flex min-w-0 items-center gap-1.5">
                    <EnvironmentMachineIcon kind={env.machine} className="size-3" />
                    <span className="flex min-w-0 flex-col">
                      <span className="truncate">{env.label}</span>
                      <span className="truncate text-muted-foreground text-xs">
                        {onArriveOnMachine
                          ? machineArrivalLabel(env.arrival)
                          : t("thread.runContext.projectNotAdded")}
                      </span>
                    </span>
                  </span>
                </MenuItem>
              ))}
              {addTargets.length > 0 ? (
                <MenuSub>
                  <MenuSubTrigger>
                    <span className={ADD_TO_MACHINE_LABEL_CLASS}>
                      <PlusIcon className="size-3" />
                      <span className="min-w-0 truncate">{t("thread.runContext.addToAnotherMachine")}</span>
                    </span>
                  </MenuSubTrigger>
                  <MenuSubPopup {...(!isPanel ? composerFloatingLayerProps : {})}>
                    {addTargets.map((target) => (
                      <MenuItem
                        key={target.environmentId}
                        onClick={() => onAddToMachine(target.environmentId)}
                      >
                        <span className="flex min-w-0 items-center gap-1.5">
                          <EnvironmentMachineIcon kind={target.machine} className="size-3" />
                          <span className="min-w-0 truncate">{target.label}</span>
                        </span>
                      </MenuItem>
                    ))}
                  </MenuSubPopup>
                </MenuSub>
              ) : null}
            </MenuGroup>
          </>
        ) : null}
      </MenuPopup>
    </Menu>
  );
});

const COMPOSER_CONTEXT_MOTION_DURATION_MS = 180;
const COMPOSER_CONTEXT_MOTION_EASING = "cubic-bezier(0.32, 0.72, 0, 1)";
const COMPOSER_CONTEXT_LABEL_SELECTOR = "[data-composer-label]";

/** A hidden or squeezed label's scrollWidth loses its tail, causing label/icon flapping. */
function labelTextWidth(label: HTMLElement, range: Range): number {
  const walker = document.createTreeWalker(label, NodeFilter.SHOW_TEXT);
  let width = 0;
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    range.selectNodeContents(node);
    width += range.getBoundingClientRect().width;
  }
  const motion = label.querySelector<HTMLElement>("[data-composer-label-motion]");
  const maxWidth = motion ? Number.parseFloat(getComputedStyle(motion).maxWidth) : Number.NaN;
  return Number.isFinite(maxWidth) ? Math.min(width, maxWidth) : width;
}

function animateLabelWidths(
  previousRects: ReadonlyMap<HTMLElement, DOMRect>,
  animations: Map<HTMLElement, Animation>,
) {
  for (const animation of animations.values()) animation.cancel();
  animations.clear();
  if (prefersReducedMotion()) return;

  for (const [label, previousRect] of previousRects) {
    if (!label.isConnected) continue;
    const nextWidth = label.getBoundingClientRect().width;
    if (Math.abs(previousRect.width - nextWidth) < 0.5) continue;

    const animation = label.animate(
      [
        { width: `${previousRect.width}px`, maxWidth: `${previousRect.width}px` },
        { width: `${nextWidth}px`, maxWidth: `${nextWidth}px` },
      ],
      {
        duration: COMPOSER_CONTEXT_MOTION_DURATION_MS,
        easing: COMPOSER_CONTEXT_MOTION_EASING,
        fill: "backwards",
      },
    );
    animations.set(label, animation);
    animation.addEventListener(
      "finish",
      () => {
        if (animations.get(label) === animation) animations.delete(label);
      },
      { once: true },
    );
  }
}

/**
 * Whether the strip's labels must collapse to icons. The strip is measured when
 * it, a control group or a hosted control resizes, when its text or children
 * change, and when fonts load, which covers everything the widths depend on.
 */
function useLabelsOverflow(): readonly [
  attach: (element: HTMLDivElement | null) => (() => void) | undefined,
  overflows: boolean,
] {
  const [overflows, setOverflows] = useState(false);
  const attach = (current: HTMLDivElement | null) => {
    if (!current) return;
    const labelAnimations = new Map<HTMLElement, Animation>();

    const measure = () => {
      // The committed attribute, not render state, so a stale closure cannot misread it.
      const compact = current.hasAttribute("data-compact");
      const stripWidth = current.clientWidth;
      if (stripWidth === 0) return;
      const stripStyle = getComputedStyle(current);
      const available =
        stripWidth -
        (Number.parseFloat(stripStyle.paddingInlineStart) || 0) -
        (Number.parseFloat(stripStyle.paddingInlineEnd) || 0);
      const contentWidth = (parent: Element): number => {
        const gap = Number.parseFloat(getComputedStyle(parent).columnGap) || 0;
        let width = 0;
        let counted = 0;
        for (const child of parent.children) {
          if (!(child instanceof HTMLElement)) continue;
          if (child.offsetWidth === 0) continue;
          const style = getComputedStyle(child);
          const position = style.position;
          if (position === "absolute" || position === "fixed") continue;
          width +=
            child.offsetWidth +
            (Number.parseFloat(style.marginInlineStart) || 0) +
            (Number.parseFloat(style.marginInlineEnd) || 0);
          counted += 1;
        }
        return width + gap * Math.max(0, counted - 1);
      };
      const stripGap = Number.parseFloat(stripStyle.columnGap) || 0;
      let needed = 0;
      let groups = 0;
      for (const child of current.children) {
        if (!(child instanceof HTMLElement)) continue;
        // Reserve overflowed controls' width to prevent repeated hiding and expansion.
        const hostedControls = child.matches('[data-chat-resting-composer-controls-host="true"]')
          ? child.querySelector<HTMLElement>('[data-chat-composer-resting-controls="true"]')
          : null;
        const hostedMeasurement = hostedControls
          ? measureRestingComposerControls(hostedControls)
          : null;
        const width = hostedMeasurement
          ? resolveRestingComposerControlsNaturalWidth(hostedMeasurement)
          : contentWidth(hostedControls ?? child);
        if (width <= 1) continue;
        groups += 1;
        needed += width;
      }
      needed += stripGap * Math.max(0, groups - 1);
      const range = document.createRange();
      for (const label of current.querySelectorAll<HTMLElement>("[data-composer-label]")) {
        needed += Math.max(0, labelTextWidth(label, range) - label.getBoundingClientRect().width);
      }
      const nextOverflows = resolveContextStripLabelsCompact({
        compact,
        neededWidth: needed,
        availableWidth: available,
      });
      if (nextOverflows === compact) return;
      const previousRects = new Map(
        Array.from(current.querySelectorAll<HTMLElement>(COMPOSER_CONTEXT_LABEL_SELECTOR)).map(
          (label) => [label, label.getBoundingClientRect()] as const,
        ),
      );
      flushSync(() => setOverflows(nextOverflows));
      animateLabelWidths(previousRects, labelAnimations);
    };

    let stopResize = () => {};
    const observeSizes = () => {
      stopResize();
      stopResize = observeResize(
        [
          current,
          ...Array.from(current.children),
          ...Array.from(current.querySelectorAll("[data-chat-composer-resting-controls='true']")),
          ...Array.from(current.querySelectorAll(COMPOSER_CONTEXT_LABEL_SELECTOR)),
        ],
        measure,
      );
    };
    observeSizes();
    // Text and control changes alter natural widths without resizing a hidden
    // or squeezed label, so they re-measure too. Only added or removed elements
    // can change the observed set; re-subscribing delivers a measure itself.
    const mutations = new MutationObserver((records) => {
      const elementsChanged = records.some((record) =>
        [...record.addedNodes, ...record.removedNodes].some((node) => node instanceof Element),
      );
      if (elementsChanged) observeSizes();
      else measure();
    });
    mutations.observe(current, { childList: true, characterData: true, subtree: true });
    document.fonts.addEventListener("loadingdone", measure);
    return () => {
      stopResize();
      mutations.disconnect();
      document.fonts.removeEventListener("loadingdone", measure);
      for (const animation of labelAnimations.values()) animation.cancel();
    };
  };

  return [attach, overflows] as const;
}

export const BranchToolbar = memo(function BranchToolbar({
  layout = "composer",
  panelSection = "all",
  forceNewWorktree = false,
  ref,
  environmentId,
  threadId,
  projectId,
  worktreePath,
  isServerThread,
  showGitControls,
  draftId,
  onEnvModeChange,
  sshDestination = null,
  sshOptions = EMPTY_SSH_OPTIONS,
  sshDisabledReason = null,
  onSshDestinationChange,
  envMode,
  activeThreadBranchOverride,
  onActiveThreadBranchOverrideChange,
  startFromOrigin,
  onStartFromOriginChange,
  autoEnvironmentLabel,
  onAutoEnvironment,
  envLocked,
  onCheckoutPullRequestRequest,
  onComposerFocusRequest,
  availableEnvironments,
  environmentsWithoutProject = EMPTY_MACHINES,
  onEnvironmentChange,
  composerControlsHostRef,
  contextStripVisible = true,
  packStart = false,
}: BranchToolbarProps) {
  const branchSelectorRef = useRef<BranchToolbarBranchSelectorHandle>(null);
  // Resolved composer context survives bootstrap shell cleanup.
  const activeProjectRef = scopeProjectRef(environmentId, projectId);
  const activeProject = useProject(activeProjectRef);
  const activeWorktreePath = forceNewWorktree ? null : worktreePath;
  const effectiveEnvMode = forceNewWorktree ? "worktree" : envMode;
  const envModeLocked = envLocked || (isServerThread && activeWorktreePath !== null);

  useImperativeHandle(
    ref,
    () => ({ openBranchPicker: () => branchSelectorRef.current?.open() }),
    [],
  );

  const addTargets = useAddProjectTargets(activeProject, availableEnvironments);
  const onAddToMachine = (targetEnvironmentId: EnvironmentId | null) =>
    openAddProjectToMachine({ projectRef: activeProjectRef, targetEnvironmentId });
  // A clone moves the draft like any machine switch; SSH is the Work on SSH choice for that host.
  const onArriveOnMachine =
    onEnvironmentChange === undefined
      ? undefined
      : (machine: MachineWithoutProject) => {
          if (machine.arrival.kind === "clone") onEnvironmentChange(machine.environmentId);
          else if (machine.arrival.kind === "ssh")
            onSshDestinationChange?.(machine.arrival.destination);
        };
  // A project on one machine still gets the picker when it can be added to another.
  const hasMultipleEnvironments =
    (availableEnvironments?.length ?? 0) > 1 ||
    addTargets.length > 0 ||
    environmentsWithoutProject.length > 0;
  const showEnvironmentPicker = hasMultipleEnvironments && onEnvironmentChange !== undefined;
  const activeEnvironmentOption =
    availableEnvironments?.find((env) => env.environmentId === environmentId) ?? null;
  // Started threads get no handler but still show which machine they run on,
  // matching the strip visibility ChatView computes from the same inputs.
  const showEnvironmentIndicator = shouldShowEnvironmentIndicator({
    activeEnvironment: activeEnvironmentOption,
    canPickEnvironment: hasMultipleEnvironments,
  });
  const [attachStrip, labelsOverflow] = useLabelsOverflow();

  if (!activeProject) return null;

  if (layout === "panel") {
    return (
      <div className="flex w-full flex-col" data-thread-panel-run-context>
        {panelSection !== "branch" ? (
          <RunContextSelector
            displayMode="panel"
            workspaceRoot={activeProject.workspaceRoot}
            forceNewWorktree={forceNewWorktree}
            offersWorkspaceModes={showGitControls}
            autoEnvironmentLabel={autoEnvironmentLabel}
            onAutoEnvironment={onAutoEnvironment}
            envLocked={envLocked}
            envModeLocked={envModeLocked}
            environmentId={environmentId}
            availableEnvironments={availableEnvironments}
            environmentsWithoutProject={environmentsWithoutProject}
            showEnvironmentPicker={showEnvironmentPicker}
            showEnvironmentIndicator={activeEnvironmentOption !== null}
            onEnvironmentChange={onEnvironmentChange}
            effectiveEnvMode={effectiveEnvMode}
            activeWorktreePath={activeWorktreePath}
            sshDestination={sshDestination}
            sshOptions={sshOptions}
            sshDisabledReason={sshDisabledReason}
            onSshDestinationChange={onSshDestinationChange}
            onEnvModeChange={onEnvModeChange}
            addTargets={addTargets}
            onAddToMachine={onAddToMachine}
            onArriveOnMachine={onArriveOnMachine}
          />
        ) : null}
        {panelSection !== "workspace" ? (
          <BranchToolbarBranchSelector
            displayMode="panel"
            className="w-full"
            environmentId={environmentId}
            threadId={threadId}
            {...(draftId ? { draftId } : {})}
            envLocked={envLocked || Boolean(sshDestination)}
            effectiveEnvModeOverride={effectiveEnvMode}
            {...(activeThreadBranchOverride !== undefined ? { activeThreadBranchOverride } : {})}
            {...(onActiveThreadBranchOverrideChange ? { onActiveThreadBranchOverrideChange } : {})}
            startFromOrigin={startFromOrigin}
            onStartFromOriginChange={onStartFromOriginChange}
            {...(onCheckoutPullRequestRequest ? { onCheckoutPullRequestRequest } : {})}
            {...(onComposerFocusRequest ? { onComposerFocusRequest } : {})}
          />
        ) : null}
      </div>
    );
  }

  return (
    <ComposerSurface.ContextStrip
      ref={attachStrip}
      data-compact={labelsOverflow ? "" : undefined}
      className={cn(
        "gap-1 text-xs font-normal text-foreground/70 dark:text-muted-foreground",
        // Hide empty non-Git strips while retaining host width so controls can reappear as the chat grows.
        !contextStripVisible && "pointer-events-none invisible absolute inset-x-0 top-full",
      )}
    >
      {showGitControls ? (
        <div className="contents @3xl/composer-surface:hidden">
          <RunContextSelector
            forceNewWorktree={forceNewWorktree}
            offersWorkspaceModes={showGitControls}
            autoEnvironmentLabel={autoEnvironmentLabel}
            onAutoEnvironment={onAutoEnvironment}
            envLocked={envLocked}
            envModeLocked={envModeLocked}
            environmentId={environmentId}
            availableEnvironments={availableEnvironments}
            environmentsWithoutProject={environmentsWithoutProject}
            showEnvironmentPicker={showEnvironmentPicker}
            showEnvironmentIndicator={showEnvironmentIndicator}
            onEnvironmentChange={onEnvironmentChange}
            effectiveEnvMode={effectiveEnvMode}
            activeWorktreePath={activeWorktreePath}
            sshDestination={sshDestination}
            sshOptions={sshOptions}
            sshDisabledReason={sshDisabledReason}
            onSshDestinationChange={onSshDestinationChange}
            onEnvModeChange={onEnvModeChange}
            addTargets={addTargets}
            onAddToMachine={onAddToMachine}
            onArriveOnMachine={onArriveOnMachine}
          />
        </div>
      ) : null}
      {showGitControls || showEnvironmentIndicator ? (
        <div
          className={cn(
            "min-h-7 min-w-10 items-center gap-1 sm:min-h-6",
            showGitControls ? "hidden @3xl/composer-surface:flex" : "flex",
            composerControlsHostRef ? "shrink" : packStart ? "flex-initial" : "flex-1",
          )}
        >
          {showEnvironmentIndicator && availableEnvironments && (
            <>
              <BranchToolbarEnvironmentSelector
                autoEnvironmentLabel={autoEnvironmentLabel}
                onAutoEnvironment={onAutoEnvironment}
                envLocked={envLocked}
                environmentId={environmentId}
                availableEnvironments={availableEnvironments}
                environmentsWithoutProject={environmentsWithoutProject}
                {...(showEnvironmentPicker ? { onEnvironmentChange } : {})}
                {...(showEnvironmentPicker && onArriveOnMachine ? { onArriveOnMachine } : {})}
                {...(addTargets.length > 0 ? { onAddToMachine: () => onAddToMachine(null) } : {})}
              />
              {showGitControls ? (
                <Separator
                  orientation="vertical"
                  className="mx-0.5 h-3.5!"
                  data-composer-context-control
                />
              ) : null}
            </>
          )}
          {showGitControls ? (
            <BranchToolbarEnvModeSelector
              forceNewWorktree={forceNewWorktree}
              envLocked={envModeLocked}
              effectiveEnvMode={effectiveEnvMode}
              activeWorktreePath={activeWorktreePath}
              activeEnvironment={activeEnvironmentOption}
              sshDestination={sshDestination}
              sshOptions={sshOptions}
              sshDisabledReason={sshDisabledReason}
              onSshDestinationChange={onSshDestinationChange}
              onEnvModeChange={onEnvModeChange}
            />
          ) : null}
        </div>
      ) : null}

      {composerControlsHostRef ? (
        <div
          ref={composerControlsHostRef}
          data-composer-context-control
          data-chat-resting-composer-controls-host="true"
          className="flex min-w-0 flex-1 items-center justify-start overflow-x-clip overflow-y-visible"
        />
      ) : null}

      {showGitControls ? (
        <BranchToolbarBranchSelector
          forceNewWorktree={forceNewWorktree}
          ref={branchSelectorRef}
          className={
            packStart
              ? "min-w-0 flex-initial"
              : "min-w-0 flex-initial justify-end @3xl/composer-surface:ml-auto"
          }
          environmentId={environmentId}
          threadId={threadId}
          {...(draftId ? { draftId } : {})}
          envLocked={envLocked || Boolean(sshDestination)}
          effectiveEnvModeOverride={effectiveEnvMode}
          {...(activeThreadBranchOverride !== undefined ? { activeThreadBranchOverride } : {})}
          {...(onActiveThreadBranchOverrideChange ? { onActiveThreadBranchOverrideChange } : {})}
          startFromOrigin={startFromOrigin}
          onStartFromOriginChange={onStartFromOriginChange}
          {...(onCheckoutPullRequestRequest ? { onCheckoutPullRequestRequest } : {})}
          {...(onComposerFocusRequest ? { onComposerFocusRequest } : {})}
        />
      ) : null}
    </ComposerSurface.ContextStrip>
  );
});
