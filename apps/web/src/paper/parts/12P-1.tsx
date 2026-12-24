// @paper-parts board 12P-1
/* eslint-disable -- generated board slice, joined back into one parts text */
import type { ReactNode } from "react";

// @paper-parts-body
// @paper-parts-segment 55
/** 12P-1 0.0.1.1.1.0.0.0.4 */
export function SentMessage({ text, face, status, actions }: { text: ReactNode; face: ReactNode; status: ReactNode; actions: ReactNode }) {
  return (
    <div style={{ boxSizing: 'border-box', display: 'flex', flexDirection: 'column', gap: '6px' }}>
      <div style={{ alignItems: 'end', boxSizing: 'border-box', display: 'flex', flexDirection: 'column', gap: '4px' }}>
        <div style={{ backgroundColor: 'var(--goat2-message-user, #0D0D0D)', borderRadius: 'calc(var(--radius-bubble) + 2px)', boxSizing: 'border-box', maxWidth: '80%', paddingBlock: '9px', paddingInline: '16px' }}>
          <div style={{ boxSizing: 'border-box', color: 'var(--goat2-message-user-ink, #FFFFFF)', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '16px', lineHeight: '22px' }}>
            {text}
          </div>
        </div>
        <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', gap: '6px', paddingRight: '4px' }}>
          {face}
          <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted, #5D5D5D)', display: 'inline-block', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12px', lineHeight: '16px' }}>
            {status}
          </div>
          {actions}
        </div>
      </div>
    </div>
  );
}

