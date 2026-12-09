// @paper-parts board FF-1
/* eslint-disable -- generated board slice, joined back into one parts text */
import type { ReactNode } from "react";
import type { El } from "../parts.tsx";

// @paper-parts-body
// @paper-parts-segment 56
/** FF-1 0.0.0.0 */
export function TopLeftCollapsed({ lights, nav }: { lights: ReactNode; nav: ReactNode }) {
  return (
    <div data-topleft="" style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexShrink: '0', gap: '18px', paddingLeft: '20px', width: '176px' }}>
      {lights}
      {nav}
    </div>
  );
}

// @paper-parts-segment 57
/** FF-1 0.0.0.0.1 */
export function NavButtonsCollapsed({ toggle, back, forward }: { toggle: El; back: El; forward: El }) {
  return (
    <div style={{ boxSizing: 'border-box', display: 'flex', gap: '4px' }}>
      <svg {...toggle} width="16" height="16" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: '0' }}>
        <rect width="18" height="18" x="3" y="3" rx="2" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        <path d="M9 3v18" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
      <svg {...back} width="16" height="16" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: '0' }}>
        <path d="m12 19-7-7 7-7" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        <path d="M19 12H5" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
      <svg {...forward} width="16" height="16" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: '0' }}>
        <path d="M5 12h14" fill="none" stroke="var(--goat2-disabled-icon, #BDBDBD)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        <path d="m12 5 7 7-7 7" fill="none" stroke="var(--goat2-disabled-icon, #BDBDBD)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    </div>
  );
}

