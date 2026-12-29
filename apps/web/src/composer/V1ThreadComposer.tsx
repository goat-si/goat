import { cardsSubscribeOf } from "../lib/cardsSubscribe.ts";
import { useLatestRef } from "../lib/useLatest";
import { workspaceAreaProps } from "../lib/workspaceFocus";
import { useWebLocale, useWebT } from "../i18n/index";
// The unified two-row composer drawn from GOAT v1 (docs/DECISIONS.md 2026-12-01 03:15, 3ac19063e90; lane F gap G5/G24).
// The frame, body, and footer are v1 ChatComposer's own two-row markup at goat 916b5ccc1b2: ComposerSurface.Shell / Host
// (ChatView.tsx:3672-3679), the form, the surface (ChatComposer.tsx:3491-3512), row 1 body (:3555-3561) with a 1-line
// resting TipTap editor (`min-h-[22px] leading-[22px] max-h-52`) that grows naturally with content, and row 2 footer
// controls (:3747-3790) in v1's exact order: +, runtime mode (variant="thread"), flexible spacer, ModelChip +
// ContextUsageRing, and Send / Stop. No single-row pill mode; no visible stash/bookmark button (42a33f90694).
import {
  useRef,
  useState,
  useSyncExternalStore,
  type CSSProperties,
  type DragEvent,
  type MouseEvent,
  type ReactNode,
} from "react";
import { resolveModelAudioInput, resolveModelVideoInput } from "@goat2/client";
import type { RuntimeMode } from "@goat2/contracts";
import { selectUsage, type UsageSelection } from "../agents/usageSelection.ts";
import { deriveComposerUsageThreshold } from "./usageThreshold.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { composerStopActions } from "../ui-state/escapeStack.ts";
import { useProviderEntries, useProviderFeed } from "../providers/context.tsx";
import { ComposerBanner } from "../components/chat/ComposerBanner";
import { ComposerSurface } from "../components/chat/ComposerSurface";
import { ComposerAttachAction, ComposerAttachButton } from "../components/chat/ComposerAttachAction";
import { ComposerFooterModeControls, ComposerPinnedSkillChips, type RuntimeModeOption } from "../components/chat/ComposerFooterControls";
import type { PinnedSkill } from "./pinnedSkills.ts";
import { resolveCompatibleRuntimeMode } from "../components/chat/runtimeModeConfig";
import {
  threadContextDropTargetProps,
  useThreadContextDrop,
} from "../components/chat/threadContextDrag";
import { makeWorkspaceFileDropHandlers } from "../components/chat/workspaceFileDrop";
import { cn } from "../lib/utils";
import { V1Boundary } from "../V1Boundary.tsx";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import type { ComposerUploads } from "../useComposerAttachmentUploads.ts";
import { snapShotResultToFile, type SnapShotCaptureSuccess } from "../desktop/snapShot.ts";
import { ComposerAttachmentStrip } from "./ComposerAttachmentStrip.tsx";
import { ComposerVoiceControl, type ComposerVoiceConfig } from "./ComposerVoiceControl.tsx";
import {
  ComposerSnapShotButton,
  ComposerSnapShotDeliveryTarget,
  ComposerSnapShotFeedbackBanner,
} from "./ComposerSnapShotAction.tsx";
import { ComposerStatusSheet } from "./composerStatusSheet.ts";
import type { ComposerEditorHandle } from "./ComposerPromptEditor.tsx";
import {
  addComposerFolders,
  notifyDirectPathPassthrough,
  notifyFileAttachmentsUnavailable,
  splitDroppedComposerFiles,
} from "./folderDrop.ts";
import {
  includeActiveRuntimeMode,
  resolveProviderSupportedRuntimeModes,
} from "./providerExecutionModes.ts";

const noop = () => {};
const NOOP_SUBSCRIBE = () => () => {};

interface ActiveThreadEngineMeta {
  readonly providerInstanceId: string | null;
  readonly modelId: string | null;
  readonly isRemote: boolean;
}

const EMPTY_ENGINE_META: ActiveThreadEngineMeta = {
  providerInstanceId: null,
  modelId: null,
  isRemote: false,
};

const GET_EMPTY_ENGINE_META = () => EMPTY_ENGINE_META;

/** Narrow HostClient selector for only the active thread's engine identity (providerInstanceId + modelId + remote).
 * Avoids subscribing V1ThreadComposer to the whole HostSnapshot so 60fps streaming deltas and unrelated card
 * churn never re-render the composer tree. */
function useActiveThreadEngineMeta(threadId: string | null): ActiveThreadEngineMeta {
  const client = useOptionalHostClient();
  const hasStore =
    threadId !== null &&
    client !== null &&
    typeof client.subscribe === "function" &&
    typeof client.getSnapshot === "function";
  const lastRef = useRef<ActiveThreadEngineMeta>(EMPTY_ENGINE_META);

  const subscribe = hasStore ? cardsSubscribeOf(client) : NOOP_SUBSCRIBE;
  const getSnapshot = (): ActiveThreadEngineMeta => {
    if (!hasStore) return EMPTY_ENGINE_META;
    const card = client.getSnapshot()?.state?.cards?.[threadId];
    const providerInstanceId =
      card?.engine?.providerInstanceId || card?.engine?.modelSelection?.instanceId || null;
    const modelId = card?.engine?.modelSelection?.model ?? null;
    const isRemote = card?.machine != null;
    const prev = lastRef.current;
    if (
      prev.providerInstanceId === providerInstanceId &&
      prev.modelId === modelId &&
      prev.isRemote === isRemote
    ) {
      return prev;
    }
    const next: ActiveThreadEngineMeta = { providerInstanceId, modelId, isRemote };
    lastRef.current = next;
    return next;
  };

  return useSyncExternalStore(subscribe, getSnapshot, GET_EMPTY_ENGINE_META);
}

/** MIME type accepted on HTML5 drag-and-drop alongside v1 pointer-based thread context drag. */
export const THREAD_CONTEXT_DRAG_MIME = "application/x-goat-thread-context";

export interface DroppedThreadContextRef {
  readonly threadId: string;
  readonly title?: string | undefined;
  readonly environmentId?: string | undefined;
}

/** Parses an HTML5 `application/x-goat-thread-context` JSON payload (single object or array). */
export function parseThreadContextDragData(raw: string): DroppedThreadContextRef[] {
  if (!raw.trim()) return [];
  try {
    const parsed: unknown = JSON.parse(raw);
    const list = Array.isArray(parsed) ? parsed : [parsed];
    const refs: DroppedThreadContextRef[] = [];
    for (const entry of list) {
      if (typeof entry !== "object" || entry === null) continue;
      const obj = entry as Record<string, unknown>;
      const rawId = typeof obj.threadId === "string" ? obj.threadId : typeof obj.id === "string" ? obj.id : "";
      const threadId = rawId.trim();
      if (!threadId) continue;
      const title = typeof obj.title === "string" && obj.title.trim().length > 0 ? obj.title.trim() : undefined;
      const environmentId =
        typeof obj.environmentId === "string" && obj.environmentId.trim().length > 0
          ? obj.environmentId.trim()
          : undefined;
      refs.push({
        threadId,
        ...(title !== undefined ? { title } : {}),
        ...(environmentId !== undefined ? { environmentId } : {}),
      });
    }
    return refs;
  } catch {
    return [];
  }
}

const INTERACTIVE_COMPOSER_DESCENDANT =
  'button, a, input, select, textarea, [role="button"], [role="combobox"], [role="menuitem"], [role="option"], [data-slot="select-trigger"], [data-chat-composer-top-drawer]';

export function V1ThreadComposer(props: {
  readonly variant?: "thread" | "bot" | undefined;
  readonly input: ReactNode;
  readonly picker: ReactNode;
  readonly send: ReactNode;
  readonly onShortcutStop?: (() => void) | undefined;
  readonly banner?: ReactNode;
  /** Attached GOAT 1 ComposerBanner.Column content (ComposerBannerStack, Tasks tab/drawer) docked above the composer seam. */
  readonly bannerDock?: ReactNode;
  /** Optional status strip rendered above the composer surface (e.g. Computer Use live status pill or Esc stop notice). */
  readonly statusStrip?: ReactNode;
  readonly drawer?: ReactNode;
  readonly stashBadge?: ReactNode;
  readonly stashMenu?: ReactNode;
  readonly triggerMenu?: ReactNode;
  readonly footerExtra?: ReactNode;
  readonly voice?: ComposerVoiceConfig | undefined;
  readonly interactionMode?: "default" | "plan" | undefined;
  readonly showInteractionModeToggle?: boolean | undefined;
  readonly onToggleInteractionMode?: (() => void) | undefined;
  readonly runtimeMode?: string | undefined;
  readonly onRuntimeModeChange?: ((mode: RuntimeMode) => void) | null | undefined;
  readonly supportedRuntimeModes?: ReadonlyArray<RuntimeMode> | undefined;
  readonly providerDriver?: string | null | undefined;
  readonly providerInstanceId?: string | null | undefined;
  readonly providerUsage?: UsageSelection | null | undefined;
  readonly onSwitchModel?: (() => void) | undefined;
  readonly attachments?: ComposerUploads | null | undefined;
  /** Hide the left attach/snapshot controls when the surface does not accept file attachments (e.g. subagent detail). */
  readonly showAttach?: boolean | undefined;
  readonly editorRef?: { readonly current: ComposerEditorHandle | null } | undefined;
  /** Pinned skills this thread offers; drawn while `editorRef` takes them. */
  readonly pinnedSkills?: ReadonlyArray<PinnedSkill> | undefined;
  /** The thread runs on another machine: a dropped folder's local path means nothing there (GOAT 1 refuses too). */
  readonly folderDropRemote?: boolean | undefined;
  /** Active thread workspace root for zero-copy local workspace file reference routing. */
  readonly workspaceCwd?: string | null | undefined;
  /** W5-S3: Target identity key for v1 pointer-based thread context drag-and-drop. */
  readonly dropTargetKey?: string | undefined;
  /** W5-S3: Called when one or more threads are dropped onto the composer surface. */
  readonly onDropThreadContext?: ((refs: ReadonlyArray<DroppedThreadContextRef>) => void) | null | undefined;
  /** The new thread's v1 BranchToolbar (context strip under the composer, ChatView.tsx:3907-3973). */
  readonly contextStrip?: ReactNode;
}) {
  const t = useWebT();
  const locale = useWebLocale();
  const variant = props.variant ?? "thread";
  const showRuntimeMode = props.runtimeMode !== undefined;
  const resolvedRuntimeMode = (props.runtimeMode ?? "full-access") as RuntimeMode;

  const statusScopeKey =
    variant === "bot"
      ? "bot"
      : props.dropTargetKey?.startsWith("thread:")
        ? props.dropTargetKey
        : "thread:new";
  const threadId =
    props.dropTargetKey?.startsWith("thread:") && props.dropTargetKey !== "thread:new"
      ? props.dropTargetKey.slice("thread:".length)
      : null;
  const activeEngineMeta = useActiveThreadEngineMeta(threadId);
  const providerEntries = useProviderEntries();
  const providerFeed = useProviderFeed();
  const activeInstanceId = props.providerInstanceId ?? activeEngineMeta.providerInstanceId;
  const isRemoteThread = props.folderDropRemote === true || activeEngineMeta.isRemote;
  const exactProviderEntry =
    !isRemoteThread && activeInstanceId
      ? (providerEntries?.find((entry) => entry.instanceId === activeInstanceId) ?? null)
      : null;
  const activeProviderEntry =
    exactProviderEntry ??
    (props.providerDriver
      ? providerEntries?.find((entry) => entry.driver === props.providerDriver)
      : undefined) ??
    null;

  const effectiveSupportedModes = resolveProviderSupportedRuntimeModes({
    supportedRuntimeModes: props.supportedRuntimeModes,
    providerDriver: props.providerDriver,
    providerEntry: activeProviderEntry,
  });
  // Always keep the thread's real active runtimeMode selectable and displayed truthfully so the footer
  // never shows a stricter label (e.g. Supervised) while the thread actually runs in Full access.
  const optionsSupportedModes = includeActiveRuntimeMode(resolvedRuntimeMode, effectiveSupportedModes);
  const { options } = resolveCompatibleRuntimeMode(resolvedRuntimeMode, optionsSupportedModes);
  const modeOptions: ReadonlyArray<RuntimeModeOption> = options;

  const activeModelId = activeEngineMeta.modelId;
  const activeVideoInput = resolveModelVideoInput(
    activeProviderEntry?.probe.models,
    activeModelId,
  );
  const activeAudioInput = resolveModelAudioInput(
    activeProviderEntry?.probe.models,
    activeModelId,
  );
  // Usage limits must strictly match the thread's exact local providerInstanceId — never fall back
  // by bare providerDriver (primary account) and never read local host usage for a remote thread.
  const liveUsageSource =
    exactProviderEntry?.usage?.providerInstanceId === exactProviderEntry?.instanceId
      ? exactProviderEntry?.usage
      : undefined;
  const autoUsageSelection: UsageSelection | null =
    liveUsageSource && activeModelId
      ? (() => {
          const selected = selectUsage(liveUsageSource, activeModelId, undefined, exactProviderEntry?.driver);
          if (providerFeed?.status === "refused") {
            return { ...selected, state: "unavailable" as const };
          }
          if (providerFeed && providerFeed.status !== "live") {
            return { ...selected, stale: true };
          }
          return selected;
        })()
      : null;
  const resolvedUsage: UsageSelection | null =
    props.providerUsage !== undefined ? props.providerUsage : autoUsageSelection;
  const usageThreshold = deriveComposerUsageThreshold(resolvedUsage, locale);

  const formRef = useRef<HTMLDivElement | null>(null);
  const { onShortcutStop } = props;
  const setFormRef = (form: HTMLDivElement | null) => {
    formRef.current = form;
    if (form && onShortcutStop) composerStopActions.set(form, onShortcutStop);
    return () => {
      formRef.current = null;
      if (form) composerStopActions.delete(form);
    };
  };
  const surfaceRef = useRef<HTMLDivElement | null>(null);
  const [isDragOver, setIsDragOver] = useState(false);
  const [isHtmlThreadDragOver, setIsHtmlThreadDragOver] = useState(false);

  const handleUsageChipClick = () => {
    if (props.onSwitchModel) {
      props.onSwitchModel();
      return;
    }
    formRef.current?.querySelector<HTMLButtonElement>("[data-model-chip] button")?.click();
  };

  const focusEditor = () => {
    const editor = formRef.current?.querySelector<HTMLElement>('[data-testid="composer-editor"]');
    if (!editor || editor.getAttribute("aria-disabled") === "true") return;
    editor.focus();
  };

  // Clicking empty padding on the composer surface focuses the inline TipTap editor without disturbing controls.
  const handleSurfaceMouseDown = (event: MouseEvent<HTMLDivElement>) => {
    if (event.button !== 0) return;
    const target = event.target;
    if (!(target instanceof Element)) return;
    if (target.closest('[data-testid="composer-editor"]')) return;
    if (target.closest(INTERACTIVE_COMPOSER_DESCENDANT)) return;
    const editor = formRef.current?.querySelector<HTMLElement>('[data-testid="composer-editor"]');
    if (!editor || editor.getAttribute("aria-disabled") === "true") return;
    event.preventDefault();
    editor.focus();
  };

  const uploads = props.attachments ?? null;
  const canAttach = uploads !== null && uploads.available;
  const canDropFolder = uploads !== null && props.editorRef !== undefined;
  const canDropFilesOrFolders = canAttach || canDropFolder;
  const canDropThreadContext = Boolean(props.onDropThreadContext);

  // Reset stale drag highlights immediately during render if capabilities turn off mid-drag.
  if (!canDropFilesOrFolders && isDragOver) setIsDragOver(false);
  if (!canDropThreadContext && isHtmlThreadDragOver) setIsHtmlThreadDragOver(false);

  const onDropThreadContextRef = useLatestRef(props.onDropThreadContext);

  // v1 pointer-based thread context drag-and-drop (SidebarThreadRow + CommandPalette -> V1ThreadComposer).
  useThreadContextDrop(
    surfaceRef,
    GOAT2_ENVIRONMENT_ID,
    props.dropTargetKey ?? variant,
    (refs, isActive) => {
      if (!isActive() || refs.length === 0) return;
      const handler = onDropThreadContextRef.current;
      if (!handler) return;
      const normalized: DroppedThreadContextRef[] = refs
        .map((ref) => ({
          threadId: String(ref.threadId),
          ...(ref.title !== undefined ? { title: ref.title } : {}),
          environmentId: String(ref.environmentId),
        }))
        .filter((ref) => ref.threadId.length > 0);
      if (normalized.length === 0) return;
      handler(normalized);
      focusEditor();
    },
  );

  const dragOver = (canDropFilesOrFolders && isDragOver) || (canDropThreadContext && isHtmlThreadDragOver);
  // Built when a drag event arrives: the factory only wraps these callbacks, so this matches building it during render,
  // and render never hands the editor ref to a function (React Compiler then compiles this component).
  const fileDropHandlers = () => canDropFilesOrFolders
    ? makeWorkspaceFileDropHandlers({
        setDragActive: setIsDragOver,
        addFiles: (files) => {
          const { workspaceChips, passthroughChips, uploadFiles } = splitDroppedComposerFiles({
            files,
            workspaceCwd: props.workspaceCwd,
            remote: props.folderDropRemote,
            mode: "drop",
          });
          const allChips = [...workspaceChips, ...passthroughChips];
          if (allChips.length > 0 && props.editorRef?.current) {
            props.editorRef.current.focusAtEnd();
            props.editorRef.current.insertChips(allChips);
            if (passthroughChips.length > 0) {
              notifyDirectPathPassthrough(passthroughChips.length);
            }
          }
          const filesToUpload = props.editorRef?.current ? uploadFiles : files;
          if (filesToUpload.length === 0) return;
          if (canAttach) {
            uploads.add(filesToUpload);
            focusEditor();
          } else if (uploads !== null) {
            notifyFileAttachmentsUnavailable();
          }
        },
        addFolders: (folders) => {
          addComposerFolders({ folders, editor: props.editorRef?.current, remote: props.folderDropRemote });
        },
      })
    : null;

  const isHtmlThreadDrag = (event: DragEvent<HTMLDivElement>): boolean =>
    canDropThreadContext &&
    Array.from(event.dataTransfer?.types ?? []).includes(THREAD_CONTEXT_DRAG_MIME);

  const handleDragEnter = (event: DragEvent<HTMLDivElement>) => {
    if (isHtmlThreadDrag(event)) {
      event.preventDefault();
      if (event.relatedTarget !== null && event.currentTarget.contains(event.relatedTarget as Node)) {
        return;
      }
      setIsHtmlThreadDragOver(true);
      return;
    }
    fileDropHandlers()?.onDragEnter(event);
  };

  const handleDragOver = (event: DragEvent<HTMLDivElement>) => {
    if (isHtmlThreadDrag(event)) {
      event.preventDefault();
      event.dataTransfer.dropEffect = "copy";
      setIsHtmlThreadDragOver(true);
      return;
    }
    fileDropHandlers()?.onDragOver(event);
  };

  const handleDragLeave = (event: DragEvent<HTMLDivElement>) => {
    if (isHtmlThreadDrag(event)) {
      event.preventDefault();
      if (event.relatedTarget !== null && event.currentTarget.contains(event.relatedTarget as Node)) {
        return;
      }
      setIsHtmlThreadDragOver(false);
      return;
    }
    fileDropHandlers()?.onDragLeave(event);
  };

  const handleDrop = (event: DragEvent<HTMLDivElement>) => {
    if (isHtmlThreadDrag(event)) {
      event.preventDefault();
      setIsHtmlThreadDragOver(false);
      const refs = parseThreadContextDragData(
        event.dataTransfer?.getData(THREAD_CONTEXT_DRAG_MIME) ?? "",
      );
      if (refs.length > 0) {
        props.onDropThreadContext?.(refs);
        focusEditor();
      }
      return;
    }
    fileDropHandlers()?.onDrop(event);
  };

  const addComposerAttachments = async (files: File[]) => {
    if (!canAttach || files.length === 0) return false;
    const editor = props.editorRef?.current;
    if (editor) {
      const { passthroughChips, uploadFiles } = splitDroppedComposerFiles({
        files,
        workspaceCwd: props.workspaceCwd,
        remote: props.folderDropRemote,
        mode: "picker",
      });
      if (passthroughChips.length > 0) {
        editor.focusAtEnd();
        editor.insertChips(passthroughChips);
        notifyDirectPathPassthrough(passthroughChips.length);
      }
      if (uploadFiles.length > 0) {
        uploads.add(uploadFiles);
      }
      return passthroughChips.length > 0;
    }
    uploads.add(files);
    return false;
  };

  const handleSnapShotCaptured = (result: SnapShotCaptureSuccess) => {
    if (!canAttach || !uploads) return;
    if (uploads.addSnapShot) {
      uploads.addSnapShot(result);
    } else {
      uploads.add([snapShotResultToFile(result)]);
    }
    focusEditor();
  };

  const boundaryStyle: CSSProperties =
    variant === "bot"
      ? {
          backgroundColor: "transparent",
          boxSizing: "border-box",
          paddingBottom: 20,
          paddingInline: "var(--goat2-bot-gutter, clamp(12px, 3.5cqi, 24px))",
          paddingTop: 6,
          position: "relative",
          width: "100%",
          zIndex: 30,
        }
      : {
          backgroundColor: "transparent",
          boxSizing: "border-box",
          paddingBottom: 20,
          paddingInline: "var(--goat2-chat-gutter, clamp(16px, 4.5cqi, 48px))",
          paddingTop: 6,
          position: "relative",
          zIndex: 30,
        };

  return (
    <V1Boundary {...workspaceAreaProps("composer", 2, t("common.generalSectionComposer"))} data-goat2-composer="" data-composer-variant={variant} style={boundaryStyle}>
      <div
        data-chat-composer-stack="true"
        className="group/composer-stack pointer-events-auto relative z-10 mx-auto w-full max-w-(--chat-content-max-width)"
      >
        <ComposerSurface.Shell>
          <ComposerSurface.Host>
            <div className="relative z-10">
              <div
                ref={setFormRef}
                className="mx-auto w-full min-w-0 max-w-(--chat-content-max-width)"
                data-chat-composer-form="true"
              >
                {props.triggerMenu}
                <ComposerStatusSheet scopeKey={statusScopeKey} />
                {props.statusStrip ? (
                  <div
                    data-cua-status-strip="true"
                    className="mb-1.5 flex flex-col gap-1.5"
                  >
                    {props.statusStrip}
                  </div>
                ) : null}
                {props.banner}
                {props.stashMenu}
                <ComposerBanner.Dock>
                  <ComposerBanner.Column>{props.bannerDock}</ComposerBanner.Column>
                  {props.stashBadge}
                </ComposerBanner.Dock>
                <div className="relative">
                  <ComposerSurface.Main>
                    <div
                      ref={surfaceRef}
                      data-chat-composer-surface="true"
                      data-drag-over={dragOver ? "true" : undefined}
                      {...(canDropThreadContext ? threadContextDropTargetProps() : {})}
                      onMouseDown={handleSurfaceMouseDown}
                      onDragEnter={canDropFilesOrFolders || canDropThreadContext ? handleDragEnter : undefined}
                      onDragOver={canDropFilesOrFolders || canDropThreadContext ? handleDragOver : undefined}
                      onDragLeave={canDropFilesOrFolders || canDropThreadContext ? handleDragLeave : undefined}
                      onDrop={canDropFilesOrFolders || canDropThreadContext ? handleDrop : undefined}
                      className={cn(
                        "rounded-[max(0px,calc(var(--radius-composer)-1px))] transition-[background-color] duration-90",
                        "data-[thread-context-over=true]:bg-accent/45 data-[thread-context-over=true]:ring-1 data-[thread-context-over=true]:ring-inset data-[thread-context-over=true]:ring-primary/70",
                        dragOver && "bg-accent/45 ring-1 ring-inset ring-primary/70",
                      )}
                    >
                      {props.drawer}
                      <div
                        data-chat-composer-body="true"
                        className="relative cursor-text px-3 pb-1.5 sm:px-3.5 pt-3 sm:pt-3.5"
                      >
                        {canAttach ? (
                          <ComposerSnapShotDeliveryTarget onCaptured={handleSnapShotCaptured} />
                        ) : null}
                        {uploads !== null ? (
                          <ComposerSnapShotFeedbackBanner
                            canAttach={canAttach}
                            onCaptured={handleSnapShotCaptured}
                            focusComposer={focusEditor}
                          />
                        ) : null}
                        {(() => {
                          const visibleAttachments = uploads
                            ? uploads.items.filter((item) => item.pasteChipId === undefined)
                            : [];
                          return uploads && visibleAttachments.length > 0 ? (
                            <ComposerAttachmentStrip
                              items={visibleAttachments}
                              onRemove={uploads.remove}
                              onRetry={uploads.retry}
                              videoInput={activeVideoInput}
                              showVideoDeliveryHint={activeProviderEntry !== null}
                              audioInput={activeAudioInput}
                              showAudioDeliveryHint={activeProviderEntry !== null}
                            />
                          ) : null;
                        })()}
                        <div className="relative">{props.input}</div>
                      </div>
                      <div
                        data-chat-composer-footer="true"
                        className={cn(
                          "flex min-w-0 flex-nowrap items-center justify-between gap-0 overflow-visible ps-1.5 pe-2 pb-1.5 [--composer-control-text-scale:0.8]",
                          // Progressive narrow-width compacting matching GOAT 1's ComposerControlsBar (<=560px: mode & effort to icon-only; <=420px: model label to icon-only).
                          "@max-[560px]/composer-surface:[&_[data-resting-block=mode]_[data-composer-control-label]]:pointer-events-none @max-[560px]/composer-surface:[&_[data-resting-block=mode]_[data-composer-control-label]]:invisible @max-[560px]/composer-surface:[&_[data-resting-block=mode]_[data-composer-control-label]]:absolute @max-[560px]/composer-surface:[&_[data-resting-block=mode]_[data-composer-control-label]]:w-max @max-[560px]/composer-surface:[&_[data-resting-block=mode]_[data-composer-control-label]]:max-w-none",
                          "@max-[560px]/composer-surface:[&_[data-model-effort-label]]:sr-only @max-[560px]/composer-surface:[&_[data-model-effort-icon]]:block! @max-[560px]/composer-surface:[&_[data-model-effort]]:px-1.5!",
                          "@max-[420px]/composer-surface:ps-1 @max-[420px]/composer-surface:pe-1.5 @max-[420px]/composer-surface:[&_[data-model-chip-label]]:hidden! @max-[420px]/composer-surface:[&_[data-model-chip-frame]]:gap-0! @max-[420px]/composer-surface:[&_[data-model-chip-frame]]:px-1.5! @max-[420px]/composer-surface:[&_[data-resting-controls-spacer]]:min-w-1 @max-[420px]/composer-surface:[&_[data-chat-composer-actions=right]]:gap-0.5",
                        )}
                      >
                        {props.showAttach !== false ? (
                          <span
                            data-composer-attach="true"
                            aria-disabled={!canAttach || undefined}
                            className={cn("inline-flex items-center gap-0.5", !canAttach && "opacity-60")}
                          >
                            {canAttach ? (
                              <ComposerAttachAction
                                addComposerAttachments={addComposerAttachments}
                                focusComposer={focusEditor}
                                {...(props.editorRef ? { onAddSecret: () => props.editorRef?.current?.openAddSecret?.() } : {})}
                              />
                            ) : (
                              <span inert className="inline-flex">
                                <ComposerAttachButton onOpenPicker={noop} />
                              </span>
                            )}
                            {uploads !== null ? (
                              <ComposerSnapShotButton
                                canAttach={canAttach}
                                onCaptured={handleSnapShotCaptured}
                                focusComposer={focusEditor}
                              />
                            ) : null}
                          </span>
                        ) : null}
                        <div
                          data-chat-composer-controls="left"
                          data-chat-composer-footer-controls="true"
                          className="relative -m-1 flex min-w-0 flex-1 items-center gap-0 p-1 ms-0"
                        >
                          <span
                            aria-hidden="true"
                            data-resting-controls-spacer
                            className="-order-1 min-w-2 flex-1"
                          />
                          {props.picker}
                          {props.pinnedSkills && props.editorRef ? <ComposerPinnedSkillChips skills={props.pinnedSkills} editorRef={props.editorRef} /> : null}
                          {showRuntimeMode ? (
                            <div
                              data-resting-block="mode"
                              className="order-first flex w-max min-w-max shrink-0 items-center gap-0.5"
                              {...(props.onRuntimeModeChange
                                ? {}
                                : { inert: true, "aria-disabled": true })}
                            >
                              <ComposerFooterModeControls
                                showInteractionModeToggle={props.showInteractionModeToggle === true}
                                interactionMode={props.interactionMode ?? "default"}
                                runtimeMode={resolvedRuntimeMode}
                                runtimeModeOptions={modeOptions}
                                size="sm"
                                labelHidden
                                onToggleInteractionMode={props.onToggleInteractionMode ?? noop}
                                onRuntimeModeChange={props.onRuntimeModeChange ?? noop}
                              />
                            </div>
                          ) : null}
                        </div>
                        <div
                          data-chat-composer-actions="right"
                          className="ms-0 flex shrink-0 flex-nowrap items-center justify-end gap-0.5"
                        >
                          {usageThreshold ? (
                            <button
                              type="button"
                              data-composer-usage-chip={usageThreshold.level}
                              aria-label={usageThreshold.detail}
                              onClick={handleUsageChipClick}
                              className={cn(
                                // Quiet inline text inside the composer (FE-PILL-NEST-01): no border or fill at rest, the
                                // signal dot carries the level, a tonal fill on hover only.
                                "inline-flex h-6 shrink-0 items-center gap-1.5 rounded-md px-1.5 text-xs font-medium leading-none transition-colors duration-[90ms] ease-out hover:duration-0 hover:bg-(--surface-row-hover) focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring",
                                usageThreshold.level === "exhausted"
                                  ? "text-(--fg-primary)"
                                  : "text-(--fg-muted) hover:text-(--fg-primary)",
                              )}
                            >
                              <span
                                aria-hidden="true"
                                data-composer-usage-dot=""
                                className={cn(
                                  "size-1.5 shrink-0 rounded-full",
                                  usageThreshold.level === "exhausted"
                                    ? "bg-(--signal-danger)"
                                    : "bg-(--signal-warning)",
                                )}
                              />
                              <span>{usageThreshold.label}</span>
                            </button>
                          ) : null}
                          {props.footerExtra}
                          {/* Clean 2-control right cluster: subtle Dictate mic beside the unified morphing primary action button (Live <-> Send <-> Stop). */}
                          {props.voice ? (
                            <ComposerVoiceControl key={props.voice.scopeKey} {...props.voice} />
                          ) : null}
                          {props.send}
                        </div>
                      </div>
                    </div>
                  </ComposerSurface.Main>
                </div>
              </div>
            </div>
          </ComposerSurface.Host>
          {props.contextStrip ? (
            <div className="min-h-0">
              <div className="relative z-0">{props.contextStrip}</div>
            </div>
          ) : null}
        </ComposerSurface.Shell>
      </div>
    </V1Boundary>
  );
}
