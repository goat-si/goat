// @paper-parts board 1OXX-1
/* eslint-disable -- generated board slice, joined back into one parts text */
import type { ReactNode } from "react";
import type { El } from "../parts.tsx";

// @paper-parts-body
// @paper-parts-segment 94
/** 1OXX-1 0.0.1.0.1.0.0.0 */
export function QueueBanner({ count, rows, header }: { count: ReactNode; rows: ReactNode; header: El }) {
  return (
    <div style={{ boxSizing: 'border-box', marginBottom: '-17px', marginLeft: 'auto', marginRight: 'auto', width: 'calc(100% - 44px)' }}>
      <div style={{ boxSizing: 'border-box', isolation: 'isolate', padding: '4px', position: 'relative' }}>
        <div style={{ backdropFilter: 'blur(18px) saturate(114%)', backgroundColor: 'var(--goat2-queue-bg, #FFFFFFEB)', borderColor: 'var(--goat2-queue-border, #00000014)', borderStyle: 'solid', borderTopLeftRadius: 'max(0px, calc(var(--radius-composer) - 4px))', borderTopRightRadius: 'max(0px, calc(var(--radius-composer) - 4px))', borderWidth: '1px', bottom: '0px', boxShadow: '#0000000D 0px 1px 2px', boxSizing: 'border-box', left: '0px', maskImage: 'linear-gradient(to top, transparent 16px, rgb(0, 0, 0) 16px)', position: 'absolute', right: '0px', top: '0px' }} />
        <div {...header} style={{ alignItems: 'center', boxSizing: 'border-box', columnGap: '4px', display: 'grid', gridTemplateColumns: '24px minmax(0px, 1fr) auto', minHeight: '24px', position: 'relative' }}>
          <div style={{ boxSizing: 'border-box', display: 'flex', justifyContent: 'center' }}>
            <svg width="12" height="12" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ display: 'inline-block', flexShrink: 0 }}>
              <path d="M21 6L13 6" fill="none" stroke="var(--goat2-muted, rgb(93 93 93))" strokeWidth="1.75" strokeLinecap="round" />
              <path d="M21 10L13 10" fill="none" stroke="var(--goat2-muted, rgb(93 93 93))" strokeWidth="1.75" strokeLinecap="round" />
              <path d="M21 14L13 14" fill="none" stroke="var(--goat2-muted, rgb(93 93 93))" strokeWidth="1.75" strokeLinecap="round" />
              <path d="M21 18H13" fill="none" stroke="var(--goat2-muted, rgb(93 93 93))" strokeWidth="1.75" strokeLinecap="round" />
              <path d="M5.135 7.514L7.062 6V10" fill="none" stroke="var(--goat2-muted, rgb(93 93 93))" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
              <path d="M5.135 15.055C5.135 14.472 5.566 14 6.098 14C6.63 14 7.062 14.472 7.062 15.055C7.062 15.637 6.851 15.918 6.48 16.433L5.135 18H7.062" fill="none" stroke="var(--goat2-muted, rgb(93 93 93))" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
            </svg>
          </div>
          <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted, #5D5D5D)', display: 'inline-block', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12px', lineHeight: '16px' }}>
            Queued
          </div>
          <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', gap: '4px' }}>
            <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted, #5D5D5D)', display: 'inline-block', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12px', fontVariationSettings: '"wght" 500', fontWeight: 500, lineHeight: '16px', minWidth: '24px', textAlign: 'center' }}>
              {count}
            </div>
            <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'inline-flex', flexShrink: 0, height: '24px', justifyContent: 'center', width: '24px' }}>
              <svg width="14" height="14" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ display: 'inline-block', flexShrink: 0 }}>
                <path d="M19 9L12 15L5 9" fill="none" stroke="var(--goat2-muted, rgb(93 93 93))" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
              </svg>
            </div>
          </div>
        </div>
        {rows}
        <div style={{ boxSizing: 'border-box', height: '17px', position: 'relative' }} />
      </div>
    </div>
  );
}

// @paper-parts-segment 95
/** 1OXX-1 0.0.1.0.1.0.0.0.0.2 */
export function QueueRow({ text, grip, edit, steer, remove, steerLabel }: { text: ReactNode; grip: El; edit: El; steer: El; remove: El; steerLabel: ReactNode }) {
  return (
    <div style={{ boxSizing: 'border-box', display: 'grid', gap: '1px', position: 'relative' }}>
      <div style={{ alignItems: 'center', boxSizing: 'border-box', columnGap: '4px', display: 'grid', gridTemplateColumns: '24px minmax(0px, 1fr) auto', minHeight: '20px' }}>
        <div {...grip} style={{ alignItems: 'center', boxSizing: 'border-box', display: 'inline-flex', height: '24px', justifyContent: 'center', width: '24px' }}>
          <svg width="14" height="14" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ display: 'inline-block', flexShrink: 0 }}>
            <circle cx="15.512" cy="19" r=".75" fill="none" stroke="var(--goat2-muted, rgb(93 93 93))" strokeWidth="1.75" />
            <circle cx="15.512" cy="12" r=".75" fill="none" stroke="var(--goat2-muted, rgb(93 93 93))" strokeWidth="1.75" />
            <circle cx="15.496" cy="5" r=".75" fill="none" stroke="var(--goat2-muted, rgb(93 93 93))" strokeWidth="1.75" />
            <circle cx="8.504" cy="19" r=".75" fill="none" stroke="var(--goat2-muted, rgb(93 93 93))" strokeWidth="1.75" />
            <circle cx="8.504" cy="12" r=".75" fill="none" stroke="var(--goat2-muted, rgb(93 93 93))" strokeWidth="1.75" />
            <circle cx="8.488" cy="5" r=".75" fill="none" stroke="var(--goat2-muted, rgb(93 93 93))" strokeWidth="1.75" />
          </svg>
        </div>
        <div style={{ boxSizing: 'border-box', color: 'var(--goat2-ink-soft, #0D0D0DCC)', display: '-webkit-box', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12px', lineHeight: '16px', minWidth: '0px', overflow: 'hidden', textOverflow: 'ellipsis', WebkitBoxOrient: 'vertical', WebkitLineClamp: '1', whiteSpace: 'pre' }}>
          {text}
        </div>
        <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', gap: '4px' }}>
          <div {...edit} style={{ alignItems: 'center', boxSizing: 'border-box', display: 'inline-flex', flexShrink: 0, height: '24px', justifyContent: 'center', width: '24px' }}>
            <svg width="14" height="14" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ display: 'inline-block', flexShrink: 0 }}>
              <path d="M14.36 4.079L15.287 3.152C16.823 1.616 19.313 1.616 20.848 3.152C22.384 4.687 22.384 7.177 20.848 8.713L19.921 9.64M14.36 4.079C14.36 4.079 14.476 6.048 16.214 7.786C17.952 9.524 19.921 9.64 19.921 9.64M19.921 9.64L11.4 18.161C10.823 18.738 10.534 19.027 10.216 19.275C9.841 19.568 9.435 19.819 9.005 20.024C8.641 20.197 8.254 20.326 7.479 20.584L4.198 21.678L3.396 21.946C3.015 22.073 2.595 21.973 2.311 21.689C2.027 21.405 1.927 20.985 2.054 20.604L2.322 19.802L3.416 16.521C3.674 15.746 3.803 15.359 3.976 14.995C4.181 14.565 4.432 14.159 4.725 13.784C4.973 13.466 5.262 13.177 5.839 12.6L14.36 4.079M4.198 21.678L2.322 19.802" fill="none" stroke="var(--goat2-muted, rgb(93 93 93))" strokeWidth="1.75" strokeLinecap="round" />
            </svg>
          </div>
          <div {...steer} style={{ alignItems: 'center', boxSizing: 'border-box', display: 'inline-flex', gap: '6px', height: '24px', paddingInline: '7px' }}>
            <svg width="14" height="14" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ marginRight: '-2px', marginLeft: '-2px', display: 'inline-block', flexShrink: 0 }}>
              <path d="M14.5 17L19.5 12L14.5 7M19.5 12L9.5 12C7.833 12 4.5 13 4.5 17" fill="none" stroke="var(--goat2-muted, rgb(93 93 93))" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
            </svg>
            <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted, #5D5D5D)', display: 'inline-block', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12px', fontVariationSettings: '"wght" 500', fontWeight: 500, lineHeight: '16px', whiteSpace: 'pre' }}>
              {steerLabel}
            </div>
          </div>
          <div {...remove} style={{ alignItems: 'center', boxSizing: 'border-box', display: 'inline-flex', flexShrink: 0, height: '24px', justifyContent: 'center', width: '24px' }}>
            <svg width="14" height="14" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ display: 'inline-block', flexShrink: 0 }}>
              <path d="M19.007 5L5.007 19" fill="none" stroke="var(--goat2-muted, rgb(93 93 93))" strokeWidth="1.75" strokeLinecap="round" />
              <path d="M19 19L5 5" fill="none" stroke="var(--goat2-muted, rgb(93 93 93))" strokeWidth="1.75" strokeLinecap="round" />
            </svg>
          </div>
        </div>
      </div>
    </div>
  );
}

