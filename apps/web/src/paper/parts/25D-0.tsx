// @paper-parts board 25D-0
/* eslint-disable -- generated board slice, joined back into one parts text */
import type { ReactNode } from "react";
import type { El } from "../parts.tsx";

// @paper-parts-body
// @paper-parts-segment 59
/** 25D-0 0.0.1.1.1.0.1 */
export function ThreadPanel({ back, open, close, title, meta, body, openTag }: { back: El; open: El; close: El; title: ReactNode; meta: ReactNode; body: ReactNode; openTag: ReactNode }) {
  return (
    <div style={{ borderLeftColor: 'var(--goat2-border, #ECECEC)', borderLeftStyle: 'solid', borderLeftWidth: '1px', boxSizing: 'border-box', display: 'flex', flexDirection: 'column', flexShrink: '0', gap: '16px', minWidth: '0px', overflow: 'clip', paddingBlock: '18px', paddingInline: '16px', width: '320px' }}>
      <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', justifyContent: 'space-between' }}>
        <svg {...back} width="16" height="16" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: '0' }}>
          <path d="m12 19-7-7 7-7" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <path d="M19 12H5" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
        <div style={{ boxSizing: 'border-box', display: 'flex', gap: '2px' }}>
          {openTag}
          <div {...open} style={{ alignItems: 'center', backgroundColor: 'var(--goat2-surface-muted, #F3F3F3)', borderRadius: 'calc(var(--radius-control) - 2px)', boxSizing: 'border-box', display: 'flex', flexShrink: '0', height: '32px', justifyContent: 'center', position: 'relative', width: '32px' }}>
            <svg width="16" height="16" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: '0' }}>
              <path d="M15 3h6v6" fill="none" stroke="var(--goat2-ink, #0D0D0D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
              <path d="m21 3-7 7" fill="none" stroke="var(--goat2-ink, #0D0D0D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
              <path d="m3 21 7-7" fill="none" stroke="var(--goat2-ink, #0D0D0D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
              <path d="M9 21H3v-6" fill="none" stroke="var(--goat2-ink, #0D0D0D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
            </svg>
          </div>
          <div {...close} style={{ alignItems: 'center', borderRadius: 'calc(var(--radius-control) - 2px)', boxSizing: 'border-box', display: 'flex', flexShrink: '0', height: '32px', justifyContent: 'center', width: '32px' }}>
            <svg width="16" height="16" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: '0' }}>
              <path d="M18 6 6 18" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
              <path d="m6 6 12 12" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
            </svg>
          </div>
        </div>
      </div>
      <div style={{ boxSizing: 'border-box', display: 'flex', flexDirection: 'column', gap: '4px' }}>
        <div data-panel-title="" style={{ boxSizing: 'border-box', color: 'var(--goat2-ink, #0D0D0D)', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '16px', fontVariationSettings: '"wght" 600', fontWeight: 600, lineHeight: '20px' }}>
          {title}
        </div>
        <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted, #5D5D5D)', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12px', lineHeight: '16px' }}>
          {meta}
        </div>
      </div>
      <div style={{ backgroundColor: 'var(--goat2-border, #ECECEC)', boxSizing: 'border-box', flexShrink: 0, height: '1px' }} />
      {body}
    </div>
  );
}

// @paper-parts-segment 60
/** 25D-0 0.0.1.1.1.0.1.3 */
export function PanelUserBubble({ text }: { text: ReactNode }) {
  return (
    <div style={{ alignItems: 'end', boxSizing: 'border-box', display: 'flex', flexDirection: 'column', gap: '4px' }}>
      <div style={{ backgroundColor: 'var(--goat2-message-user, #0D0D0D)', borderRadius: 'calc(var(--radius-bubble) + 2px)', boxSizing: 'border-box', maxWidth: '80%', paddingBlock: '7px', paddingInline: '13px' }}>
        <div style={{ boxSizing: 'border-box', color: 'var(--goat2-message-user-ink, #FFFFFF)', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '13.5px', lineHeight: '19px' }}>
          {text}
        </div>
      </div>
    </div>
  );
}

// @paper-parts-segment 61
/** 25D-0 0.0.1.1.1.0.1.5 */
export function PanelAnswer({ text }: { text: ReactNode }) {
  return (
    <div style={{ boxSizing: 'border-box', maxWidth: '680px', paddingBlock: '2px', paddingInline: '4px' }}>
      <div style={{ boxSizing: 'border-box', color: 'var(--goat2-ink, #0D0D0D)', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '13.5px', lineHeight: '21px' }}>
        {text}
      </div>
    </div>
  );
}

