import { useWebT } from "../i18n/index.ts";
import { workspaceAreaProps } from "../surfaces.ts";
import { HintTooltip } from "../HintTooltip.tsx";
// Thread-mode frame (lane F). Was the generated part ThreadFrame (board 1NEM-1 path 0); the thread boards are now drawn
// from GOAT v1 code and are a visual check only (docs/DECISIONS.md 2026-11-29), so the frame is GOAT 2 code until v1's
// AppSidebarLayout is lifted. Change from the generated copy: the fixed title bar control (left 91px, top 6px, after the
// traffic lights) is a slot for v1's sidebar controls (seam goat2/ThreadSidebarTopBar.tsx) instead of a drawn toggle, and the
// sidebar column is sidebarWidth wide (v1 threadSidebarWidth.ts rule, seam useThreadSidebarWidth) instead of 256px; 0 while
// collapsed, when the main pane spans the workspace and its header starts after the title bar controls (headerInset, like
// v1's --workspace-collapsed-brand-inline-size).
/* eslint-disable */
import type { ReactNode } from "react";
import type { El } from "../paper/parts.tsx";
import { TITLEBAR_CONTROLS_LEFT } from "../shell/TopBar.tsx";

//
// P3-W: the chat column and v1's right panel share one row (data-workspace-row, v1 ChatView's workspace layout): the
// header, the main pane and the window's top-right controls live in the chat column, so an open inline panel takes the
// row's right end from the title bar down and its own tab row (tabs, "+", full view, collapse) sits in the title bar.
// G34: the chat column is v1's data-chat-column with its header (data-chat-header) inside (v1 ChatView.tsx:3361-3371), so
// the terminal drawer's cap (terminalDrawerLayout.ts readDrawerLayout) subtracts the header from the column it measures.
export function ThreadFrame({ rail, main, header, headerActions, lights, sidebar, toggle, bottom, bottomHint, panel, panelHint, panelBadge, stamp, sidebarWidth, headerInset, collapsedInset, controlsLeft, sideChat, threadPanel, rightPanel, panelInline, chatAway, rowRef, sidebarResizeHandle, sidebarOverlay, onDismissOverlay }: { rail: ReactNode; main: ReactNode; header: ReactNode; headerActions?: ReactNode; lights: ReactNode; sidebar: ReactNode; toggle: ReactNode; bottom: El; panel: El; stamp: ReactNode; sidebarWidth: number; headerInset?: number | undefined; collapsedInset?: number | undefined; controlsLeft?: number | undefined;
  /** Hover and focus hints of the terminal drawer and right panel toggles, shown with the app tooltip (HintTooltip). */
  bottomHint?: string;
  panelHint?: string;
  /** Cycle 06: the board's needs-you count pinned to the right panel toggle (lazy; nothing when nothing needs the person). */
  panelBadge?: ReactNode;
  /** P3-T wp5b: the side chat toggle, before the details toggle in the header controls order (side chat, menu,
   * terminal, panel); v1 ChatHeader.tsx:506-522. */
  sideChat?: ReactNode;
  /** Live thread panel control (V1ThreadDetailsPopover or NewThreadDetailsToggle). */
  threadPanel?: ReactNode;
  /** P3-W: v1's right panel (seam goat2/rightPanel), the row's last column. */
  rightPanel?: ReactNode;
  /** The inline panel is open: its tab row carries collapse, so the window's panel toggle is not drawn twice. */
  panelInline?: boolean;
  /** Full view (v1 ChatView.tsx:3358-3365): the chat column shrinks to 0 and goes inert. */
  chatAway?: boolean;
  /** The row the chat column and the panel share (v1 workspaceLayoutElement, caps the panel width). */
  rowRef?: (row: HTMLDivElement | null) => void;
  /** G23 Item B: right-edge resize handle rendered inside the inline sidebar column. */
  sidebarResizeHandle?: ReactNode;
  /** G23 Item C: narrow-window (< 768px) overlay drawer mode with scrim. */
  sidebarOverlay?: boolean | undefined;
  /** Dismisses the narrow-window overlay drawer on backdrop click. */
  onDismissOverlay?: (() => void) | undefined }) {
  const t = useWebT();
  const inlineOpen = sidebarWidth > 0 && !sidebarOverlay;
  const mainLeft = inlineOpen ? `calc(44px + var(--goat2-sidebar-width, ${sidebarWidth}px))` : '44px';
  const sidebarColWidth = sidebarOverlay || inlineOpen ? `var(--goat2-sidebar-width, ${sidebarWidth}px)` : '0px';
  const titlebarInset = collapsedInset ?? headerInset;
  const effectiveControlsLeft = controlsLeft ?? TITLEBAR_CONTROLS_LEFT;
  return (
    <div data-frame="" data-thread-frame="" data-sidebar-open={inlineOpen ? 'true' : 'false'} data-sidebar-state={inlineOpen ? 'expanded' : 'collapsed'} style={{ ['--goat2-sidebar-width' as string]: `${sidebarWidth}px`, ['--goat2-titlebar-controls-left' as string]: `${effectiveControlsLeft}px`, ...(titlebarInset !== undefined ? { ['--workspace-titlebar-content-left' as string]: `${titlebarInset}px`, ['--workspace-collapsed-brand-inline-size' as string]: '0px' } : {}), backgroundColor: 'var(--surface-shell)', boxSizing: 'border-box', display: 'flex', flexDirection: 'column', fontSize: '12px', fontSynthesis: 'none', lineHeight: '16px', MozOsxFontSmoothing: 'grayscale', overflow: 'clip', overflowWrap: 'anywhere', WebkitFontSmoothing: 'antialiased' }}>
      <div style={{ backgroundColor: 'var(--surface-shell)', boxSizing: 'border-box', flexShrink: 0, height: '100%', minHeight: '0px', overflow: 'clip', position: 'relative', width: '100%' }}>
        <div data-rail-col="" style={{ bottom: '0px', boxSizing: 'border-box', display: 'flex', flexDirection: 'column', left: '0px', position: 'absolute', top: '40px', width: '44px' }}>
          {rail}
        </div>
        <div data-workspace-row="" ref={rowRef} style={{ bottom: '0px', boxSizing: 'border-box', display: 'flex', left: mainLeft, position: 'absolute', right: '0px', top: '0px' }}>
          <div {...workspaceAreaProps("conversation", 1, t("workspace.conversation"))} data-chat-column="" data-chat-column-maximized-away={chatAway ? 'true' : 'false'} inert={chatAway} style={{ backgroundColor: 'var(--surface-shell)', ...(inlineOpen ? { backgroundImage: 'linear-gradient(var(--surface-sidebar), var(--surface-sidebar))', backgroundPosition: 'left bottom', backgroundRepeat: 'no-repeat', backgroundSize: 'calc(var(--well-radius) + 2px) calc(var(--well-radius) + 2px)' } : {}), boxSizing: 'border-box', flex: chatAway ? 'none' : '1 1 0%', minWidth: 0, overflow: 'clip', position: 'relative', width: chatAway ? 0 : undefined }}>
            <div data-main-well="" style={{ backgroundColor: 'var(--surface-well)', borderBottomLeftRadius: 'var(--well-radius)', borderLeftColor: 'var(--well-rim)', borderLeftStyle: 'solid', borderLeftWidth: '1px', borderTopColor: 'var(--well-rim-top)', borderTopLeftRadius: 'var(--well-radius)', borderTopStyle: 'solid', borderTopWidth: '1px', bottom: '0px', boxSizing: 'border-box', display: 'flex', flexDirection: 'column', left: '0px', overflow: 'clip', position: 'absolute', right: '0px', top: '40px' }}>
              {main}
            </div>
            <div data-topbar="" data-chat-header="" style={{ alignItems: 'center', backgroundColor: 'var(--surface-shell)', color: 'var(--fg-primary)', boxSizing: 'border-box', display: 'flex', height: '40px', left: '0px', paddingLeft: '20px', paddingRight: panelInline ? '13px' : 'max(13px, var(--workspace-native-controls-inset, 0px))', ...(headerInset !== undefined ? { paddingLeft: `${headerInset}px` } : {}), position: 'absolute', right: '0px', top: '0px' }}>
              {/* P3-W: the header shrinks (its title ellipsizes) beside the window controls instead of running under them. */}
              <div data-header-slot="" style={{ display: 'flex', flex: '1 1 0%', minWidth: 0 }}>
                {header}
              </div>
              {headerActions ? (
                <div data-header-actions="" style={{ alignItems: 'center', display: 'flex', flexShrink: 0, gap: '6px', marginLeft: '8px' }}>
                  {headerActions}
                </div>
              ) : null}
              <div data-window-controls="" style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', gap: '4px', flexShrink: 0, height: '40px', marginLeft: '8px' }}>
                {stamp}
                {sideChat}
                {threadPanel}
                <HintTooltip label={bottomHint} describe>
                <div {...bottom} style={{ alignItems: 'center', borderRadius: '8px', boxSizing: 'border-box', display: 'flex', flexShrink: 0, height: '28px', justifyContent: 'center', minWidth: '28px', width: '28px' }}>
                  <svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24" style={{ flexShrink: '0', opacity: '0.8' }}>
                    <path d="M13 2C16.771 2 18.657 2 19.828 3.172C21 4.343 21 6.229 21 10L21 14C21 17.771 21 19.657 19.828 20.828C18.657 22 16.771 22 13 22L11 22C7.229 22 5.343 22 4.172 20.828C3 19.657 3 17.771 3 14L3 10C3 6.229 3 4.343 4.172 3.172C5.343 2 7.229 2 11 2L13 2Z" fill="none" stroke="var(--fg-primary)" strokeWidth="1.75" strokeLinecap="round" />
                    <path d="M3 15L21 15" fill="none" stroke="var(--fg-primary)" strokeWidth="1.75" strokeLinecap="round" />
                  </svg>
                </div>
                </HintTooltip>
                {!panelInline && <HintTooltip label={panelHint}><div {...panel} style={{ alignItems: 'center', borderRadius: '8px', boxSizing: 'border-box', display: 'flex', flexShrink: 0, height: '28px', justifyContent: 'center', minWidth: '28px', position: 'relative', width: '28px' }}>
                  <svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24" style={{ flexShrink: '0', opacity: '0.8' }}>
                    <path d="M2 11C2 7.229 2 5.343 3.172 4.172C4.343 3 6.229 3 10 3H14C17.771 3 19.657 3 20.828 4.172C22 5.343 22 7.229 22 11V13C22 16.771 22 18.657 20.828 19.828C19.657 21 17.771 21 14 21H10C6.229 21 4.343 21 3.172 19.828C2 18.657 2 16.771 2 13V11Z" fill="none" stroke="var(--fg-primary)" strokeWidth="1.75" strokeLinecap="round" />
                    <path d="M15 21L15 3" fill="none" stroke="var(--fg-primary)" strokeWidth="1.75" strokeLinecap="round" />
                  </svg>
                  {panelBadge}
                </div></HintTooltip>}
              </div>
            </div>
          </div>
          {rightPanel}
        </div>
        <div data-topbar-left-drag="" style={{ boxSizing: 'border-box', height: '40px', left: '0px', position: 'absolute', top: '0px', width: mainLeft, zIndex: 42 }} />
        <div style={{ left: '0px', pointerEvents: 'none', position: 'absolute', top: '0px', zIndex: 44 }}>
          {lights}
        </div>
        {sidebarOverlay ? (
          <div data-sidebar-scrim="" aria-hidden="true" onClick={onDismissOverlay} style={{ backgroundColor: 'var(--goat2-backdrop)', bottom: '0px', left: '44px', opacity: 0.65, position: 'absolute', right: '0px', top: '40px', zIndex: 35 }} />
        ) : null}
        <div {...workspaceAreaProps("sidebar", 0, t("nav.threads"))} data-workspace-unavailable={!(inlineOpen || sidebarOverlay) ? "true" : undefined} data-sidebar-col="" data-sidebar-overlay={sidebarOverlay ? 'true' : undefined} style={{ boxSizing: 'border-box', display: 'flex', flexDirection: 'column', height: '100%', left: '44px', position: 'absolute', top: '0px', width: sidebarColWidth, ...(sidebarOverlay ? { backgroundColor: 'var(--surface-sidebar)', boxShadow: 'var(--goat2-shadow-dialog)', maxWidth: 'calc(100% - 44px)', zIndex: 40 } : {}) }}>
          {(inlineOpen || sidebarOverlay) ? (
            <div data-workspace-bg="" style={{ backgroundColor: 'var(--surface-sidebar)', borderBottomLeftRadius: 'var(--well-radius)', borderLeftColor: 'var(--shell-rim)', borderLeftStyle: 'solid', borderLeftWidth: '1px', borderTopColor: 'var(--well-rim-top)', borderTopLeftRadius: 'var(--well-radius)', borderTopStyle: 'solid', borderTopWidth: '1px', bottom: '0px', boxSizing: 'border-box', left: '0px', pointerEvents: 'none', position: 'absolute', right: '0px', top: '40px' }} />
          ) : null}
          {sidebar}
          {inlineOpen ? sidebarResizeHandle : null}
        </div>
        <div data-thread-titlebar-controls="" style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', height: '28px', left: `${effectiveControlsLeft}px`, position: 'absolute', top: '6px', zIndex: 45 }}>
          {toggle}
        </div>
      </div>
    </div>
  );
}
