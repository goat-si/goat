// The thread composer drawn from v1 (lane F, gap G5; docs/DECISIONS.md 2026-11-29 slice 3). The frame and footer are
// v1 ChatComposer's own markup at goat 916b5ccc1b2: ComposerSurface.Shell / Host (ChatView.tsx:3672-3679), the form, the
// surface (ChatComposer.tsx:3491-3512), the body (:3555-3561) and the footer row (:3747-3790); the controls inside it
// are lifted verbatim: ComposerAttachButton (ComposerAttachAction.tsx), ComposerFooterModeControls (runtime mode,
// ComposerFooterControls.tsx) with v1 runtimeModeConfig. GOAT 2 deltas: the model and effort controls are GOAT 2's
// ModelChip (owner board 1QM8-2, P2-M; one model control and one effort control), passed in as `picker`, in the place
// v1's ComposerControlsBar gives ComposerModelPicker + traits (ComposerControlsBar.tsx:306-312); the controls row drops
// v1's overflow-x-auto scroller (the ModelChip popover is positioned inside the row and would be clipped); the editor is
// a textarea until the tiptap lift (owner 2026-11-29), which sends on Enter, so v1's <form> is a div (the dock brings its
// own form around v1's submit buttons, seam dock/useRequestDock.tsx); the request dock (structure/70) is the drawer inside the frame;
// attachments are a Planned shell (v1's button, inert).
import type { ReactNode } from "react";
import type { RuntimeMode } from "@goat/contracts";
import { ComposerSurface } from "../../../components/chat/ComposerSurface";
import { ComposerAttachButton } from "../../../components/chat/ComposerAttachAction";
import { ComposerFooterModeControls, type RuntimeModeOption } from "../../../components/chat/ComposerFooterControls";
import { resolveCompatibleRuntimeMode } from "../../../components/chat/runtimeModeConfig";
import { V1Boundary } from "../../V1Boundary.tsx";

const noop = () => {};

export function V1ThreadComposer(props: {
  readonly input: ReactNode;
  readonly picker: ReactNode;
  readonly send: ReactNode;
  readonly banner?: ReactNode;
  readonly drawer?: ReactNode;
  readonly stashBadge?: ReactNode;
  readonly stashMenu?: ReactNode;
  readonly triggerMenu?: ReactNode;
  readonly footerExtra?: ReactNode;
  readonly runtimeMode: string;
  readonly onRuntimeModeChange: ((mode: RuntimeMode) => void) | null;
  readonly attachments: { readonly title: string };
  /** The new thread's v1 BranchToolbar (context strip under the composer, ChatView.tsx:3907-3973). */
  readonly contextStrip?: ReactNode;
}) {
  // GOAT 2 provider entries report no supported modes, which v1 reads as "all" (runtimeModeConfig.ts:40-42).
  const { options } = resolveCompatibleRuntimeMode(props.runtimeMode as RuntimeMode, undefined);
  const modeOptions: ReadonlyArray<RuntimeModeOption> = options;
  return (
    <V1Boundary data-goat2-composer="" style={{ backgroundColor: "var(--background)", boxSizing: "border-box", paddingInline: 48, paddingTop: 8, paddingBottom: 20 }}>
      <div data-chat-composer-stack="true" className="group/composer-stack pointer-events-auto relative z-10 mx-auto w-full max-w-(--chat-content-max-width)">
        {props.stashBadge ? (
          <div className="mb-1 flex items-center justify-end">{props.stashBadge}</div>
        ) : null}
        <ComposerSurface.Shell>
          <ComposerSurface.Host>
            <div className="relative z-10">
              <div className="mx-auto w-full min-w-0 max-w-(--chat-content-max-width)" data-chat-composer-form="true">
                {props.triggerMenu}
                {props.banner}
                {props.stashMenu}
                <div className="relative">
                  <ComposerSurface.Main>
                    <div data-chat-composer-surface="true" className="rounded-2xl transition-[background-color] duration-200">
                      {props.drawer}
                      <div data-chat-composer-body="true" className="relative px-3 pb-2 sm:px-4 pt-3.5 sm:pt-4">
                        <div className="relative">{props.input}</div>
                      </div>
                      <div data-chat-composer-footer="true" className="flex min-w-0 flex-nowrap items-center justify-between gap-0 overflow-visible ps-1.25 pe-3 pb-2 [--composer-control-text-scale:0.8] sm:ps-2.5 sm:pe-4">
                        <span data-planned="attachments" title={props.attachments.title} aria-disabled="true" className="inline-flex opacity-60">
                          <span inert className="inline-flex"><ComposerAttachButton onOpenPicker={noop} /></span>
                        </span>
                        <div data-chat-composer-controls="left" data-chat-composer-footer-controls="true" className="relative -m-1 flex min-w-0 flex-1 items-center gap-1 p-1 ms-0">
                          <span aria-hidden="true" data-resting-controls-spacer className="-order-1 min-w-2 flex-1" />
                          {props.picker}
                          <div data-resting-block="mode" className="order-first flex w-max min-w-max shrink-0 items-center gap-1"
                            {...(props.onRuntimeModeChange ? {} : { inert: true, "aria-disabled": true })}>
                            <ComposerFooterModeControls showInteractionModeToggle={false} interactionMode="default"
                              runtimeMode={props.runtimeMode as RuntimeMode} runtimeModeOptions={modeOptions} size="sm"
                              onToggleInteractionMode={noop} onRuntimeModeChange={props.onRuntimeModeChange ?? noop} />
                          </div>
                        </div>
                        <div data-chat-composer-actions="right" className="ms-1 flex shrink-0 flex-nowrap items-center justify-end gap-2">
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
