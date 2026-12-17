// @paper-parts board 2R-1
/* eslint-disable -- generated board slice, joined back into one parts text */
import type { ReactNode } from "react";
import type { El } from "../parts.tsx";

// @paper-parts-body
// @paper-parts-segment 0
/** 2R-1 0 */
export function Frame({ top, rail, sidebar, main }: { top: ReactNode; rail: ReactNode; sidebar: ReactNode; main: ReactNode }) {
  return (
    <div data-frame="" style={{ backgroundColor: 'var(--surface-shell)', boxSizing: 'border-box', display: 'flex', flexDirection: 'column', fontSize: '12px', fontSynthesis: 'none', lineHeight: '16px', MozOsxFontSmoothing: 'grayscale', overflow: 'clip', overflowWrap: 'anywhere', WebkitFontSmoothing: 'antialiased' }}>
      <div style={{ backgroundColor: 'var(--surface-shell)', boxSizing: 'border-box', display: 'flex', flexDirection: 'column', flexShrink: 0, height: '100%', minHeight: '0px', overflow: 'clip', position: 'relative', width: '100%' }}>
        {top}
        <div style={{ boxSizing: 'border-box', display: 'flex', flexBasis: '0%', flexGrow: '1', minHeight: '0px' }}>
          {rail}
          <div data-card="" style={{ backgroundColor: 'var(--surface-sidebar)', borderBottomLeftRadius: 'var(--well-radius)', borderLeftColor: 'var(--shell-rim)', borderLeftStyle: 'solid', borderLeftWidth: '1px', borderTopColor: 'var(--well-rim-top)', borderTopLeftRadius: 'var(--well-radius)', borderTopStyle: 'solid', borderTopWidth: '1px', boxSizing: 'border-box', display: 'flex', flexBasis: '0%', flexGrow: '1', minWidth: '0px', overflow: 'clip' }}>
            {sidebar}
            <div data-main-well="" style={{ backgroundColor: 'var(--surface-well)', borderBottomLeftRadius: 'var(--well-radius)', borderLeftColor: 'var(--well-rim)', borderLeftStyle: 'solid', borderLeftWidth: '1px', borderTopColor: 'var(--well-rim-top)', borderTopLeftRadius: 'var(--well-radius)', borderTopStyle: 'solid', borderTopWidth: '1px', boxSizing: 'border-box', display: 'flex', flexBasis: '0%', flexDirection: 'column', flexGrow: '1', margin: '0px', minHeight: '0px', minWidth: '0px', overflow: 'clip' }}>
              {main}
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}

// @paper-parts-segment 1
/** 2R-1 0.0.0 */
export function TopBar({ children }: { children: ReactNode }) {
  return (
    <div data-topbar="" style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexShrink: '0', height: '40px', minHeight: '40px' }}>
      {children}
    </div>
  );
}

// @paper-parts-segment 2
/** 2R-1 0.0.1.1.1 */
export function Main({ chat, panel }: { chat: ReactNode; panel: ReactNode }) {
  return (
    <div style={{ backgroundColor: 'var(--surface-well)', boxSizing: 'border-box', display: 'flex', flexBasis: '0%', flexDirection: 'column', flexGrow: '1', minHeight: '0px', minWidth: '0px', overflow: 'clip' }}>
      <div style={{ boxSizing: 'border-box', display: 'flex', flexBasis: '0%', flexGrow: '1', minHeight: '0px' }}>
        {chat}
        {panel}
      </div>
    </div>
  );
}

// @paper-parts-segment 3
/** 2R-1 0.0.0.0 */
export function TopLeft({ lights, nav, bell }: { lights: ReactNode; nav: ReactNode; bell: ReactNode }) {
  return (
    <div data-topleft="" style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexShrink: '0', gap: '10px', paddingLeft: '16px', paddingRight: '10px', width: '300px' }}>
      {lights}
      {nav}
      <div style={{ boxSizing: 'border-box', flexBasis: '0%', flexGrow: '1' }} />
      {bell}
    </div>
  );
}

// @paper-parts-segment 4
/** 2R-1 0.0.0.0.0 */
export function TrafficLights() {
  return (
    <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', gap: '8px' }}>
      <div style={{ backgroundColor: '#FF5F57', borderRadius: 'calc(infinity * 1px)', boxShadow: '#0000001F 0px 0px 0px 0.5px inset', boxSizing: 'border-box', flexShrink: 0, height: '12px', width: '12px' }} />
      <div style={{ backgroundColor: '#FEBC2E', borderRadius: 'calc(infinity * 1px)', boxShadow: '#0000001F 0px 0px 0px 0.5px inset', boxSizing: 'border-box', flexShrink: 0, height: '12px', width: '12px' }} />
      <div style={{ backgroundColor: '#28C840', borderRadius: 'calc(infinity * 1px)', boxShadow: '#0000001F 0px 0px 0px 0.5px inset', boxSizing: 'border-box', flexShrink: 0, height: '12px', width: '12px' }} />
    </div>
  );
}

// @paper-parts-segment 5
/** 2R-1 0.0.0.0.1 */
export function NavButtons({ toggle, back, forward }: { toggle: El; back: El; forward: El }) {
  return (
    <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', gap: '2px', marginLeft: '8px' }}>
      <div {...toggle} style={{ alignItems: 'center', borderRadius: '6px', boxSizing: 'border-box', display: 'flex', flexShrink: '0', height: '28px', justifyContent: 'center', width: '28px' }}>
        <svg width="16" height="16" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: '0' }}>
          <path d="M22 11C22 7.229 22 5.343 20.828 4.172C19.657 3 17.771 3 14 3H10C6.229 3 4.343 3 3.172 4.172C2 5.343 2 7.229 2 11V13C2 16.771 2 18.657 3.172 19.828C4.343 21 6.229 21 10 21H14C17.771 21 19.657 21 20.828 19.828C22 18.657 22 16.771 22 13V11Z" fill="none" stroke="var(--goat2-ink, #0D0D0D)" strokeWidth="1.75" strokeLinecap="round" />
          <path d="M9 21L9 3" fill="none" stroke="var(--goat2-ink, #0D0D0D)" strokeWidth="1.75" strokeLinecap="round" />
          <path d="M16.783 9L14.211 12L16.783 15" fill="none" stroke="var(--goat2-ink, #0D0D0D)" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      </div>
      <div {...back} style={{ alignItems: 'center', borderRadius: '6px', boxSizing: 'border-box', display: 'flex', flexShrink: '0', height: '28px', justifyContent: 'center', width: '28px' }}>
        <svg width="16" height="16" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: '0' }}>
          <path d="M20 12H4M10 18L4 12L10 6" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      </div>
      <div {...forward} style={{ alignItems: 'center', borderRadius: '6px', boxSizing: 'border-box', display: 'flex', flexShrink: '0', height: '28px', justifyContent: 'center', width: '28px' }}>
        <svg width="16" height="16" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: '0' }}>
          <path d="M4 12H20M14 18L20 12L14 6" fill="none" stroke="var(--goat2-disabled-icon, #BDBDBD)" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      </div>
    </div>
  );
}

// @paper-parts-segment 6
/** 2R-1 0.0.0.0.3 */
export function Bell({ button, count }: { button: El; count: ReactNode }) {
  return (
    <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', gap: '4px' }}>
      <div {...button} style={{ alignItems: 'center', borderRadius: '6px', boxSizing: 'border-box', display: 'flex', flexShrink: '0', height: '28px', justifyContent: 'center', width: '28px' }}>
        <svg width="16" height="16" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: '0' }}>
          <path d="M18.749 9.71V9.005C18.749 5.136 15.727 2 12 2C8.273 2 5.251 5.136 5.251 9.005V9.71C5.251 10.555 5.01 11.382 4.558 12.085L3.45 13.809C2.439 15.384 3.211 17.525 4.97 18.023C9.573 19.326 14.427 19.326 19.03 18.023C20.789 17.525 21.561 15.384 20.55 13.809L19.442 12.085C18.99 11.382 18.749 10.555 18.749 9.71Z" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="1.75" strokeLinecap="round" />
          <path d="M7.5 19C8.155 20.748 9.922 22 12 22C14.078 22 15.845 20.748 16.5 19" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="1.75" strokeLinecap="round" />
        </svg>
      </div>
      <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted, #5D5D5D)', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12px', lineHeight: '16px', minWidth: '16px', textAlign: 'center' }}>
        {count}
      </div>
    </div>
  );
}

// @paper-parts-segment 7
/** 2R-1 0.0.0.1.0 */
export function TopTitle({ face, name, button }: { face: ReactNode; name: ReactNode; button: El }) {
  return (
    <div {...button} style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', gap: '8px' }}>
      <div style={{ boxSizing: 'border-box', flexShrink: '0', height: '20px', width: '20px' }}>
        {face}
      </div>
      <div style={{ boxSizing: 'border-box', color: 'var(--goat2-ink, #0D0D0D)', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '14px', fontVariationSettings: '"wght" 500', fontWeight: 500, lineHeight: '18px' }}>
        {name}
      </div>
      <svg width="14" height="14" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: '0' }}>
        <path d="m6 9 6 6 6-6" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    </div>
  );
}

// @paper-parts-segment 8
/** 2R-1 0.0.0.1.1 */
export function TopActions({ split, share, panel, stamp }: { split: El; share: El; panel: El; stamp: ReactNode }) {
  return (
    <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', gap: '2px' }}>
      {stamp}
      <div {...split} style={{ alignItems: 'center', borderRadius: '8px', boxSizing: 'border-box', display: 'flex', flexShrink: '0', height: '32px', justifyContent: 'center', width: '32px' }}>
        <svg width="16" height="16" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: '0' }}>
          <rect width="18" height="18" x="3" y="3" rx="2" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <path d="M12 3v18" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      </div>
      <div {...share} style={{ alignItems: 'center', borderRadius: '8px', boxSizing: 'border-box', display: 'flex', flexShrink: '0', height: '32px', justifyContent: 'center', width: '32px' }}>
        <svg width="16" height="16" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: '0' }}>
          <path d="M12 2v13" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <path d="m16 6-4-4-4 4" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <path d="M4 12v8a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-8" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      </div>
      <div {...panel} style={{ alignItems: 'center', backgroundColor: 'var(--goat2-surface-muted, #F3F3F3)', borderRadius: '8px', boxSizing: 'border-box', display: 'flex', flexShrink: '0', height: '32px', justifyContent: 'center', width: '32px' }}>
        <svg width="16" height="16" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: '0' }}>
          <rect width="18" height="18" x="3" y="3" rx="2" fill="none" stroke="var(--goat2-ink, #0D0D0D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <path d="M15 3v18" fill="none" stroke="var(--goat2-ink, #0D0D0D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      </div>
    </div>
  );
}

// @paper-parts-segment 9
/** 2R-1 0.0.0.1 */
export function TopRight({ children }: { children: ReactNode }) {
  return (
    <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexBasis: '0%', flexGrow: '1', justifyContent: 'space-between', minWidth: '0px', paddingLeft: '16px', paddingRight: '20px' }}>
      {children}
    </div>
  );
}

// @paper-parts-segment 10
/** 2R-1 0.0.1.0 */
export function Rail({ main, extra, home, more, nav, bottom }: { main: ReactNode; extra: ReactNode; home: ReactNode; more: ReactNode; nav: ReactNode; bottom: ReactNode }) {
  return (
    <div style={{ alignItems: 'center', backgroundColor: 'var(--surface-shell)', boxSizing: 'border-box', display: 'flex', flexDirection: 'column', flexShrink: '0', gap: '4px', overflow: 'visible', paddingBottom: '10px', paddingTop: '6px', width: '44px' }}>
      {main}{extra}
      {home}
      {more}
      <div style={{ backgroundColor: 'var(--border-subtle)', boxSizing: 'border-box', flexShrink: 0, height: '1px', marginBottom: '6px', marginTop: '6px', width: '18px' }} />
      {nav}
      <div style={{ boxSizing: 'border-box', flexBasis: '0%', flexGrow: '1' }} />
      <div data-rail-bottom="" style={{ alignItems: 'center', display: 'flex', flexDirection: 'column', gap: '4px', position: 'relative', zIndex: 30 }}>
        {bottom}
      </div>
    </div>
  );
}

// @paper-parts-segment 11
/** 2R-1 0.0.1.0.0 */
export function RailMainBot({ face, badge, button }: { face: ReactNode; badge: ReactNode; button: El }) {
  return (
    <div {...button} style={{ alignItems: 'center', backgroundColor: 'var(--surface-row-selected)', borderRadius: '8px', boxSizing: 'border-box', display: 'flex', flexShrink: '0', height: '30px', justifyContent: 'center', position: 'relative', width: '30px' }}>
      <div style={{ boxSizing: 'border-box', flexShrink: '0', height: '17px', width: '17px' }}>
        {face}
      </div>
      {badge}
    </div>
  );
}

// @paper-parts-segment 12
/** 2R-1 0.0.1.0.0.1 */
export function RailBadge({ count }: { count: ReactNode }) {
  return (
    <div style={{ backgroundColor: 'var(--goat2-ink, #0D0D0D)', borderRadius: 'calc(infinity * 1px)', boxSizing: 'border-box', height: '13px', minWidth: '13px', paddingInline: '3px', position: 'absolute', right: '-4px', textAlign: 'center', top: '-3px' }}>
      <div style={{ boxSizing: 'border-box', color: 'var(--goat2-primary-ink, #FFFFFF)', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '8.5px', fontVariationSettings: '"wght" 500', fontWeight: 500, lineHeight: '13px', textAlign: 'center' }}>
        {count}
      </div>
    </div>
  );
}

// @paper-parts-segment 13
/** 2R-1 0.0.1.0.1 */
export function RailHome({ button }: { button: El }) {
  return (
    <div {...button} style={{ alignItems: 'center', backgroundColor: 'var(--goat2-surface-muted, #F3F3F3)', borderRadius: '8px', boxSizing: 'border-box', display: 'flex', flexShrink: '0', height: '30px', justifyContent: 'center', width: '30px' }}>
      <svg width="15" height="15" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: '0' }}>
        <path d="M15 21v-8a1 1 0 0 0-1-1h-4a1 1 0 0 0-1 1v8" fill="none" stroke="var(--goat2-ink, #0D0D0D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        <path d="M3 10a2 2 0 0 1 .709-1.528l7-6a2 2 0 0 1 2.582 0l7 6A2 2 0 0 1 21 10v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" fill="none" stroke="var(--goat2-ink, #0D0D0D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    </div>
  );
}

// @paper-parts-segment 14
/** 2R-1 0.0.1.0.2 */
export function RailMore({ button }: { button: El }) {
  const active = button["data-active"] === true || button["data-active"] === "true";
  const stroke = active ? "var(--fg-primary)" : "var(--goat2-muted, #5D5D5D)";
  return (
    <div {...button} style={{ alignItems: 'center', ...(active ? { backgroundColor: 'var(--surface-row-selected)' } : {}), borderRadius: '8px', boxSizing: 'border-box', display: 'flex', flexShrink: '0', height: '30px', justifyContent: 'center', width: '30px' }}>
      <svg width="15" height="15" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ display: 'inline-block', flexShrink: 0 }}>
        <circle cx="12" cy="12" r="1" fill="none" stroke={stroke} strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round" />
        <circle cx="19" cy="12" r="1" fill="none" stroke={stroke} strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round" />
        <circle cx="5" cy="12" r="1" fill="none" stroke={stroke} strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    </div>
  );
}

// @paper-parts-segment 15
/** 2R-1 0.0.1.0.5 */
export function RailInbox({ button }: { button: El }) {
  const active = button["data-active"] === true || button["data-active"] === "true";
  const stroke = active ? "var(--fg-primary)" : "var(--goat2-muted, #5D5D5D)";
  return (
    <div {...button} style={{ alignItems: 'center', ...(active ? { backgroundColor: 'var(--surface-row-selected)' } : {}), borderRadius: '8px', boxSizing: 'border-box', display: 'flex', flexShrink: '0', height: '30px', justifyContent: 'center', position: 'relative', width: '30px' }}>
      <svg width="15" height="15" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: '0' }}>
        <polyline points="22 12 16 12 14 15 10 15 8 12 2 12" fill="none" stroke={stroke} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        <path d="M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z" fill="none" stroke={stroke} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    </div>
  );
}

// @paper-parts-segment 16
/** 2R-1 0.0.1.0.6 */
export function RailUsage({ button }: { button: El }) {
  const active = button["data-active"] === true || button["data-active"] === "true";
  const stroke = active ? "var(--fg-primary)" : "var(--goat2-muted, #5D5D5D)";
  return (
    <div {...button} style={{ alignItems: 'center', ...(active ? { backgroundColor: 'var(--surface-row-selected)' } : {}), borderRadius: '8px', boxSizing: 'border-box', display: 'flex', flexShrink: '0', height: '30px', justifyContent: 'center', width: '30px' }}>
      <svg width="15" height="15" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: '0' }}>
        <path d="M5 21v-6" fill="none" stroke={stroke} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        <path d="M12 21V3" fill="none" stroke={stroke} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        <path d="M19 21V9" fill="none" stroke={stroke} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    </div>
  );
}

// @paper-parts-segment 17
/** 2R-1 0.0.1.0.7 */
export function RailPulls({ button }: { button: El }) {
  const active = button["data-active"] === true || button["data-active"] === "true";
  const stroke = active ? "var(--fg-primary)" : "var(--goat2-muted, #5D5D5D)";
  return (
    <div {...button} style={{ alignItems: 'center', ...(active ? { backgroundColor: 'var(--surface-row-selected)' } : {}), borderRadius: '8px', boxSizing: 'border-box', display: 'flex', flexShrink: '0', height: '30px', justifyContent: 'center', width: '30px' }}>
      <svg width="15" height="15" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: '0' }}>
        <circle cx="18" cy="18" r="3" fill="none" stroke={stroke} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        <circle cx="6" cy="6" r="3" fill="none" stroke={stroke} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        <path d="M13 6h3a2 2 0 0 1 2 2v7" fill="none" stroke={stroke} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        <line x1="6" x2="6" y1="9" y2="21" stroke={stroke} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    </div>
  );
}

// @paper-parts-segment 18
/** 2R-1 0.0.1.0.8 */
export function RailMemory({ button }: { button: El }) {
  const active = button["data-active"] === true || button["data-active"] === "true";
  const stroke = active ? "var(--fg-primary)" : "var(--goat2-muted, #5D5D5D)";
  return (
    <div {...button} style={{ alignItems: 'center', ...(active ? { backgroundColor: 'var(--surface-row-selected)' } : {}), borderRadius: '8px', boxSizing: 'border-box', display: 'flex', flexShrink: '0', height: '30px', justifyContent: 'center', width: '30px' }}>
      <svg width="15" height="15" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: '0' }}>
        <path d="M12 18V5" fill="none" stroke={stroke} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        <path d="M15 13a4.17 4.17 0 0 1-3-4 4.17 4.17 0 0 1-3 4" fill="none" stroke={stroke} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        <path d="M17.598 6.5A3 3 0 1 0 12 5a3 3 0 1 0-5.598 1.5" fill="none" stroke={stroke} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        <path d="M17.997 5.125a4 4 0 0 1 2.526 5.77" fill="none" stroke={stroke} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        <path d="M18 18a4 4 0 0 0 2-7.464" fill="none" stroke={stroke} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        <path d="M19.967 17.483A4 4 0 1 1 12 18a4 4 0 1 1-7.967-.517" fill="none" stroke={stroke} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        <path d="M6 18a4 4 0 0 1-2-7.464" fill="none" stroke={stroke} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        <path d="M6.003 5.125a4 4 0 0 0-2.526 5.77" fill="none" stroke={stroke} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    </div>
  );
}

// @paper-parts-segment 19
/** 2R-1 0.0.1.0.9 */
export function RailRoutines({ button }: { button: El }) {
  const active = button["data-active"] === true || button["data-active"] === "true";
  const stroke = active ? "var(--fg-primary)" : "var(--goat2-muted, #5D5D5D)";
  return (
    <div {...button} style={{ alignItems: 'center', ...(active ? { backgroundColor: 'var(--surface-row-selected)' } : {}), borderRadius: '8px', boxSizing: 'border-box', display: 'flex', flexShrink: '0', height: '30px', justifyContent: 'center', width: '30px' }}>
      <svg width="15" height="15" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: '0' }}>
        <path d="M16 14v2.2l1.6 1" fill="none" stroke={stroke} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        <path d="M16 2v4" fill="none" stroke={stroke} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        <path d="M21 7.5V6a2 2 0 0 0-2-2H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h3.5" fill="none" stroke={stroke} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        <path d="M3 10h5" fill="none" stroke={stroke} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        <path d="M8 2v4" fill="none" stroke={stroke} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        <circle cx="16" cy="16" r="6" fill="none" stroke={stroke} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    </div>
  );
}

// @paper-parts-segment 20
/** 2R-1 0.0.1.0.10 */
export function RailMachines({ button }: { button: El }) {
  const active = button["data-active"] === true || button["data-active"] === "true";
  const stroke = active ? "var(--fg-primary)" : "var(--goat2-muted, #5D5D5D)";
  return (
    <div {...button} style={{ alignItems: 'center', ...(active ? { backgroundColor: 'var(--surface-row-selected)' } : {}), borderRadius: '8px', boxSizing: 'border-box', display: 'flex', flexShrink: '0', height: '30px', justifyContent: 'center', width: '30px' }}>
      <svg width="15" height="15" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: '0' }}>
        <rect width="20" height="8" x="2" y="2" rx="2" ry="2" fill="none" stroke={stroke} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        <rect width="20" height="8" x="2" y="14" rx="2" ry="2" fill="none" stroke={stroke} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        <line x1="6" x2="6.01" y1="6" y2="6" stroke={stroke} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        <line x1="6" x2="6.01" y1="18" y2="18" stroke={stroke} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    </div>
  );
}

// @paper-parts-segment 21
/** 2R-1 0.0.1.0.12 */
export function RailSearch({ button }: { button: El }) {
  return (
    <div {...button} style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexShrink: 0, height: '30px', justifyContent: 'center', width: '30px' }}>
      <svg width="15" height="15" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: '0' }}>
        <path d="m21 21-4.34-4.34" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        <circle cx="11" cy="11" r="8" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    </div>
  );
}

// @paper-parts-segment 22
/** 2R-1 0.0.1.0.13 */
export function RailSettings({ button }: { button: El }) {
  const active = button["data-active"] === true || button["data-active"] === "true";
  const stroke = active ? "var(--fg-primary)" : "var(--goat2-muted, #5D5D5D)";
  return (
    <div {...button} style={{ alignItems: 'center', ...(active ? { backgroundColor: 'var(--surface-row-selected)' } : {}), borderRadius: '8px', boxSizing: 'border-box', display: 'flex', flexShrink: '0', height: '30px', justifyContent: 'center', width: '30px' }}>
      <svg width="15" height="15" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: '0' }}>
        <path d="M9.671 4.136a2.34 2.34 0 0 1 4.659 0 2.34 2.34 0 0 0 3.319 1.915 2.34 2.34 0 0 1 2.33 4.033 2.34 2.34 0 0 0 0 3.831 2.34 2.34 0 0 1-2.33 4.033 2.34 2.34 0 0 0-3.319 1.915 2.34 2.34 0 0 1-4.659 0 2.34 2.34 0 0 0-3.32-1.915 2.34 2.34 0 0 1-2.33-4.033 2.34 2.34 0 0 0 0-3.831A2.34 2.34 0 0 1 6.35 6.051a2.34 2.34 0 0 0 3.319-1.915" fill="none" stroke={stroke} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        <circle cx="12" cy="12" r="3" fill="none" stroke={stroke} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    </div>
  );
}

// @paper-parts-segment 23
/** 2R-1 0.0.1.1.0 */
export function Sidebar({ children }: { children: ReactNode }) {
  return (
    <div data-sidebar="" style={{ backgroundColor: 'var(--surface-sidebar)', boxSizing: 'border-box', display: 'flex', flexDirection: 'column', flexShrink: '0', minWidth: '0px', overflow: 'clip', paddingInline: '8px', paddingTop: '6px', width: '256px' }}>
      {children}
    </div>
  );
}

// @paper-parts-segment 24
/** 2R-1 0.0.1.1.0.0 */
export function SidebarSearch({ search, compose }: { search: El; compose: El }) {
  return (
    <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', gap: '2px', paddingBottom: '6px' }}>
      <div {...search} style={{ alignItems: 'center', backgroundColor: 'var(--goat2-input-bg, #EDEDED)', borderRadius: '8px', boxSizing: 'border-box', display: 'flex', flexBasis: '0%', flexGrow: '1', gap: '8px', height: '30px', paddingInline: '10px' }}>
        <svg width="14" height="14" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: '0' }}>
          <circle cx="11.5" cy="11.5" r="9.5" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="1.75" strokeLinecap="round" />
          <path d="M18.217 18.218L22 22" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="1.75" strokeLinecap="round" />
        </svg>
        <div style={{ boxSizing: 'border-box', color: 'var(--goat2-faint, #8F8F8F)', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '13px', lineHeight: '16px' }}>
          Search
        </div>
      </div>
      <div {...compose} style={{ alignItems: 'center', borderRadius: '6px', boxSizing: 'border-box', display: 'flex', flexShrink: '0', height: '28px', justifyContent: 'center', width: '28px' }}>
        <svg width="16" height="16" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: '0' }}>
          <path d="M22 10.5V12C22 16.714 22 19.071 20.535 20.535C19.071 22 16.714 22 12 22C7.286 22 4.929 22 3.464 20.535C2 19.071 2 16.714 2 12C2 7.286 2 4.929 3.464 3.464C4.929 2 7.286 2 12 2H13.5" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="1.75" strokeLinecap="round" />
          <path d="M16.652 3.455L17.301 2.806C18.376 1.731 20.119 1.731 21.194 2.806C22.269 3.881 22.269 5.624 21.194 6.699L20.545 7.348M16.652 3.455C16.652 3.455 16.733 4.834 17.95 6.05C19.166 7.267 20.545 7.348 20.545 7.348M16.652 3.455L10.687 9.42C10.283 9.824 10.081 10.026 9.907 10.249C9.702 10.511 9.527 10.796 9.383 11.097C9.262 11.351 9.172 11.623 8.991 12.165L8.412 13.9M8.412 13.9L8.038 15.023C7.949 15.29 8.019 15.584 8.217 15.783C8.416 15.981 8.71 16.051 8.977 15.962L10.1 15.588L11.835 15.009C12.377 14.828 12.649 14.738 12.903 14.617C13.204 14.473 13.489 14.297 13.751 14.093C13.974 13.919 14.176 13.717 14.58 13.313L20.545 7.348M10.1 15.588L8.412 13.9" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="1.75" strokeLinecap="round" />
        </svg>
      </div>
    </div>
  );
}

// @paper-parts-segment 25
/** 2R-1 0.0.1.1.0.1 */
export function PinnedGrid({ children, root }: { children: ReactNode; root: El }) {
  return (
    <div {...root} style={{ boxSizing: 'border-box', display: 'flex', flexShrink: '0', gap: '4px', paddingBottom: '8px', paddingTop: '2px' }}>
      {children}
    </div>
  );
}

// @paper-parts-segment 26
/** 2R-1 0.0.1.1.0.1.0 */
export function PinnedTile({ face, dot, name, root }: { face: ReactNode; dot: ReactNode; name: ReactNode; root: El }) {
  return (
    <div {...root} style={{ alignItems: 'center', borderRadius: '12px', boxSizing: 'border-box', display: 'flex', flexDirection: 'column', flexShrink: '0', gap: '6px', height: '80px', justifyContent: 'center', width: '77px' }}>
      <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexShrink: 0, height: '44px', justifyContent: 'center', position: 'relative', width: '44px' }}>
        <div style={{ boxSizing: 'border-box', flexShrink: '0', height: '44px', width: '44px' }}>
          {face}
        </div>
        {dot}
      </div>
      <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted, #5D5D5D)', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '11px', lineHeight: '14px', whiteSpace: 'pre' }}>
        {name}
      </div>
    </div>
  );
}

// @paper-parts-segment 27
/** 2R-1 0.0.1.1.0.1.0.0.1 */
export function TileDot() {
  return (
    <div style={{ backgroundColor: 'var(--goat2-accent-blue, #0169CC)', borderRadius: 'calc(infinity * 1px)', boxShadow: 'var(--goat2-sidebar, #F7F7F7) 0px 0px 0px 2px', boxSizing: 'border-box', height: '9px', position: 'absolute', right: '-1px', top: '-1px', width: '9px' }} />
  );
}

// @paper-parts-segment 28
/** 2R-1 0.0.1.1.0.2 */
export function SectionHeaderCount({ label, count, root }: { label: ReactNode; count: ReactNode; root: El }) {
  return (
    <div {...root} style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexShrink: 0, height: '32px', justifyContent: 'space-between', marginLeft: '2px', marginRight: '2px', paddingInline: '8px' }}>
      <div style={{ boxSizing: 'border-box', color: 'var(--goat2-ink, #0D0D0D)', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12px', fontVariationSettings: '"wght" 500', fontWeight: 500, lineHeight: '16px' }}>
        {label}
      </div>
      <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', gap: '4px' }}>
        <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted, #5D5D5D)', display: 'inline-block', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12px', lineHeight: '16px' }}>
          {count}
        </div>
        <svg width="12" height="12" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: '0' }}>
          <path d="m6 9 6 6 6-6" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      </div>
    </div>
  );
}

// @paper-parts-segment 29
/** 2R-1 0.0.1.1.0.5 */
export function SectionHeader({ label }: { label: ReactNode }) {
  return (
    <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexShrink: 0, height: '32px', justifyContent: 'space-between', marginLeft: '2px', marginRight: '2px', paddingInline: '8px' }}>
      <div style={{ boxSizing: 'border-box', color: 'var(--goat2-ink, #0D0D0D)', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12px', fontVariationSettings: '"wght" 500', fontWeight: 500, lineHeight: '16px' }}>
        {label}
      </div>
    </div>
  );
}

// @paper-parts-segment 30
/** 2R-1 0.0.1.1.0.4 */
export function BotRowNeeds({ face, dot, name, line, root }: { face: ReactNode; dot: ReactNode; name: ReactNode; line: ReactNode; root: El }) {
  return (
    <div style={{ boxSizing: 'border-box', paddingBlock: '2px' }}>
      <div {...root} style={{ alignItems: 'center', border: '1px solid transparent', borderRadius: '8px', boxSizing: 'border-box', display: 'flex', gap: '10px', height: '54px', paddingInline: '10px' }}>
        <div style={{ boxSizing: 'border-box', flexShrink: '0', height: '32px', overflow: 'visible', position: 'relative', width: '32px' }}>
          {face}
          {dot}
        </div>
        <div style={{ boxSizing: 'border-box', display: 'flex', flexBasis: '0%', flexDirection: 'column', flexGrow: '1', gap: '2px', minWidth: '0px' }}>
          <div style={{ boxSizing: 'border-box', color: 'var(--goat2-ink, #0D0D0D)', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '14px', lineHeight: '20px' }}>
            {name}
          </div>
          <div style={{ boxSizing: 'border-box', color: 'var(--goat2-ink, #0D0D0D)', display: '-webkit-box', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12px', lineHeight: '16px', overflow: 'hidden', textOverflow: 'ellipsis', WebkitBoxOrient: 'vertical', WebkitLineClamp: '1', whiteSpace: 'pre' }}>
            {line}
          </div>
        </div>
      </div>
    </div>
  );
}

// @paper-parts-segment 31
/** 2R-1 0.0.1.1.0.3 */
export function BotRowNeedsSelected({ face, dot, name, line, root }: { face: ReactNode; dot: ReactNode; name: ReactNode; line: ReactNode; root: El }) {
  return (
    <div style={{ boxSizing: 'border-box', paddingBlock: '2px' }}>
      <div {...root} style={{ alignItems: 'center', backgroundColor: 'var(--surface-row-active)', border: '1px solid var(--border-bevel-inner)', borderRadius: '8px', boxShadow: 'var(--goat2-selected-shadow, #ECECECB3 0px 0px 0px 1px inset, #0000000D 0px 1px 2px)', boxSizing: 'border-box', display: 'flex', gap: '10px', height: '54px', paddingInline: '10px' }}>
        <div style={{ boxSizing: 'border-box', flexShrink: '0', height: '32px', overflow: 'visible', position: 'relative', width: '32px' }}>
          {face}
          {dot}
        </div>
        <div style={{ boxSizing: 'border-box', display: 'flex', flexBasis: '0%', flexDirection: 'column', flexGrow: '1', gap: '2px', minWidth: '0px' }}>
          <div style={{ boxSizing: 'border-box', color: 'var(--goat2-ink, #0D0D0D)', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '14px', fontVariationSettings: '"wght" 500', fontWeight: 500, lineHeight: '20px' }}>
            {name}
          </div>
          <div style={{ boxSizing: 'border-box', color: 'var(--goat2-ink, #0D0D0D)', display: '-webkit-box', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12px', lineHeight: '16px', overflow: 'hidden', textOverflow: 'ellipsis', WebkitBoxOrient: 'vertical', WebkitLineClamp: '1', whiteSpace: 'pre' }}>
            {line}
          </div>
        </div>
      </div>
    </div>
  );
}

// @paper-parts-segment 32
/** 2R-1 0.0.1.1.0.6 */
export function BotRow({ face, name, line, time, root }: { face: ReactNode; name: ReactNode; line: ReactNode; time: ReactNode; root: El }) {
  return (
    <div style={{ boxSizing: 'border-box', paddingBlock: '2px' }}>
      <div {...root} style={{ alignItems: 'center', border: '1px solid transparent', borderRadius: '8px', boxSizing: 'border-box', display: 'flex', gap: '10px', height: '54px', paddingInline: '10px' }}>
        <div style={{ boxSizing: 'border-box', flexShrink: '0', height: '32px', width: '32px' }}>
          {face}
        </div>
        <div style={{ boxSizing: 'border-box', display: 'flex', flexBasis: '0%', flexDirection: 'column', flexGrow: '1', gap: '2px', minWidth: '0px' }}>
          <div style={{ boxSizing: 'border-box', color: 'var(--goat2-ink, #0D0D0D)', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '14px', lineHeight: '20px' }}>
            {name}
          </div>
          <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted, #5D5D5D)', display: '-webkit-box', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12px', lineHeight: '16px', overflow: 'hidden', textOverflow: 'ellipsis', WebkitBoxOrient: 'vertical', WebkitLineClamp: '1', whiteSpace: 'pre' }}>
            {line}
          </div>
        </div>
        <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted, #5D5D5D)', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12px', lineHeight: '16px' }}>
          {time}
        </div>
      </div>
    </div>
  );
}

// @paper-parts-segment 33
/** 2R-1 0.0.1.1.0.4.0.0.1 */
export function RowDot() {
  return (
    <div style={{ backgroundColor: 'var(--goat2-accent-blue, #0169CC)', borderRadius: 'calc(infinity * 1px)', boxShadow: 'var(--goat2-sidebar, #F7F7F7) 0px 0px 0px 2px', boxSizing: 'border-box', height: '9px', left: '24px', position: 'absolute', top: '-1px', width: '9px' }} />
  );
}

// @paper-parts-segment 34
/** 2R-1 0.0.1.1.0.3.0.0.1 */
export function RowDotSelected() {
  return (
    <div style={{ backgroundColor: 'var(--goat2-accent-blue, #0169CC)', borderRadius: 'calc(infinity * 1px)', boxShadow: 'var(--surface-row-active) 0px 0px 0px 2px', boxSizing: 'border-box', height: '9px', left: '24px', position: 'absolute', top: '-1px', width: '9px' }} />
  );
}

// @paper-parts-segment 35
/** 2R-1 0.0.1.1.1.0.0 */
export function ChatColumn({ transcript, composer }: { transcript: ReactNode; composer: ReactNode }) {
  // minHeight 0: in Workspace's column wrapper (data-bot-chat-column) overflow clip is no scroll container, so an auto
  // min-height would grow the column to the whole transcript and leave the timeline nothing to scroll.
  return (
    <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexBasis: '0%', flexDirection: 'column', flexGrow: '1', minHeight: '0px', minWidth: '0px', overflow: 'clip' }}>
      {transcript}
      {composer}
    </div>
  );
}

// @paper-parts-segment 36
/** 2R-1 0.0.1.1.1.0.0.0 */
export function Transcript({ children, root }: { children: ReactNode; root: El }) {
  return (
    <div {...root} style={{ boxSizing: 'border-box', display: 'flex', flexBasis: '0%', flexDirection: 'column', flexGrow: '1', gap: '14px', maxWidth: '700px', paddingInline: '24px', paddingTop: '24px', width: '100%' }}>
      {children}
      <div style={{ boxSizing: 'border-box', flexBasis: '0%', flexGrow: '1' }} />
    </div>
  );
}

// @paper-parts-segment 37
/** 2R-1 0.0.1.1.1.0.0.0.0 */
export function RoutineLine({ text }: { text: ReactNode }) {
  return (
    <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted, #5D5D5D)', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12px', lineHeight: '16px', textAlign: 'center' }}>
      {text}
    </div>
  );
}

// @paper-parts-segment 38
/** 2R-1 0.0.1.1.1.0.0.0.1 */
export function BotMessage({ text }: { text: ReactNode }) {
  return (
    <div style={{ alignSelf: 'start', backgroundColor: 'var(--goat2-message-bot, #F0F0F0)', borderRadius: '18px', boxSizing: 'border-box', maxWidth: '560px', paddingBlock: '9px', paddingInline: '14px' }}>
      <div style={{ boxSizing: 'border-box', color: 'var(--goat2-ink, #0D0D0D)', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '15px', lineHeight: '23px' }}>
        {text}
      </div>
    </div>
  );
}

// @paper-parts-segment 39
/** 2R-1 0.0.1.1.1.0.0.0.2 */
export function ChildRow({ text, root }: { text: ReactNode; root: El }) {
  return (
    <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexDirection: 'column' }}>
      <div {...root} style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexShrink: 0, gap: '6px', height: '24px', justifyContent: 'center', paddingInline: '4px' }}>
        <svg width="12" height="12" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: '0' }}>
          <path d="m9 18 6-6-6-6" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
        <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted, #5D5D5D)', display: 'inline-block', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12.5px', lineHeight: '16px' }}>
          {text}
        </div>
      </div>
    </div>
  );
}

// @paper-parts-segment 40
/** 2R-1 0.0.1.1.1.0.0.0.3 */
export function AskedLine({ text, state }: { text: ReactNode; state: ReactNode }) {
  return (
    <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexShrink: 0, gap: '6px', height: '24px', justifyContent: 'center', width: '100%' }}>
      <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted, #5D5D5D)', display: 'inline-block', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12.5px', lineHeight: '16px' }}>
        {text}
      </div>
      <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted, #5D5D5D)', display: 'inline-block', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12.5px', lineHeight: '16px' }}>
        {state}
      </div>
    </div>
  );
}

// @paper-parts-segment 41
/** 2R-1 0.0.1.1.1.0.0.1 */
export function Composer({ drawer, input, plus, picker, send }: { drawer: ReactNode; input: ReactNode; plus: El; picker: ReactNode; send: ReactNode }) {
  return (
    <div style={{ boxSizing: 'border-box', display: 'flex', flexDirection: 'column', gap: '8px', maxWidth: '700px', paddingBottom: '18px', paddingInline: '24px', paddingTop: '12px', width: '100%' }}>
      <div style={{ backgroundColor: 'var(--goat2-composer, #FFFFFF)', borderRadius: '20px', boxShadow: 'var(--goat2-composer-shadow, #00000014 0px 0px 0px 1px inset, #0000000A 0px 1px 3px)', boxSizing: 'border-box', display: 'flex', flexDirection: 'column', width: '100%' }}>
        {drawer}
        {drawer ? <ComposerDockLine /> : null}
        <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', gap: '8px', minHeight: '48px', padding: '4px', width: '100%' }}>
          <div style={{ boxSizing: 'border-box', flexBasis: '0%', flexGrow: '1', minWidth: '0px', paddingBlock: '4px', paddingLeft: '12px', paddingRight: '8px' }}>
            {input}
          </div>
          <div {...plus} style={{ alignItems: 'center', borderRadius: '8px', boxSizing: 'border-box', display: 'flex', gap: '6px', height: '28px', paddingInline: '5px' }}>
            <svg width="16" height="16" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: '0' }}>
              <path d="M5 12h14" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
              <path d="M12 5v14" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
            </svg>
          </div>
          {picker}
          {send}
        </div>
      </div>
    </div>
  );
}

// @paper-parts-segment 42
/** 2R-1 0.0.1.1.1.0.0.1.0.1 */
export function ComposerDockLine() {
  return (
    <div style={{ backgroundColor: 'var(--goat2-border, #ECECEC)', boxSizing: 'border-box', flexShrink: '0', height: '1px', width: '100%' }} />
  );
}

// @paper-parts-segment 43
/** 2R-1 0.0.1.1.1.0.0.1.0.2.2 */
export function ModelChip({ glyph, model, button }: { glyph: ReactNode; model: ReactNode; button: El }) {
  return (
    <div {...button} style={{ alignItems: 'center', borderRadius: '8px', boxSizing: 'border-box', display: 'flex', gap: '6px', height: '28px', paddingInline: '5px' }}>
      {glyph}
      <div style={{ boxSizing: 'border-box', color: 'var(--goat2-ink-soft, #0D0D0DCC)', display: 'inline-block', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '14px', fontVariationSettings: '"wght" 500', fontWeight: 500, lineHeight: '18px', whiteSpace: 'pre' }}>
        {model}
      </div>
      <svg width="14" height="14" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: '0' }}>
        <path d="m6 9 6 6 6-6" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    </div>
  );
}

// @paper-parts-segment 45
/** 2R-1 0.0.1.1.1.0.1 */
export function Panel({ children }: { children: ReactNode }) {
  return (
    <div style={{ borderLeftColor: 'var(--goat2-border, #ECECEC)', borderLeftStyle: 'solid', borderLeftWidth: '1px', boxSizing: 'border-box', display: 'flex', flexDirection: 'column', flexShrink: '0', gap: '16px', minWidth: '0px', overflow: 'clip', paddingBlock: '18px', paddingInline: '16px', width: 'var(--goat2-bot-panel-width, 320px)' }}>
      {children}
    </div>
  );
}

// @paper-parts-segment 46
/** 2R-1 0.0.1.1.1.0.1.0 */
export function PanelHeader({ face, name, purpose, edit, editIcon }: { face: ReactNode; name: ReactNode; purpose: ReactNode; edit: El; editIcon: ReactNode }) {
  return (
    <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', gap: '12px' }}>
      <div style={{ boxSizing: 'border-box', flexShrink: '0', height: '44px', width: '44px' }}>
        {face}
      </div>
      <div style={{ boxSizing: 'border-box', display: 'flex', flexBasis: '0%', flexDirection: 'column', flexGrow: '1', gap: '2px' }}>
        <div style={{ boxSizing: 'border-box', color: 'var(--goat2-ink, #0D0D0D)', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '15px', fontVariationSettings: '"wght" 600', fontWeight: 600, lineHeight: '18px' }}>
          {name}
        </div>
        <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted, #5D5D5D)', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12px', lineHeight: '16px' }}>
          {purpose}
        </div>
      </div>
      <span {...edit} style={{ display: "flex" }}>{editIcon}</span>
    </div>
  );
}

// @paper-parts-segment 47
/** 2R-1 0.0.1.1.1.0.1.0.2 */
export function PanelEditIcon() {
  return (
    <svg width="16" height="16" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: '0' }}>
      <path d="M12 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
      <path d="M18.375 2.625a1 1 0 0 1 3 3l-9.013 9.014a2 2 0 0 1-.853.505l-2.873.84a.5.5 0 0 1-.62-.62l.84-2.873a2 2 0 0 1 .506-.852z" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

// @paper-parts-segment 48
/** 2R-1 0.0.1.1.1.0.1.1 */
export function PanelTabs({ home, library }: { home: El; library: El }) {
  return (
    <div style={{ borderBottomColor: 'var(--goat2-border, #ECECEC)', borderBottomStyle: 'solid', borderBottomWidth: '1px', boxSizing: 'border-box', display: 'flex', gap: '18px' }}>
      <div {...home} style={{ boxShadow: 'var(--goat2-ink, #0D0D0D) 0px -2px 0px inset', boxSizing: 'border-box', paddingBottom: '8px' }}>
        <div style={{ boxSizing: 'border-box', color: 'var(--goat2-ink, #0D0D0D)', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '13px', fontVariationSettings: '"wght" 500', fontWeight: 500, lineHeight: '16px' }}>
          Home
        </div>
      </div>
      <div {...library} style={{ boxSizing: 'border-box', paddingBottom: '8px' }}>
        <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted, #5D5D5D)', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '13px', fontVariationSettings: '"wght" 500', fontWeight: 500, lineHeight: '16px' }}>
          Library
        </div>
      </div>
    </div>
  );
}

// @paper-parts-segment 49
/** 2R-1 0.0.1.1.1.0.1.2 */
export function PanelSection({ label, extra, children }: { label: ReactNode; extra: ReactNode; children: ReactNode }) {
  return (
    <div style={{ boxSizing: 'border-box', display: 'flex', flexDirection: 'column', gap: '4px' }}>
      <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexShrink: 0, height: '24px', justifyContent: 'space-between' }}>
        <div style={{ boxSizing: 'border-box', color: 'var(--goat2-ink, #0D0D0D)', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12px', fontVariationSettings: '"wght" 500', fontWeight: 500, lineHeight: '16px' }}>
          {label}
        </div>
        {extra}
      </div>
      {children}
    </div>
  );
}

// @paper-parts-segment 50
/** 2R-1 0.0.1.1.1.0.1.3 */
export function PanelSectionCount({ label, count, children }: { label: ReactNode; count: ReactNode; children: ReactNode }) {
  return (
    <div style={{ boxSizing: 'border-box', display: 'flex', flexDirection: 'column', gap: '2px' }}>
      <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexShrink: 0, height: '24px', justifyContent: 'space-between' }}>
        <div style={{ boxSizing: 'border-box', color: 'var(--goat2-ink, #0D0D0D)', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12px', fontVariationSettings: '"wght" 500', fontWeight: 500, lineHeight: '16px' }}>
          {label}
        </div>
        <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted, #5D5D5D)', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12px', lineHeight: '16px' }}>
          {count}
        </div>
      </div>
      {children}
    </div>
  );
}

// @paper-parts-segment 51
/** 2R-1 0.0.1.1.1.0.1.3.2 */
export function TaskRow({ icon, title, meta, root }: { icon: ReactNode; title: ReactNode; meta: ReactNode; root: El }) {
  return (
    <div {...root} style={{ alignItems: 'center', borderRadius: '6px', boxSizing: 'border-box', display: 'flex', flexShrink: 0, gap: '10px', height: '44px', paddingInline: '8px' }}>
      {icon}
      <div style={{ boxSizing: 'border-box', display: 'flex', flexBasis: '0%', flexDirection: 'column', flexGrow: '1', minWidth: '0px' }}>
        <div style={{ boxSizing: 'border-box', color: 'var(--goat2-ink, #0D0D0D)', display: '-webkit-box', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '13px', lineHeight: '16px', overflow: 'hidden', textOverflow: 'ellipsis', WebkitBoxOrient: 'vertical', WebkitLineClamp: '1', whiteSpace: 'pre' }}>
          {title}
        </div>
        <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted, #5D5D5D)', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12px', lineHeight: '16px' }}>
          {meta}
        </div>
      </div>
    </div>
  );
}

// @paper-parts-segment 52
/** 2R-1 0.0.1.1.1.0.1.3.2.0 */
export function TaskDoneIcon() {
  return (
    <svg width="14" height="14" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: '0' }}>
      <path d="M20 6 9 17l-5-5" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

// @paper-parts-segment 53
/** 2R-1 0.0.1.1.1.0.1.3.1.0 */
export function TaskRunningIcon() {
  return (
    <svg width="14" height="14" viewBox="0 0 16 16" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: '0', display: 'inline-block' }}>
      <circle cx="8" cy="8" r="6" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" style={{ opacity: '0.25' }} />
      <path d="M8 2a6 6 0 0 1 6 6" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" />
    </svg>
  );
}

// @paper-parts-segment 54
/** 2R-1 0.0.1.1.1.0.1.4 */
export function RoutinesSection({ extra }: { extra: ReactNode }) {
  return (
    <div style={{ boxSizing: 'border-box', display: 'flex', flexDirection: 'column', gap: '6px' }}>
      <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexShrink: 0, height: '24px', justifyContent: 'space-between' }}>
        <div style={{ boxSizing: 'border-box', color: 'var(--goat2-ink, #0D0D0D)', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12px', fontVariationSettings: '"wght" 500', fontWeight: 500, lineHeight: '16px' }}>
          Routines
        </div>
        {extra}
        <svg width="14" height="14" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ flexShrink: '0' }}>
          <path d="M5 12h14" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <path d="M12 5v14" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      </div>
    </div>
  );
}

