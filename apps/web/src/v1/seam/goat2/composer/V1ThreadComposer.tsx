// The unified two-row composer drawn from GOAT v1 (docs/DECISIONS.md 2026-12-01 03:15, 3ac19063e90; lane F gap G5/G24).
// The frame, body, and footer are v1 ChatComposer's own two-row markup at goat 916b5ccc1b2: ComposerSurface.Shell / Host
// (ChatView.tsx:3672-3679), the form, the surface (ChatComposer.tsx:3491-3512), row 1 body (:3555-3561) with a 1-line
// resting TipTap editor (`min-h-[22px] leading-[22px] max-h-52`) that grows naturally with content, and row 2 footer
// controls (:3747-3790) in v1's exact order: +, runtime mode (variant="thread"), flexible spacer, ModelChip +
// ContextUsageRing, and Send / Stop. No single-row pill mode; no visible stash/bookmark button (42a33f90694).
import { useCallback, useRef, useState, type CSSProperties, type MouseEvent, type ReactNode } from "react";
import type { RuntimeMode } from "@goat/contracts";
import { ComposerSurface } from "../../../components/chat/ComposerSurface";
import { ComposerAttachAction, ComposerAttachButton } from "../../../components/chat/ComposerAttachAction";
import { ComposerFooterModeControls, type RuntimeModeOption } from "../../../components/chat/ComposerFooterControls";
import { resolveCompatibleRuntimeMode } from "../../../components/chat/runtimeModeConfig";
import { makeWorkspaceFileDropHandlers } from "../../../components/chat/workspaceFileDrop";
import { cn } from "../../../lib/utils";
import { V1Boundary } from "../../V1Boundary.tsx";
import type { ComposerUploads } from "../useComposerAttachmentUploads.ts";
import { ComposerAttachmentStrip } from "./ComposerAttachmentStrip.tsx";

const noop = () => {};

const INTERACTIVE_COMPOSER_DESCENDANT =
  'button, a, input, select, textarea, [role="button"], [role="combobox"], [role="menuitem"], [role="option"], [data-slot="select-trigger"], [data-chat-composer-top-drawer]';

export function V1ThreadComposer(props: {
  readonly variant?: "thread" | "bot" | undefined;
  readonly input: ReactNode;
  readonly picker: ReactNode;
  readonly send: ReactNode;
  readonly banner?: ReactNode;
  readonly drawer?: ReactNode;
  readonly stashBadge?: ReactNode;
  readonly stashMenu?: ReactNode;
  readonly triggerMenu?: ReactNode;
  readonly footerExtra?: ReactNode;
  readonly runtimeMode?: string | undefined;
  readonly onRuntimeModeChange?: ((mode: RuntimeMode) => void) | null | undefined;
  readonly attachments?: ComposerUploads | null | undefined;
  /** The new thread's v1 BranchToolbar (context strip under the composer, ChatView.tsx:3907-3973). */
  readonly contextStrip?: ReactNode;
}) {
  const variant = props.variant ?? "thread";
  const showRuntimeMode = variant !== "bot" && props.runtimeMode !== undefined;
  const resolvedRuntimeMode = (props.runtimeMode ?? "full-access") as RuntimeMode;
  // GOAT 2 provider entries report no supported modes, which v1 reads as "all" (runtimeModeConfig.ts:40-42).
  const { options } = resolveCompatibleRuntimeMode(resolvedRuntimeMode, undefined);
  const modeOptions: ReadonlyArray<RuntimeModeOption> = options;

  const formRef = useRef<HTMLDivElement | null>(null);
  const [isDragOver, setIsDragOver] = useState(false);

  const focusEditor = () => {
    const editor = formRef.current?.querySelector<HTMLElement>('[data-testid="composer-editor"]');
    if (!editor || editor.getAttribute("aria-disabled") === "true") return;
    editor.focus();
  };

  // Clicking empty padding on the composer surface focuses the inline TipTap editor without disturbing controls.
  const handleSurfaceMouseDown = useCallback((event: MouseEvent<HTMLDivElement>) => {
    if (event.button !== 0) return;
    const target = event.target;
    if (!(target instanceof Element)) return;
    if (target.closest('[data-testid="composer-editor"]')) return;
    if (target.closest(INTERACTIVE_COMPOSER_DESCENDANT)) return;
    const editor = formRef.current?.querySelector<HTMLElement>('[data-testid="composer-editor"]');
    if (!editor || editor.getAttribute("aria-disabled") === "true") return;
    event.preventDefault();
    editor.focus();
  }, []);

  const uploads = props.attachments ?? null;
  const canAttach = uploads !== null && uploads.available;
  const dragOver = canAttach && isDragOver;
  const dropHandlers = canAttach
    ? makeWorkspaceFileDropHandlers({
        setDragActive: setIsDragOver,
        addFiles: (files) => {
          uploads.add(files);
          focusEditor();
        },
        addFolders: noop,
      })
    : null;
  const addComposerAttachments = async (files: File[]) => {
    if (!canAttach || files.length === 0) return false;
    uploads.add(files);
    return false;
  };

  const boundaryStyle: CSSProperties =
    variant === "bot"
      ? {
          backgroundColor: "var(--background)",
          boxSizing: "border-box",
          paddingBottom: 18,
          paddingInline: "var(--goat2-bot-gutter, clamp(12px, 3.5cqi, 24px))",
          paddingTop: 10,
          width: "100%",
          ["--chat-content-max-width" as string]: "40.75rem",
        }
      : {
          backgroundColor: "var(--background)",
          boxSizing: "border-box",
          paddingBottom: 20,
          paddingInline: "var(--goat2-chat-gutter, clamp(16px, 4.5cqi, 48px))",
          paddingTop: 8,
        };

  return (
    <V1Boundary data-goat2-composer="" data-composer-variant={variant} style={boundaryStyle}>
      <div
        data-chat-composer-stack="true"
        className="group/composer-stack pointer-events-auto relative z-10 mx-auto w-full max-w-(--chat-content-max-width)"
      >
        {props.stashBadge ? (
          <div className="mb-1 flex items-center justify-end">{props.stashBadge}</div>
        ) : null}
        <ComposerSurface.Shell>
          <ComposerSurface.Host>
            <div className="relative z-10">
              <div
                ref={formRef}
                className="mx-auto w-full min-w-0 max-w-(--chat-content-max-width)"
                data-chat-composer-form="true"
              >
                {props.triggerMenu}
                {props.banner}
                {props.stashMenu}
                <div className="relative">
                  <ComposerSurface.Main>
                    <div
                      data-chat-composer-surface="true"
                      data-drag-over={dragOver ? "true" : undefined}
                      onMouseDown={handleSurfaceMouseDown}
                      onDragEnter={dropHandlers?.onDragEnter}
                      onDragOver={dropHandlers?.onDragOver}
                      onDragLeave={dropHandlers?.onDragLeave}
                      onDrop={dropHandlers?.onDrop}
                      className={cn(
                        "rounded-2xl transition-[background-color] duration-200",
                        dragOver && "bg-accent/45 ring-1 ring-inset ring-primary/70",
                      )}
                    >
                      {props.drawer}
                      <div
                        data-chat-composer-body="true"
                        className="relative cursor-text px-3 pb-2 sm:px-4 pt-3.5 sm:pt-4"
                      >
                        {uploads && uploads.items.length > 0 ? (
                          <ComposerAttachmentStrip
                            items={uploads.items}
                            onRemove={uploads.remove}
                            onRetry={uploads.retry}
                          />
                        ) : null}
                        <div className="relative">{props.input}</div>
                      </div>
                      <div
                        data-chat-composer-footer="true"
                        className="flex min-w-0 flex-nowrap items-center justify-between gap-0 overflow-visible ps-1.25 pe-3 pb-2 [--composer-control-text-scale:0.8] sm:ps-2.5 sm:pe-4"
                      >
                        <span
                          data-composer-attach="true"
                          aria-disabled={!canAttach || undefined}
                          className={cn("inline-flex", !canAttach && "opacity-60")}
                        >
                          {canAttach ? (
                            <ComposerAttachAction
                              addComposerAttachments={addComposerAttachments}
                              focusComposer={focusEditor}
                            />
                          ) : (
                            <span inert className="inline-flex">
                              <ComposerAttachButton onOpenPicker={noop} />
                            </span>
                          )}
                        </span>
                        <div
                          data-chat-composer-controls="left"
                          data-chat-composer-footer-controls="true"
                          className="relative -m-1 flex min-w-0 flex-1 items-center gap-1 p-1 ms-0"
                        >
                          <span
                            aria-hidden="true"
                            data-resting-controls-spacer
                            className="-order-1 min-w-2 flex-1"
                          />
                          {props.picker}
                          {showRuntimeMode ? (
                            <div
                              data-resting-block="mode"
                              className="order-first flex w-max min-w-max shrink-0 items-center gap-1"
                              {...(props.onRuntimeModeChange
                                ? {}
                                : { inert: true, "aria-disabled": true })}
                            >
                              <ComposerFooterModeControls
                                showInteractionModeToggle={false}
                                interactionMode="default"
                                runtimeMode={resolvedRuntimeMode}
                                runtimeModeOptions={modeOptions}
                                size="sm"
                                onToggleInteractionMode={noop}
                                onRuntimeModeChange={props.onRuntimeModeChange ?? noop}
                              />
                            </div>
                          ) : null}
                        </div>
                        <div
                          data-chat-composer-actions="right"
                          className="ms-1 flex shrink-0 flex-nowrap items-center justify-end gap-2"
                        >
                          {props.footerExtra}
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
