import { useWebT } from "../i18n/index.ts";
import { workspaceAreaProps } from "@v1/surfaces";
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

//
// P3-W: the chat column and v1's right panel share one row (data-workspace-row, v1 ChatView's workspace layout): the
// header, the main pane and the window's top-right controls live in the chat column, so an open inline panel takes the
// row's right end from the title bar down and its own tab row (tabs, "+", full view, collapse) sits in the title bar.
// G34: the chat column is v1's data-chat-column with its header (data-chat-header) inside (v1 ChatView.tsx:3361-3371), so
// the terminal drawer's cap (terminalDrawerLayout.ts readDrawerLayout) subtracts the header from the column it measures.
export function ThreadFrame({ rail, main, header, headerActions, lights, sidebar, toggle, bottom, panel, stamp, sidebarWidth, headerInset, collapsedInset, sideChat, threadPanel, rightPanel, panelInline, chatAway, rowRef, sidebarResizeHandle, sidebarOverlay, onDismissOverlay }: { rail: ReactNode; main: ReactNode; header: ReactNode; headerActions?: ReactNode; lights: ReactNode; sidebar: ReactNode; toggle: ReactNode; bottom: El; panel: El; stamp: ReactNode; sidebarWidth: number; headerInset?: number | undefined; collapsedInset?: number | undefined;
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
  return (
    <div data-frame="" data-thread-frame="" data-sidebar-open={inlineOpen ? 'true' : 'false'} data-sidebar-state={inlineOpen ? 'expanded' : 'collapsed'} style={{ ['--goat2-sidebar-width' as string]: `${sidebarWidth}px`, ...(titlebarInset !== undefined ? { ['--workspace-titlebar-content-left' as string]: `${titlebarInset}px`, ['--workspace-collapsed-brand-inline-size' as string]: '0px' } : {}), backgroundColor: 'var(--goat2-bg, #FFFFFF)', boxSizing: 'border-box', display: 'flex', flexDirection: 'column', fontSize: '12px', fontSynthesis: 'none', lineHeight: '16px', MozOsxFontSmoothing: 'grayscale', overflow: 'clip', overflowWrap: 'anywhere', WebkitFontSmoothing: 'antialiased' }}>
      <div style={{ backgroundColor: 'var(--goat2-bg, #FFFFFF)', boxSizing: 'border-box', flexShrink: 0, height: '900px', minHeight: '0px', overflow: 'clip', position: 'relative', width: '1440px' }}>
        <div data-rail-col="" style={{ bottom: '0px', boxSizing: 'border-box', display: 'flex', flexDirection: 'column', left: '0px', position: 'absolute', top: '40px', width: '44px' }}>
          {rail}
        </div>
        <div data-workspace-row="" ref={rowRef} style={{ bottom: '0px', boxSizing: 'border-box', display: 'flex', left: mainLeft, position: 'absolute', right: '0px', top: '0px' }}>
          <div {...workspaceAreaProps("conversation", 1, t("workspace.conversation"))} data-chat-column="" data-chat-column-maximized-away={chatAway ? 'true' : 'false'} inert={chatAway} style={{ boxSizing: 'border-box', flex: chatAway ? 'none' : '1 1 0%', minWidth: 0, overflow: 'clip', position: 'relative', width: chatAway ? 0 : undefined }}>
            <div style={{ backgroundColor: 'var(--goat2-canvas, #FFFFFF)', bottom: '0px', boxSizing: 'border-box', display: 'flex', flexDirection: 'column', left: '0px', position: 'absolute', right: '0px', top: '40px' }}>
              {main}
            </div>
            <div data-topbar="" data-chat-header="" style={{ alignItems: 'center', backgroundColor: 'var(--goat2-canvas, #FFFFFF)', color: 'var(--goat2-ink, #0D0D0D)', boxSizing: 'border-box', display: 'flex', height: '40px', left: '0px', paddingLeft: '20px', paddingRight: '13px', ...(headerInset !== undefined ? { paddingLeft: `${headerInset}px` } : {}), position: 'absolute', right: '0px', top: '0px' }}>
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
                <div {...bottom} style={{ alignItems: 'center', borderRadius: '8px', boxSizing: 'border-box', display: 'flex', flexShrink: 0, height: '28px', justifyContent: 'center', minWidth: '28px', width: '28px' }}>
                  <svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24" style={{ flexShrink: '0', opacity: '0.8' }}>
                    <path d="M13 2C16.771 2 18.657 2 19.828 3.172C21 4.343 21 6.229 21 10L21 14C21 17.771 21 19.657 19.828 20.828C18.657 22 16.771 22 13 22L11 22C7.229 22 5.343 22 4.172 20.828C3 19.657 3 17.771 3 14L3 10C3 6.229 3 4.343 4.172 3.172C5.343 2 7.229 2 11 2L13 2Z" fill="none" stroke="var(--goat2-ink, #0D0D0D)" strokeWidth="1.75" strokeLinecap="round" />
                    <path d="M3 15L21 15" fill="none" stroke="var(--goat2-ink, #0D0D0D)" strokeWidth="1.75" strokeLinecap="round" />
                  </svg>
                </div>
                {!panelInline && <div {...panel} style={{ alignItems: 'center', borderRadius: '8px', boxSizing: 'border-box', display: 'flex', flexShrink: 0, height: '28px', justifyContent: 'center', minWidth: '28px', width: '28px' }}>
                  <svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24" style={{ flexShrink: '0', opacity: '0.8' }}>
                    <path d="M2 11C2 7.229 2 5.343 3.172 4.172C4.343 3 6.229 3 10 3H14C17.771 3 19.657 3 20.828 4.172C22 5.343 22 7.229 22 11V13C22 16.771 22 18.657 20.828 19.828C19.657 21 17.771 21 14 21H10C6.229 21 4.343 21 3.172 19.828C2 18.657 2 16.771 2 13V11Z" fill="none" stroke="var(--goat2-ink, #0D0D0D)" strokeWidth="1.75" strokeLinecap="round" />
                    <path d="M15 21L15 3" fill="none" stroke="var(--goat2-ink, #0D0D0D)" strokeWidth="1.75" strokeLinecap="round" />
                  </svg>
                </div>}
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
          <div data-sidebar-scrim="" aria-hidden="true" onClick={onDismissOverlay} style={{ backgroundColor: 'var(--goat2-backdrop, #F2F2F3)', bottom: '0px', left: '44px', opacity: 0.65, position: 'absolute', right: '0px', top: '39px', zIndex: 35 }} />
        ) : null}
        <div {...workspaceAreaProps("sidebar", 0, t("nav.threads"))} data-workspace-unavailable={!(inlineOpen || sidebarOverlay) ? "true" : undefined} data-sidebar-col="" data-sidebar-overlay={sidebarOverlay ? 'true' : undefined} style={{ boxSizing: 'border-box', display: 'flex', flexDirection: 'column', height: '900px', left: '44px', position: 'absolute', top: '0px', width: sidebarColWidth, ...(sidebarOverlay ? { backgroundColor: 'var(--goat2-bg, #FFFFFF)', boxShadow: 'var(--goat2-shadow-dialog)', maxWidth: 'calc(100% - 44px)', zIndex: 40 } : {}) }}>
          {(inlineOpen || sidebarOverlay) ? (
            <div data-workspace-bg="" style={{ backgroundColor: 'var(--goat2-sidebar, #F7F7F7)', borderBottomLeftRadius: '14px', borderTopLeftRadius: '14px', bottom: '0px', boxSizing: 'border-box', left: '0px', position: 'absolute', right: '0px', top: '39px' }} />
          ) : null}
          {sidebar}
          {inlineOpen ? sidebarResizeHandle : null}
        </div>
        <div data-overlay="" style={{ borderBottomLeftRadius: '14px', borderLeftColor: 'var(--goat2-card-border, #E2E2E2)', borderLeftStyle: 'solid', borderLeftWidth: '0.5px', borderTopColor: 'var(--goat2-card-border, #E2E2E2)', borderTopLeftRadius: '14px', borderTopStyle: 'solid', borderTopWidth: '0.5px', bottom: '0px', boxSizing: 'border-box', left: '44px', position: 'absolute', right: '0px', top: '39px' }} />
        <div data-thread-titlebar-controls="" style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', height: '28px', left: '91px', position: 'absolute', top: '6px', zIndex: 45 }}>
          {toggle}
        </div>
      </div>
    </div>
  );
}
