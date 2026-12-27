// @paper-parts board 1NEM-1
/* eslint-disable -- generated board slice, joined back into one parts text */
import type { ReactNode } from "react";
import type { El } from "../parts.tsx";

// @paper-parts-body
// @paper-parts-segment 62
/** 1NEM-1 0.0.3 */
export function ThreadTrafficLights() {
  return (
    <div style={{ boxSizing: 'border-box', display: 'flex', gap: '8px', left: '16px', position: 'absolute', top: '13px' }}>
      <div style={{ backgroundColor: '#FF5F57', borderColor: '#0000001F', borderRadius: '50%', borderStyle: 'solid', borderWidth: '0.5px', boxSizing: 'border-box', display: 'inline-block', flexShrink: 0, height: '12px', width: '12px' }} />
      <div style={{ backgroundColor: '#FEBC2E', borderColor: '#0000001F', borderRadius: '50%', borderStyle: 'solid', borderWidth: '0.5px', boxSizing: 'border-box', display: 'inline-block', flexShrink: 0, height: '12px', width: '12px' }} />
      <div style={{ backgroundColor: '#28C840', borderColor: '#0000001F', borderRadius: '50%', borderStyle: 'solid', borderWidth: '0.5px', boxSizing: 'border-box', display: 'inline-block', flexShrink: 0, height: '12px', width: '12px' }} />
    </div>
  );
}

// @paper-parts-segment 63
/** 1NEM-1 0.0.1.0 */
export function ThreadMain({ timeline, composer }: { timeline: ReactNode; composer: ReactNode }) {
  return (
    <div style={{ backgroundColor: 'var(--goat2-canvas, #FFFFFF)', boxSizing: 'border-box', display: 'flex', flexDirection: 'column', height: '100%', justifyContent: 'space-between', minHeight: '0px', overflow: 'clip', width: '100%' }}>
      <div style={{ boxSizing: 'border-box', paddingInline: '48px' }}>
        {timeline}
      </div>
      {composer}
    </div>
  );
}

// @paper-parts-segment 64
/** 1NEM-1 0.0.1.0.0.0 */
export function Timeline({ children, root }: { children: ReactNode; root: El }) {
  return (
    <div {...root} style={{ boxSizing: 'border-box', marginLeft: 'auto', marginRight: 'auto', maxWidth: '672px', width: '100%' }}>
      <div style={{ boxSizing: 'border-box', height: '16px' }} />
      {children}
      <div style={{ boxSizing: 'border-box', height: '16px' }} />
    </div>
  );
}

// @paper-parts-segment 65
/** 1NEM-1 0.0.1.0.0.0.1 */
export function TlUser({ text }: { text: ReactNode }) {
  return (
    <div style={{ boxSizing: 'border-box', paddingBottom: '16px' }}>
      <div style={{ alignItems: 'end', boxSizing: 'border-box', display: 'flex', flexDirection: 'column', gap: '4px' }}>
        <div style={{ backgroundColor: 'var(--goat2-surface-muted, #F3F3F3)', borderRadius: 'calc(var(--radius-bubble) - 2px)', boxSizing: 'border-box', maxWidth: '70%', paddingBlock: '10px', paddingInline: '16px' }}>
          <div style={{ boxSizing: 'border-box' }}>
            <div style={{ boxSizing: 'border-box', color: 'var(--goat2-ink, #0D0D0D)', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '14px', lineHeight: '22.75px', overflowWrap: 'anywhere' }}>
              {text}
            </div>
          </div>
        </div>
        <div style={{ boxSizing: 'border-box', flexShrink: 0, height: '24px', maxWidth: '70%', opacity: '0', width: '100%' }} />
      </div>
    </div>
  );
}

// @paper-parts-segment 66
/** 1NEM-1 0.0.1.0.0.0.2 */
export function TlFold({ label, root, open }: { label: ReactNode; root: El; open: boolean }) {
  return (
    <div style={{ boxSizing: 'border-box', paddingBottom: '6px' }}>
      <div style={{ borderBottomColor: 'var(--goat2-border-soft, #ECECEC99)', borderBottomStyle: 'solid', borderBottomWidth: '1px', boxSizing: 'border-box', paddingBottom: '8px', paddingRight: '2px', paddingTop: '4px' }}>
        <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', gap: '4px' }}>
          <div {...root} style={{ alignItems: 'center', borderRadius: 'var(--radius-mark)', boxSizing: 'border-box', display: 'flex', gap: '4px', paddingInline: '4px' }}>
            <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted-soft, #5D5D5DD9)', display: 'inline-block', fontFamily: '"SF Pro", system-ui, sans-serif', fontFeatureSettings: '"tnum"', fontSize: '12.5px', lineHeight: '20.3125px' }}>
              {label}
            </div>
            <svg width="14" height="14" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ display: 'inline-block', flexShrink: 0 }}>
              <path d="M19 9L12 15L5 9" fill="none" stroke="var(--goat2-muted-soft, rgb(93 93 93 / 85%))" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
            </svg>
          </div>
        </div>
      </div>
    </div>
  );
}

// @paper-parts-segment 67
/** 1NEM-1 0.0.1.0.0.0.3 */
export function TlRowExplored({ text }: { text: ReactNode }) {
  return (
    <div style={{ borderRadius: 'var(--radius-mark)', boxSizing: 'border-box', padding: '2px' }}>
      <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', gap: '6px', minHeight: '24px' }}>
        <div style={{ alignItems: 'baseline', boxSizing: 'border-box', display: 'flex', flexBasis: '0%', flexGrow: '1', gap: '1px', minWidth: '0px' }}>
          <div style={{ boxSizing: 'border-box', display: 'inline-block', flexShrink: '0', width: '24px' }}>
            <div style={{ boxSizing: 'border-box', display: 'inline-block', height: '24px', overflow: 'clip', verticalAlign: 'calc(0.5cap - 0.75rem)', width: '24px' }}>
              <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', height: '100%', justifyContent: 'center', width: '100%' }}>
                <svg width="11.5" height="11.5" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ display: 'inline-block', flexShrink: 0 }}>
                  <path d="M3.275 15.296C2.425 14.191 2 13.639 2 12C2 10.361 2.425 9.809 3.275 8.704C4.972 6.5 7.818 4 12 4C16.182 4 19.028 6.5 20.725 8.704C21.575 9.809 22 10.361 22 12C22 13.639 21.575 14.191 20.725 15.296C19.028 17.5 16.182 20 12 20C7.818 20 4.972 17.5 3.275 15.296Z" fill="none" stroke="var(--goat2-muted, rgb(93 93 93))" strokeWidth="1.75" strokeLinecap="round" />
                  <path d="M15 12C15 13.657 13.657 15 12 15C10.343 15 9 13.657 9 12C9 10.343 10.343 9 12 9C13.657 9 15 10.343 15 12Z" fill="none" stroke="var(--goat2-muted, rgb(93 93 93))" strokeWidth="1.75" strokeLinecap="round" />
                </svg>
              </div>
            </div>
          </div>
          <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted-soft, #5D5D5DD9)', display: '-webkit-box', flexBasis: '0%', flexGrow: '1', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12.5px', lineHeight: '20.3125px', minWidth: '0px', overflow: 'hidden', textOverflow: 'ellipsis', WebkitBoxOrient: 'vertical', WebkitLineClamp: '1', whiteSpace: 'pre' }}>
            {text}
          </div>
        </div>
      </div>
    </div>
  );
}

// @paper-parts-segment 68
/** 1NEM-1 0.0.1.0.0.0.4 */
export function TlRowEdited({ text, add, del }: { text: ReactNode; add: ReactNode; del: ReactNode }) {
  return (
    <div style={{ borderRadius: 'var(--radius-mark)', boxSizing: 'border-box', padding: '2px' }}>
      <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', gap: '6px', minHeight: '24px' }}>
        <div style={{ alignItems: 'baseline', boxSizing: 'border-box', display: 'flex', flexBasis: '0%', flexGrow: '1', gap: '1px', minWidth: '0px' }}>
          <div style={{ boxSizing: 'border-box', display: 'inline-block', flexShrink: '0', width: '24px' }}>
            <div style={{ boxSizing: 'border-box', display: 'inline-block', height: '24px', overflow: 'clip', verticalAlign: 'calc(0.5cap - 0.75rem)', width: '24px' }}>
              <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', height: '100%', justifyContent: 'center', width: '100%' }}>
                <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexShrink: 0, height: '16px', justifyContent: 'center', width: '16px' }}>
                  <svg width="11.5" height="11.5" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ display: 'inline-block', flexShrink: 0 }}>
                    <path d="M3 10C3 6.229 3 4.343 4.172 3.172C5.343 2 7.229 2 11 2H13C16.771 2 18.657 2 19.828 3.172C21 4.343 21 6.229 21 10V14C21 17.771 21 19.657 19.828 20.828C18.657 22 16.771 22 13 22H11C7.229 22 5.343 22 4.172 20.828C3 19.657 3 17.771 3 14V10Z" fill="none" stroke="var(--goat2-muted, rgb(93 93 93))" strokeWidth="1.75" strokeLinecap="round" />
                    <path d="M8 12H16" fill="none" stroke="var(--goat2-muted, rgb(93 93 93))" strokeWidth="1.75" strokeLinecap="round" />
                    <path d="M8 8H16" fill="none" stroke="var(--goat2-muted, rgb(93 93 93))" strokeWidth="1.75" strokeLinecap="round" />
                    <path d="M8 16H13" fill="none" stroke="var(--goat2-muted, rgb(93 93 93))" strokeWidth="1.75" strokeLinecap="round" />
                  </svg>
                </div>
              </div>
            </div>
          </div>
          <div style={{ boxSizing: 'border-box', flexBasis: '0%', flexGrow: '1', minWidth: '0px', overflow: 'clip', whiteSpace: 'nowrap' }}>
            <div style={{ alignItems: 'baseline', boxSizing: 'border-box', display: 'flex', gap: '6px' }}>
              <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted-soft, #5D5D5DD9)', display: '-webkit-box', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12.5px', lineHeight: '20.3125px', minWidth: '0px', overflow: 'hidden', textOverflow: 'ellipsis', WebkitBoxOrient: 'vertical', WebkitLineClamp: '1', whiteSpace: 'pre' }}>
                {text}
              </div>
              <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'inline-flex', flexShrink: '0', gap: '4px' }}>
                <div style={{ boxSizing: 'border-box', color: '#007A55', display: 'inline-block', fontFamily: '"Geist Mono", system-ui, sans-serif', fontSize: '12px', lineHeight: '20.3125px', whiteSpace: 'pre' }}>
                  {add}
                </div>
                <div style={{ boxSizing: 'border-box', color: '#C10007', display: 'inline-block', fontFamily: '"Geist Mono", system-ui, sans-serif', fontSize: '12px', lineHeight: '20.3125px', whiteSpace: 'pre' }}>
                  {del}
                </div>
              </div>
            </div>
          </div>
        </div>
        <div style={{ boxSizing: 'border-box', display: 'flex', flexShrink: '0', height: '16px', width: '16px' }} />
      </div>
    </div>
  );
}

// @paper-parts-segment 69
/** 1NEM-1 0.0.1.0.0.0.5 */
export function TlRowRan({ text }: { text: ReactNode }) {
  return (
    <div style={{ borderRadius: 'var(--radius-mark)', boxSizing: 'border-box', padding: '2px' }}>
      <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', gap: '6px', minHeight: '24px' }}>
        <div style={{ alignItems: 'baseline', boxSizing: 'border-box', display: 'flex', flexBasis: '0%', flexGrow: '1', gap: '1px', minWidth: '0px' }}>
          <div style={{ boxSizing: 'border-box', display: 'inline-block', flexShrink: '0', width: '24px' }}>
            <div style={{ boxSizing: 'border-box', display: 'inline-block', height: '24px', overflow: 'clip', verticalAlign: 'calc(0.5cap - 0.75rem)', width: '24px' }}>
              <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', height: '100%', justifyContent: 'center', width: '100%' }}>
                <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexShrink: 0, height: '16px', justifyContent: 'center', width: '16px' }}>
                  <svg width="11.5" height="11.5" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ display: 'inline-block', flexShrink: 0 }}>
                    <path d="M8 8H16V16H8V8Z" fill="none" stroke="var(--goat2-muted, rgb(93 93 93))" strokeWidth="1.75" strokeLinecap="round" />
                    <path d="M16 16.001L19 16C20.657 16 22 17.343 22 19C22.001 20.657 20.658 22 19.001 22C17.344 22.001 16.001 20.658 16 19.001L16 16.001Z" fill="none" stroke="var(--goat2-muted, rgb(93 93 93))" strokeWidth="1.75" strokeLinecap="round" />
                    <path d="M8.001 16.001L5.001 16C3.344 16 2.001 17.343 2 19C2 20.657 3.343 22 5 22C6.657 22.001 8 20.658 8 19.001L8.001 16.001Z" fill="none" stroke="var(--goat2-muted, rgb(93 93 93))" strokeWidth="1.75" strokeLinecap="round" />
                    <path d="M16 8L19 8C20.657 8.001 22 6.658 22 5.001C22.001 3.344 20.658 2.001 19.001 2C17.344 2 16.001 3.343 16 5L16 8Z" fill="none" stroke="var(--goat2-muted, rgb(93 93 93))" strokeWidth="1.75" strokeLinecap="round" />
                    <path d="M8.001 8L5.001 8C3.344 8.001 2.001 6.658 2 5.001C2 3.344 3.343 2.001 5 2C6.657 2 8 3.343 8 5L8.001 8Z" fill="none" stroke="var(--goat2-muted, rgb(93 93 93))" strokeWidth="1.75" strokeLinecap="round" />
                  </svg>
                </div>
              </div>
            </div>
          </div>
          <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted-soft, #5D5D5DD9)', display: '-webkit-box', flexBasis: '0%', flexGrow: '1', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12.5px', lineHeight: '20.3125px', minWidth: '0px', overflow: 'hidden', textOverflow: 'ellipsis', WebkitBoxOrient: 'vertical', WebkitLineClamp: '1', whiteSpace: 'pre' }}>
            {text}
          </div>
        </div>
        <div style={{ boxSizing: 'border-box', display: 'flex', flexShrink: '0', height: '16px', width: '16px' }} />
      </div>
    </div>
  );
}

// @paper-parts-segment 70
/** 1NEM-1 0.0.1.0.0.0.6 */
export function TlRowFailed({ text }: { text: ReactNode }) {
  return (
    <div style={{ boxSizing: 'border-box', paddingBottom: '8px' }}>
      <div style={{ borderRadius: 'var(--radius-mark)', boxSizing: 'border-box', padding: '2px' }}>
        <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', gap: '6px', minHeight: '24px' }}>
          <div style={{ alignItems: 'baseline', boxSizing: 'border-box', display: 'flex', flexBasis: '0%', flexGrow: '1', gap: '1px', minWidth: '0px' }}>
            <div style={{ boxSizing: 'border-box', display: 'inline-block', flexShrink: '0', width: '24px' }}>
              <div style={{ boxSizing: 'border-box', display: 'inline-block', height: '24px', overflow: 'clip', verticalAlign: 'calc(0.5cap - 0.75rem)', width: '24px' }}>
                <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', height: '100%', justifyContent: 'center', width: '100%' }}>
                  <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexShrink: 0, height: '16px', justifyContent: 'center', width: '16px' }}>
                    <svg width="11.5" height="11.5" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ display: 'inline-block', flexShrink: 0 }}>
                      <path d="M8 8H16V16H8V8Z" fill="none" stroke="rgb(251 44 54 / 40%)" strokeWidth="1.75" strokeLinecap="round" />
                      <path d="M16 16.001L19 16C20.657 16 22 17.343 22 19C22.001 20.657 20.658 22 19.001 22C17.344 22.001 16.001 20.658 16 19.001L16 16.001Z" fill="none" stroke="rgb(251 44 54 / 40%)" strokeWidth="1.75" strokeLinecap="round" />
                      <path d="M8.001 16.001L5.001 16C3.344 16 2.001 17.343 2 19C2 20.657 3.343 22 5 22C6.657 22.001 8 20.658 8 19.001L8.001 16.001Z" fill="none" stroke="rgb(251 44 54 / 40%)" strokeWidth="1.75" strokeLinecap="round" />
                      <path d="M16 8L19 8C20.657 8.001 22 6.658 22 5.001C22.001 3.344 20.658 2.001 19.001 2C17.344 2 16.001 3.343 16 5L16 8Z" fill="none" stroke="rgb(251 44 54 / 40%)" strokeWidth="1.75" strokeLinecap="round" />
                      <path d="M8.001 8L5.001 8C3.344 8.001 2.001 6.658 2 5.001C2 3.344 3.343 2.001 5 2C6.657 2 8 3.343 8 5L8.001 8Z" fill="none" stroke="rgb(251 44 54 / 40%)" strokeWidth="1.75" strokeLinecap="round" />
                    </svg>
                  </div>
                </div>
              </div>
            </div>
            <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted-soft, #5D5D5DD9)', display: '-webkit-box', flexBasis: '0%', flexGrow: '1', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12.5px', lineHeight: '20.3125px', minWidth: '0px', overflow: 'hidden', textOverflow: 'ellipsis', WebkitBoxOrient: 'vertical', WebkitLineClamp: '1', whiteSpace: 'pre' }}>
              {text}
            </div>
          </div>
          <div style={{ boxSizing: 'border-box', display: 'flex', flexShrink: '0', height: '16px', width: '16px' }} />
        </div>
      </div>
    </div>
  );
}

// @paper-parts-segment 71
/** 1NEM-1 0.0.1.0.0.0.7 */
export function TlAnswer({ text }: { text: ReactNode }) {
  return (
    <div style={{ boxSizing: 'border-box', paddingBottom: '8px' }}>
      <div style={{ boxSizing: 'border-box', paddingBlock: '2px', paddingInline: '4px' }}>
        <div style={{ boxSizing: 'border-box' }}>
          <div style={{ boxSizing: 'border-box', color: 'var(--goat2-ink-body, #0D0D0DEB)', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '14px', lineHeight: '22.75px', overflowWrap: 'anywhere' }}>
            {text}
          </div>
        </div>
      </div>
    </div>
  );
}

// @paper-parts-segment 72
/** 1NEM-1 0.0.1.0.0.0.8 */
export function TlWorking({ label }: { label: ReactNode }) {
  return (
    <div style={{ boxSizing: 'border-box', paddingBottom: '6px' }}>
      <div style={{ borderBottomColor: 'var(--goat2-border-soft, #ECECEC99)', borderBottomStyle: 'solid', borderBottomWidth: '1px', boxSizing: 'border-box', paddingBottom: '8px', paddingTop: '4px' }}>
        <div style={{ alignItems: 'baseline', boxSizing: 'border-box', display: 'flex', gap: '8px', height: '24px', paddingInline: '4px' }}>
          <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted-soft, #5D5D5DD9)', display: 'inline-block', fontFamily: '"SF Pro", system-ui, sans-serif', fontFeatureSettings: '"tnum"', fontSize: '12.5px', lineHeight: '20.3125px', whiteSpace: 'pre' }}>
            {label}
          </div>
        </div>
      </div>
    </div>
  );
}

// @paper-parts-segment 73
/** 1NEM-1 0.0.1.0.0.0.9 */
export function TlRowRunning({ text }: { text: ReactNode }) {
  return (
    <div style={{ boxSizing: 'border-box', paddingBottom: '8px' }}>
      <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', minHeight: '24px' }}>
        <div style={{ borderRadius: 'var(--radius-mark)', boxSizing: 'border-box', maxWidth: '100%', minHeight: '24px', minWidth: '0px', overflow: 'clip', width: 'fit-content' }}>
          <div style={{ boxSizing: 'border-box', padding: '2px' }}>
            <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', gap: '6px', minHeight: '24px' }}>
              <div style={{ alignItems: 'baseline', boxSizing: 'border-box', display: 'flex', flexBasis: '0%', flexGrow: '1', gap: '1px', minWidth: '0px' }}>
                <div style={{ boxSizing: 'border-box', display: 'inline-block', flexShrink: '0', width: '24px' }}>
                  <div style={{ boxSizing: 'border-box', display: 'inline-block', height: '24px', overflow: 'clip', verticalAlign: 'calc(0.5cap - 0.75rem)', width: '24px' }}>
                    <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', height: '100%', justifyContent: 'center', width: '100%' }}>
                      <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexShrink: 0, height: '16px', justifyContent: 'center', width: '16px' }}>
                        <svg width="11.5" height="11.5" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ display: 'inline-block', flexShrink: 0 }}>
                          <path d="M8 8H16V16H8V8Z" fill="none" stroke="var(--goat2-muted, rgb(93 93 93))" strokeWidth="1.75" strokeLinecap="round" />
                          <path d="M16 16.001L19 16C20.657 16 22 17.343 22 19C22.001 20.657 20.658 22 19.001 22C17.344 22.001 16.001 20.658 16 19.001L16 16.001Z" fill="none" stroke="var(--goat2-muted, rgb(93 93 93))" strokeWidth="1.75" strokeLinecap="round" />
                          <path d="M8.001 16.001L5.001 16C3.344 16 2.001 17.343 2 19C2 20.657 3.343 22 5 22C6.657 22.001 8 20.658 8 19.001L8.001 16.001Z" fill="none" stroke="var(--goat2-muted, rgb(93 93 93))" strokeWidth="1.75" strokeLinecap="round" />
                          <path d="M16 8L19 8C20.657 8.001 22 6.658 22 5.001C22.001 3.344 20.658 2.001 19.001 2C17.344 2 16.001 3.343 16 5L16 8Z" fill="none" stroke="var(--goat2-muted, rgb(93 93 93))" strokeWidth="1.75" strokeLinecap="round" />
                          <path d="M8.001 8L5.001 8C3.344 8.001 2.001 6.658 2 5.001C2 3.344 3.343 2.001 5 2C6.657 2 8 3.343 8 5L8.001 8Z" fill="none" stroke="var(--goat2-muted, rgb(93 93 93))" strokeWidth="1.75" strokeLinecap="round" />
                        </svg>
                      </div>
                    </div>
                  </div>
                </div>
                <div style={{ boxSizing: 'border-box', flexBasis: '0%', flexGrow: '1', minWidth: '0px', overflow: 'clip', whiteSpace: 'nowrap' }}>
                  <div style={{ backgroundClip: 'text', backgroundColor: 'var(--goat2-muted, #5D5D5D)', backgroundImage: 'linear-gradient(in oklab 90deg, transparent 0%, var(--goat2-ink, #0D0D0D) 50%, transparent 100%)', boxSizing: 'border-box', color: 'transparent', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12.5px', lineHeight: '20.3125px', whiteSpace: 'pre' }}>
                    {text}
                  </div>
                </div>
              </div>
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}

// @paper-parts-segment 74
/** 1NEM-1 0.0.1.0.1.0.0.0.1.1.3 */
export function ThreadModelChip({ icon, label, button }: { icon: ReactNode; label: ReactNode; button: El }) {
  return (
    <div {...button} style={{ alignItems: 'center', borderRadius: 'calc(var(--radius-control) - 2px)', boxSizing: 'border-box', display: 'inline-flex', gap: '6px', height: '28px', minWidth: '52px', paddingInline: '5px' }}>
      {icon}
      <div style={{ boxSizing: 'border-box', color: 'var(--goat2-ink-soft, #0D0D0DCC)', display: 'inline-block', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '11.2px', fontVariationSettings: '"wght" 500', fontWeight: 500, lineHeight: '14px', whiteSpace: 'pre' }}>
        {label}
      </div>
    </div>
  );
}

// @paper-parts-segment 75
/** 1NEM-1 0.0.1.0.1.0.0.0.1.2 */
export function ComposerStop({ button }: { button: El }) {
  return (
    <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', gap: '8px', marginLeft: '4px' }}>
      <div {...button} style={{ alignItems: 'center', backgroundColor: '#CD222A', borderRadius: 'calc(infinity * 1px)', boxShadow: '#FFFFFF29 0px 1px 0px inset, #FB2C363D 0px 1px 2px', boxSizing: 'border-box', display: 'flex', flexShrink: 0, height: '28px', justifyContent: 'center', width: '28px' }}>
        <svg width="14" height="14" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ display: 'inline-block', flexShrink: 0 }}>
          <path d="M2 12C2 7.286 2 4.929 3.464 3.464C4.929 2 7.286 2 12 2C16.714 2 19.071 2 20.535 3.464C22 4.929 22 7.286 22 12C22 16.714 22 19.071 20.535 20.535C19.071 22 16.714 22 12 22C7.286 22 4.929 22 3.464 20.535C2 19.071 2 16.714 2 12Z" fill="rgb(255 255 255)" stroke="rgb(255 255 255)" strokeWidth="1.75" strokeLinecap="round" />
        </svg>
      </div>
    </div>
  );
}

// @paper-parts-segment 76
/** 1NEM-1 0.0.2.0 */
export function ThreadHeader({ icon, project, title }: { icon: ReactNode; project: ReactNode; title: ReactNode }) {
  return (
    <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexBasis: '0%', flexGrow: '1', gap: '12px', minWidth: '0px', paddingRight: '96px' }}>
      <div style={{ boxSizing: 'border-box', flexBasis: '0%', flexGrow: '1', minWidth: '0px', overflow: 'clip' }}>
        <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', gap: '12px', listStyleImage: 'initial', listStylePosition: 'initial' }}>
          <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexShrink: '0', maxWidth: '50%' }}>
            <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'inline-flex', gap: '6px' }}>
              {icon}
              <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted, #5D5D5D)', display: 'inline-block', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '14px', fontVariationSettings: '"wght" 500', fontWeight: 500, lineHeight: '18px' }}>
                {project}
              </div>
            </div>
          </div>
          <div style={{ alignContent: 'center', boxSizing: 'border-box', color: 'var(--goat2-muted, #5D5D5D)', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '14px', lineHeight: '18px' }}>
            /
          </div>
          <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexBasis: '0%', flexGrow: '1', minWidth: '40px' }}>
            <div style={{ boxSizing: 'border-box', color: 'var(--goat2-ink, #0D0D0D)', display: '-webkit-box', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '14px', fontVariationSettings: '"wght" 500', fontWeight: 500, lineHeight: '18px', overflow: 'hidden', textOverflow: 'ellipsis', WebkitBoxOrient: 'vertical', WebkitLineClamp: '1', whiteSpace: 'pre' }}>
              {title}
            </div>
            <div style={{ boxSizing: 'border-box', display: 'inline-block', marginLeft: '4px', opacity: '0' }}>
              <svg xmlns="http://www.w3.org/2000/svg" width="14" height="14" viewBox="0 0 24 24">
                <path d="M19 9L12 15L5 9" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
              </svg>
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}

// @paper-parts-segment 77
/** 1NEM-1 0.0.4.1 */
export function ThreadSidebarCol({ top, search, list }: { top: ReactNode; search: ReactNode; list: ReactNode }) {
  return (
    <div data-slot="sidebar-inner" style={{ boxSizing: 'border-box', display: 'flex', flexDirection: 'column', height: '100%', minWidth: 0, position: 'relative' }}>
      {top}
      {search}
      {list}
    </div>
  );
}

// @paper-parts-segment 78
/** 1NEM-1 0.0.4.1.2.0 */
export function ThreadList({ children }: { children: ReactNode }) {
  return (
    <div style={{ boxSizing: 'border-box', display: 'flex', flexBasis: '0%', flexDirection: 'column', flexGrow: '1', gap: '1px', paddingInline: '8px' }}>
      {children}
    </div>
  );
}

// @paper-parts-segment 79
/** 1NEM-1 0.0.4.1.2.0.0 */
export function TlsSection({ label }: { label: ReactNode }) {
  return (
    <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexShrink: 0, height: '32px', justifyContent: 'space-between', listStyleImage: 'initial', listStylePosition: 'initial', marginLeft: '2px', marginRight: '2px', paddingInline: '8px' }}>
      <div style={{ boxSizing: 'border-box', color: 'var(--goat2-ink, #0D0D0D)', display: 'inline-block', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12px', fontVariationSettings: '"wght" 500', fontWeight: 500, lineHeight: '16px' }}>
        {label}
      </div>
    </div>
  );
}

// @paper-parts-segment 80
/** 1NEM-1 0.0.4.1.2.0.3 */
export function TlsSectionThreads({ label }: { label: ReactNode }) {
  return (
    <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexShrink: 0, height: '32px', justifyContent: 'space-between', listStyleImage: 'initial', listStylePosition: 'initial', marginLeft: '2px', marginRight: '2px', marginTop: '16px', paddingInline: '8px' }}>
      <div style={{ boxSizing: 'border-box', color: 'var(--goat2-ink, #0D0D0D)', display: 'inline-block', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12px', fontVariationSettings: '"wght" 500', fontWeight: 500, lineHeight: '16px' }}>
        {label}
      </div>
    </div>
  );
}

// @paper-parts-segment 81
/** 1NEM-1 0.0.4.1.2.0.6 */
export function TlsRow({ icon, title, status, project, right, root }: { icon: ReactNode; title: ReactNode; status: ReactNode; project: ReactNode; right: ReactNode; root: El }) {
  return (
    <div style={{ boxSizing: 'border-box', listStyleImage: 'initial', listStylePosition: 'initial', paddingBlock: '2px' }}>
      <div {...root} style={{ borderRadius: 'var(--radius-mark)', boxSizing: 'border-box', overflow: 'clip' }}>
        <div style={{ boxSizing: 'border-box', height: '54px', paddingBlock: '8px', paddingInline: '10px' }}>
          <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', gap: '6px', height: '20px' }}>
            {icon}
            <div style={{ boxSizing: 'border-box', color: 'var(--goat2-ink, #0D0D0D)', display: '-webkit-box', flexBasis: '0%', flexGrow: '1', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '14px', fontVariationSettings: '"wght" 500', fontWeight: 500, lineHeight: '20px', minWidth: '0px', overflow: 'hidden', textOverflow: 'ellipsis', WebkitBoxOrient: 'vertical', WebkitLineClamp: '1', whiteSpace: 'pre' }}>
              {title}
            </div>
            {status}
          </div>
          <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', gap: '6px', height: '16px', marginTop: '2px' }}>
            <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted, #5D5D5D)', display: '-webkit-box', flexBasis: '0%', flexGrow: '1', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12px', lineHeight: '16px', minWidth: '0px', overflow: 'hidden', textOverflow: 'ellipsis', WebkitBoxOrient: 'vertical', WebkitLineClamp: '1', whiteSpace: 'pre' }}>
              {project}
            </div>
            {right}
          </div>
        </div>
      </div>
    </div>
  );
}

// @paper-parts-segment 82
/** 1NEM-1 0.0.4.1.2.0.4 */
export function TlsRowSelected({ icon, title, status, project, right, root }: { icon: ReactNode; title: ReactNode; status: ReactNode; project: ReactNode; right: ReactNode; root: El }) {
  return (
    <div style={{ boxSizing: 'border-box', listStyleImage: 'initial', listStylePosition: 'initial', paddingBlock: '2px' }}>
      <div {...root} style={{ backgroundColor: 'var(--goat2-selected-strong, #E8E8E8)', borderRadius: 'var(--radius-mark)', boxSizing: 'border-box', overflow: 'clip' }}>
        <div style={{ boxSizing: 'border-box', height: '54px', paddingBlock: '8px', paddingInline: '10px' }}>
          <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', gap: '6px', height: '20px' }}>
            {icon}
            <div style={{ boxSizing: 'border-box', color: 'var(--goat2-ink, #0D0D0D)', display: '-webkit-box', flexBasis: '0%', flexGrow: '1', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '14px', fontVariationSettings: '"wght" 500', fontWeight: 500, lineHeight: '20px', minWidth: '0px', overflow: 'hidden', textOverflow: 'ellipsis', WebkitBoxOrient: 'vertical', WebkitLineClamp: '1', whiteSpace: 'pre' }}>
              {title}
            </div>
            {status}
          </div>
          <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', gap: '6px', height: '16px', marginTop: '2px' }}>
            <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted, #5D5D5D)', display: '-webkit-box', flexBasis: '0%', flexGrow: '1', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12px', lineHeight: '16px', minWidth: '0px', overflow: 'hidden', textOverflow: 'ellipsis', WebkitBoxOrient: 'vertical', WebkitLineClamp: '1', whiteSpace: 'pre' }}>
              {project}
            </div>
            {right}
          </div>
        </div>
      </div>
    </div>
  );
}

// @paper-parts-segment 83
/** 1NEM-1 0.0.4.1.2.0.1.0.0.0.2 */
export function TlsApproval({ label }: { label: ReactNode }) {
  return (
    <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', gap: '6px', height: '20px', marginLeft: 'auto' }}>
      <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'inline-flex', gap: '4px' }}>
        <svg xmlns="http://www.w3.org/2000/svg" width="14" height="14" viewBox="0 0 24 24" style={{ flexShrink: '0' }}>
          <path d="M3 10.417C3 7.219 3 5.62 3.378 5.082C3.755 4.545 5.258 4.03 8.265 3.001L8.838 2.805C10.405 2.268 11.189 2 12 2C12.811 2 13.595 2.268 15.162 2.805L15.735 3.001C18.742 4.03 20.245 4.545 20.622 5.082C21 5.62 21 7.219 21 10.417C21 10.9 21 11.423 21 11.991C21 17.629 16.761 20.366 14.101 21.527C13.38 21.842 13.019 22 12 22C10.981 22 10.62 21.842 9.899 21.527C7.239 20.366 3 17.629 3 11.991C3 11.423 3 10.9 3 10.417Z" fill="none" stroke="#BB4D00" strokeWidth="1.75" strokeLinecap="round" />
          <path d="M11.5 16H12.5C13.052 16 13.5 15.552 13.5 15V13.599C14.397 13.08 15 12.11 15 11C15 9.343 13.657 8 12 8C10.343 8 9 9.343 9 11C9 12.11 9.603 13.08 10.5 13.599V15C10.5 15.552 10.948 16 11.5 16Z" fill="none" stroke="#BB4D00" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
        <div style={{ boxSizing: 'border-box', color: 'var(--signal-needs)', display: 'inline-block', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12px', fontVariationSettings: '"wght" 500', fontWeight: 500, lineHeight: '16px' }}>
          {label}
        </div>
      </div>
    </div>
  );
}

// @paper-parts-segment 84
/** 1NEM-1 0.0.4.1.2.0.2.0.0.0.2 */
export function TlsInput({ label }: { label: ReactNode }) {
  return (
    <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', gap: '6px', height: '20px', marginLeft: 'auto' }}>
      <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'inline-flex', gap: '4px' }}>
        <svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24" style={{ flexShrink: '0' }}>
          <path d="M12 22C17.523 22 22 17.523 22 12C22 6.477 17.523 2 12 2C6.477 2 2 6.477 2 12C2 13.6 2.376 15.112 3.043 16.453C3.221 16.809 3.28 17.216 3.177 17.601L2.582 19.827C2.323 20.793 3.207 21.677 4.173 21.419L6.399 20.823C6.784 20.72 7.191 20.779 7.548 20.956C8.888 21.624 10.4 22 12 22Z" fill="none" stroke="var(--signal-needs)" strokeWidth="1.75" strokeLinecap="round" />
          <path d="M10.125 9.375C10.125 8.339 10.964 7.5 12 7.5C13.036 7.5 13.875 8.339 13.875 9.375C13.875 10.062 13.505 10.664 12.953 10.99C12.478 11.271 12 11.698 12 12.25V13.5" fill="none" stroke="var(--signal-needs)" strokeWidth="1.75" strokeLinecap="round" />
          <path d="M12 16.5H12" fill="none" stroke="var(--signal-needs)" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
        <div style={{ boxSizing: 'border-box', color: 'var(--signal-needs)', display: 'inline-block', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12px', fontVariationSettings: '"wght" 500', fontWeight: 500, lineHeight: '16px' }}>
          {label}
        </div>
      </div>
    </div>
  );
}

// @paper-parts-segment 85
/** 1NEM-1 0.0.4.1.2.0.4.0.0.0.2 */
export function TlsDot() {
  return (
    <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', gap: '6px', height: '20px', marginLeft: 'auto' }}>
      <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'inline-flex', gap: '4px' }}>
        <div style={{ backgroundColor: 'var(--signal-unread)', borderRadius: 'calc(infinity * 1px)', boxSizing: 'border-box', display: 'inline-block', flexShrink: 0, height: '8px', width: '8px' }} />
      </div>
    </div>
  );
}

// @paper-parts-segment 86
/** 1NEM-1 0.0.4.1.2.0.5.0.0.0.2 */
export function TlsFailed() {
  return (
    <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', gap: '6px', height: '20px', marginLeft: 'auto' }}>
      <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'inline-flex', gap: '4px' }}>
        <svg xmlns="http://www.w3.org/2000/svg" width="14" height="14" viewBox="0 0 24 24" style={{ flexShrink: '0' }}>
          <circle cx="12" cy="12" r="10" fill="none" stroke="#C10007" strokeWidth="1.75" strokeLinecap="round" />
          <path d="M12 7V13" fill="none" stroke="#C10007" strokeWidth="1.75" strokeLinecap="round" />
          <path d="M12 16H12" fill="none" stroke="#C10007" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      </div>
    </div>
  );
}

// @paper-parts-segment 87
/** 1NEM-1 0.0.4.1.2.0.4.0.0.1.1 */
export function TlsPr({ num }: { num: ReactNode }) {
  return (
    <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'inline-flex', gap: '6px', marginLeft: 'auto', maxWidth: '48%' }}>
      <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'inline-flex', gap: '2px' }}>
        <svg width="12" height="12" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ display: 'inline-block', flexShrink: 0 }}>
          <circle cx="6" cy="6" r="2.5" fill="none" stroke="#2B6D58" strokeWidth="1.75" strokeLinecap="round" />
          <circle cx="6" cy="18" r="2.5" fill="none" stroke="#2B6D58" strokeWidth="1.75" strokeLinecap="round" />
          <circle cx="18" cy="18" r="2.5" fill="none" stroke="#2B6D58" strokeWidth="1.75" strokeLinecap="round" />
          <path d="M6 8.5v7M18 15.5V9a3 3 0 0 0-3-3h-4" fill="none" stroke="#2B6D58" strokeWidth="1.75" strokeLinecap="round" />
        </svg>
        <div style={{ boxSizing: 'border-box', color: '#2B6D58', display: 'inline-block', fontFamily: '"SF Pro", system-ui, sans-serif', fontFeatureSettings: '"tnum"', fontSize: '12px', lineHeight: '16px' }}>
          {num}
        </div>
      </div>
    </div>
  );
}

// @paper-parts-segment 88
/** 1NEM-1 0.0.4.1.2.0.1.0.0.1.1 */
export function TlsMachine({ name }: { name: ReactNode }) {
  return (
    <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'inline-flex', gap: '6px', marginLeft: 'auto', maxWidth: '48%' }}>
      <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted, #5D5D5D)', display: 'inline-block', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12px', lineHeight: '16px' }}>
        {name}
      </div>
    </div>
  );
}

// @paper-parts-segment 89
/** 1NEM-1 0.0.4.1.2.0.8 */
export function TlsWorkingHeader({ count, root }: { count: ReactNode; root: El }) {
  return (
    <div {...root} style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexShrink: 0, gap: '6px', height: '32px', listStyleImage: 'initial', listStylePosition: 'initial', marginLeft: '2px', marginRight: '2px', paddingInline: '8px' }}>
      <svg xmlns="http://www.w3.org/2000/svg" width="12" height="12" viewBox="0 0 24 24" style={{ flexShrink: '0' }}>
        <path d="M19 9L12 15L5 9" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
      <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted, #5D5D5D)', display: 'inline-block', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12px', fontVariationSettings: '"wght" 500', fontWeight: 500, lineHeight: '16px' }}>
        Working
      </div>
      <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted, #5D5D5D)', display: 'inline-block', fontFamily: '"SF Pro", system-ui, sans-serif', fontFeatureSettings: '"tnum"', fontSize: '12px', lineHeight: '16px' }}>
        {count}
      </div>
    </div>
  );
}

// @paper-parts-segment 90
/** 1NEM-1 0.0.4.1.2.0.9 */
export function TlsWorkingRow({ avatar, title, time, root }: { avatar: ReactNode; title: ReactNode; time: ReactNode; root: El }) {
  return (
    <div style={{ boxSizing: 'border-box', listStyleImage: 'initial', listStylePosition: 'initial' }}>
      <div {...root} style={{ alignItems: 'center', borderRadius: 'var(--radius-mark)', boxSizing: 'border-box', display: 'flex', gap: '10px', height: '36px', opacity: '0.7', paddingInline: '10px' }}>
        <div style={{ boxSizing: 'border-box', display: 'flex', filter: 'grayscale(100%)', opacity: '0.4' }}>
          {avatar}
        </div>
        <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted, #5D5D5D)', display: '-webkit-box', flexBasis: '0%', flexGrow: '1', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '14px', lineHeight: '20px', minWidth: '0px', overflow: 'hidden', textOverflow: 'ellipsis', WebkitBoxOrient: 'vertical', WebkitLineClamp: '1', whiteSpace: 'pre' }}>
          {title}
        </div>
        <div style={{ alignContent: 'center', boxSizing: 'border-box', color: 'var(--goat2-muted, #5D5D5D)', fontFamily: '"SF Pro", system-ui, sans-serif', fontFeatureSettings: '"tnum"', fontSize: '12px', height: '24px', lineHeight: '16px', marginLeft: 'auto', minWidth: '32px', textAlign: 'right' }}>
          {time}
        </div>
      </div>
    </div>
  );
}

// @paper-parts-segment 91
/** 1NEM-1 0.0.4.1.2.0.7 */
export function TlsSpacer() {
  return (
    <div style={{ boxSizing: 'border-box', flexBasis: '0%', flexGrow: '1', listStyleImage: 'initial', listStylePosition: 'initial' }} />
  );
}

