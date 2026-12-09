// @paper-parts board 1N65-1
/* eslint-disable -- generated board slice, joined back into one parts text */
import type { ReactNode } from "react";

// @paper-parts-body
// @paper-parts-segment 101
/** 1N65-1 0.0.2.1.1 */
export function UpdatingLine({ text }: { text: ReactNode }) {
  return (
    <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexShrink: 0, gap: '6px', height: '24px', paddingInline: '12px' }}>
      <div style={{ backgroundColor: 'var(--goat2-accent-blue, #0169CC)', borderRadius: '3px', boxSizing: 'border-box', display: 'inline-block', flexShrink: '0', height: '6px', width: '6px' }} />
      <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted, #5D5D5D)', display: 'inline-block', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12px', lineHeight: '16px' }}>
        {text}
      </div>
    </div>
  );
}

