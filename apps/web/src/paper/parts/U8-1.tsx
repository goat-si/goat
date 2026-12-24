// @paper-parts board U8-1
/* eslint-disable -- generated board slice, joined back into one parts text */
import type { El } from "../parts.tsx";

// @paper-parts-body
// @paper-parts-segment 56
/** U8-1 0.0.1.1.1.0.1.2 */
export function AsleepCard({ wake, other }: { wake: El; other: El }) {
  return (
    <div style={{ backgroundColor: 'var(--goat2-surface-subtle, #F7F7F7)', borderRadius: 'var(--radius-control)', boxSizing: 'border-box', display: 'flex', flexDirection: 'column', gap: '8px', padding: '12px' }}>
      <div style={{ boxSizing: 'border-box', color: 'var(--goat2-ink, #0D0D0D)', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '13px', lineHeight: '19px' }}>
        <span style={{ fontVariationSettings: '"wght" 500', fontWeight: 500 }}>Wicked is asleep.</span> <span style={{ color: 'var(--goat2-muted, #5D5D5D)' }}>New work waits until it wakes.</span>
      </div>
      <div style={{ boxSizing: 'border-box', display: 'flex', gap: '6px' }}>
        <div {...wake} style={{ alignItems: 'center', backgroundColor: 'var(--goat2-ink, #0D0D0D)', borderRadius: 'calc(var(--radius-control) - 2px)', boxSizing: 'border-box', display: 'flex', height: '28px', paddingInline: '10px' }}>
          <div style={{ boxSizing: 'border-box', color: 'var(--goat2-primary-ink, #FFFFFF)', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12.5px', lineHeight: '16px' }}>
            Wake Wicked
          </div>
        </div>
        <div {...other} style={{ alignItems: 'center', borderRadius: 'calc(var(--radius-control) - 2px)', boxShadow: 'var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset', boxSizing: 'border-box', display: 'flex', height: '28px', paddingInline: '10px' }}>
          <div style={{ boxSizing: 'border-box', color: 'var(--goat2-ink, #0D0D0D)', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12.5px', lineHeight: '16px' }}>
            Use cc-02
          </div>
        </div>
      </div>
    </div>
  );
}

