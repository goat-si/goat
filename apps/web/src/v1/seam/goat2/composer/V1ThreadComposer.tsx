// Unified compact 1-line auto-growing composer for GOAT 2 Threads and BotChat (D-2026-12-01-C, G24).
// Built on lifted v1 ComposerSurface, ComposerAttachButton, and ComposerFooterModeControls (@916b5ccc1b2),
// with a stable non-unmounting DOM layout that switches seamlessly between:
// - Compact 1-line resting pill (~48-52px, rounded-[24px]) when single-line & unobstructed & width >= 460px
// - Auto-expanded 2-row tray (rounded-2xl, auto-growing up to max-h-52) on multiline/wrap/dock/editing/chips/narrow width.
import { useCallback, useRef, type CSSProperties, type MouseEvent, type ReactNode } from "react";
import type { RuntimeMode } from "@goat/contracts";
import { ComposerSurface } from "../../../components/chat/ComposerSurface";
import { ComposerAttachButton } from "../../../components/chat/ComposerAttachAction";
import { ComposerFooterModeControls, type RuntimeModeOption } from "../../../components/chat/ComposerFooterControls";
import { resolveCompatibleRuntimeMode } from "../../../components/chat/runtimeModeConfig";
import { cn } from "../../../lib/utils";
import { V1Boundary } from "../../V1Boundary.tsx";
import { useComposerSingleRow } from "./useComposerSingleRow.ts";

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
  readonly attachments: { readonly title: string };
  /** The new thread's v1 BranchToolbar (context strip under the composer, ChatView.tsx:3907-3973). */
  readonly contextStrip?: ReactNode;
  /** Current draft text for deterministic compact vs expanded measurement. */
  readonly prompt?: string | undefined;
  /** Force expanded 2-row tray (e.g. editing queued message, large paste chips, review comments, attachments). */
  readonly forceExpanded?: boolean | undefined;
}) {
  const variant = props.variant ?? "thread";
  const showRuntimeMode = variant !== "bot" && props.runtimeMode !== undefined;
  const resolvedRuntimeMode = (props.runtimeMode ?? "full-access") as RuntimeMode;
  // GOAT 2 provider entries report no supported modes, which v1 reads as "all" (runtimeModeConfig.ts:40-42).
  const { options } = resolveCompatibleRuntimeMode(resolvedRuntimeMode, undefined);
  const modeOptions: ReadonlyArray<RuntimeModeOption> = options;

  const formRef = useRef<HTMLDivElement | null>(null);
  const eligibleForCompact = !props.drawer && !props.forceExpanded;
  const isCompactSingleRow = useComposerSingleRow({
    formRef,
    eligible: eligibleForCompact,
    prompt: props.prompt,
  });

  // Clicking empty padding on the composer pill/surface focuses the inline TipTap editor without disturbing controls.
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

  const boundaryStyle: CSSProperties =
    variant === "bot"
      ? {
          backgroundColor: "var(--background)",
          boxSizing: "border-box",
          paddingBottom: 18,
          paddingInline: 24,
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
    <V1Boundary
      data-goat2-composer=""
      data-composer-variant={variant}
      data-composer-layout={isCompactSingleRow ? "compact" : "expanded"}
      style={boundaryStyle}
    >
      <div
        data-chat-composer-stack="true"
        className="group/composer-stack pointer-events-auto relative z-10 mx-auto w-full max-w-(--chat-content-max-width)"
      >
        {props.stashBadge ? (
          <div className="mb-1 flex items-center justify-end">{props.stashBadge}</div>
        ) : null}
        <ComposerSurface.Shell
          className={cn(isCompactSingleRow && "before:rounded-[24px]")}
        >
          <ComposerSurface.Host className={cn(isCompactSingleRow && "rounded-[24px]")}>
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
                  <ComposerSurface.Main className={cn(isCompactSingleRow && "rounded-[24px]")}>
                    <div
                      data-chat-composer-surface="true"
                      data-composer-layout={isCompactSingleRow ? "compact" : "expanded"}
                      onMouseDown={handleSurfaceMouseDown}
                      className={cn(
                        "transition-[background-color,border-radius] duration-150",
                        isCompactSingleRow ? "rounded-[24px]" : "rounded-2xl",
                      )}
                    >
                      {props.drawer}
                      {/* Stable non-unmounting grid/column layout so TipTap never loses focus on compact <-> expanded. */}
                      <div
                        data-chat-composer-layout-grid="true"
                        className={cn(
                          "grid min-w-0",
                          isCompactSingleRow
                            ? "min-h-[48px] cursor-text grid-cols-[auto_minmax(0,1fr)_auto] items-center gap-x-1.5 px-2.5 py-1.5 sm:px-3"
                            : "grid-cols-1",
                        )}
                      >
                        <div
                          data-chat-composer-body="true"
                          className={cn(
                            "relative min-w-0",
                            isCompactSingleRow
                              ? "col-start-2 row-start-1 px-1 py-0.5"
                              : "col-start-1 row-start-1 px-3 pt-3.5 pb-2 sm:px-4 sm:pt-4",
                          )}
                        >
                          <div className="relative">{props.input}</div>
                        </div>

                        <div
                          data-chat-composer-footer="true"
                          className={cn(
                            "[--composer-control-text-scale:0.8]",
                            isCompactSingleRow
                              ? "contents"
                              : "col-start-1 row-start-2 flex min-w-0 flex-nowrap items-center justify-between gap-0 overflow-visible ps-1.25 pe-3 pb-2 sm:ps-2.5 sm:pe-4",
                          )}
                        >
                          <div
                            data-chat-composer-leading="true"
                            className={cn(
                              "flex shrink-0 items-center",
                              isCompactSingleRow && "col-start-1 row-start-1",
                            )}
                          >
                            <span
                              data-planned="attachments"
                              title={props.attachments.title}
                              aria-disabled="true"
                              className="inline-flex opacity-60"
                            >
                              <span inert className="inline-flex">
                                <ComposerAttachButton onOpenPicker={noop} />
                              </span>
                            </span>
                          </div>

                          <div
                            data-chat-composer-controls="left"
                            data-chat-composer-footer-controls="true"
                            className={cn(
                              "relative flex min-w-0 items-center gap-1",
                              isCompactSingleRow
                                ? "col-start-3 row-start-1 shrink-0 flex-nowrap"
                                : "-m-1 flex-1 p-1 ms-0",
                            )}
                          >
                            {!isCompactSingleRow ? (
                              <span
                                aria-hidden="true"
                                data-resting-controls-spacer
                                className="-order-1 min-w-2 flex-1"
                              />
                            ) : null}
                            {showRuntimeMode ? (
                              <div
                                data-resting-block="mode"
                                className={cn(
                                  "flex w-max min-w-max shrink-0 items-center gap-1",
                                  !isCompactSingleRow && "order-first",
                                )}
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
                            {props.picker}
                            <div
                              data-chat-composer-actions="right"
                              className={cn(
                                "flex shrink-0 flex-nowrap items-center justify-end",
                                isCompactSingleRow ? "ms-0.5 gap-1.5" : "ms-1 gap-2",
                              )}
                            >
                              {props.footerExtra}
                              {props.send}
                            </div>
                          </div>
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
