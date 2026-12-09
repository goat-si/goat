// @paper-parts board 2TLS-3
/* eslint-disable -- generated board slice, joined back into one parts text */
import type { El } from "../parts.tsx";

// @paper-parts-body
// @paper-parts-segment 45
/** 2TLS-3 0.0.1.1.2.1.2.3 */
export function ComposerSend({ button }: { button: El }) {
  return (
    <div {...button} style={{ alignItems: 'center', backgroundColor: 'var(--goat2-ink, #0D0D0D)', borderRadius: '999px', boxSizing: 'border-box', display: 'flex', flexShrink: '0', height: '28px', justifyContent: 'center', width: '28px' }}>
      <svg width="14" height="14" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ display: 'inline-block', flexShrink: 0 }}>
        <path d="M12 19V5" fill="none" stroke="var(--goat2-primary-ink, #FFFFFF)" strokeWidth="2.4" strokeLinecap="round" />
        <path d="m5 12 7-7 7 7" fill="none" stroke="var(--goat2-primary-ink, #FFFFFF)" strokeWidth="2.4" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    </div>
  );
}

