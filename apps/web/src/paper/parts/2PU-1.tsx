// @paper-parts board 2PU-1
/* eslint-disable -- generated board slice, joined back into one parts text */
import type { ReactNode } from "react";
import type { El } from "../parts.tsx";

// @paper-parts-body
// @paper-parts-segment 59
/** 2PU-1 0.0 */
export function NewBotBackdrop({ children, root }: { children: ReactNode; root: El }) {
  return (
    <div {...root} style={{ alignItems: 'center', backgroundColor: 'var(--goat2-backdrop, #F2F2F3)', boxSizing: 'border-box', display: 'flex', flexShrink: 0, height: '900px', justifyContent: 'center', width: '1440px' }}>
      {children}
    </div>
  );
}

// @paper-parts-segment 60
/** 2PU-1 0.0.0 */
export function NewBotDialog({ preview, shuffle, upload, close, nameInput, purposeInput, modelPicker, shapes, colors, cancel, create, error }: { preview: ReactNode; shuffle: El; upload: El; close: El; nameInput: ReactNode; purposeInput: ReactNode; modelPicker?: ReactNode; shapes: ReactNode; colors: ReactNode; cancel: El; create: El; error: ReactNode }) {
  return (
    <div role="dialog" aria-modal="true" aria-label="New bot" style={{ backgroundColor: 'var(--goat2-popover, #FFFFFF)', borderRadius: '16px', boxShadow: 'var(--goat2-shadow-dialog, #00000029 0px 24px 64px, #0000000A 0px 0px 0px 1px)', boxSizing: 'border-box', display: 'flex', flexDirection: 'column', flexShrink: 0, width: '640px' }}>
      <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', justifyContent: 'space-between', paddingBottom: '4px', paddingInline: '24px', paddingTop: '20px' }}>
        <div style={{ boxSizing: 'border-box', color: 'var(--goat2-ink, #0B0B0C)', fontFamily: '"Inter", system-ui, sans-serif', fontSize: '16px', fontWeight: 600, lineHeight: '20px' }}>
          New bot
        </div>
        <div {...close} style={{ alignItems: 'center', borderRadius: '8px', boxSizing: 'border-box', display: 'flex', flexShrink: 0, height: '28px', justifyContent: 'center', width: '28px' }}>
          <div style={{ boxSizing: 'border-box', color: 'var(--goat2-faint, #8A8A90)', fontFamily: '"Inter", system-ui, sans-serif', fontSize: '18px', lineHeight: '22px' }}>
            ×
          </div>
        </div>
      </div>
      <div style={{ boxSizing: 'border-box', display: 'flex', gap: '28px', paddingBlock: '20px', paddingInline: '24px' }}>
        <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexDirection: 'column', flexShrink: 0, gap: '12px', width: '168px' }}>
          <div style={{ alignItems: 'center', backgroundColor: 'var(--goat2-surface-subtle, #F7F7F8)', borderRadius: '16px', boxSizing: 'border-box', display: 'flex', flexShrink: 0, height: '168px', justifyContent: 'center', width: '168px' }}>
            {preview}
          </div>
          <div style={{ boxSizing: 'border-box', display: 'flex', gap: '8px' }}>
            <div {...shuffle} style={{ alignItems: 'center', borderColor: 'var(--goat2-border, #ECECEE)', borderRadius: '8px', borderStyle: 'solid', borderWidth: '1px', boxSizing: 'border-box', display: 'flex', height: '30px', paddingInline: '12px' }}>
              <div style={{ boxSizing: 'border-box', color: 'var(--goat2-ink, #111113)', fontFamily: '"Inter", system-ui, sans-serif', fontSize: '13px', lineHeight: '16px' }}>
                Shuffle
              </div>
            </div>
            <div {...upload} style={{ alignItems: 'center', borderColor: 'var(--goat2-border, #ECECEE)', borderRadius: '8px', borderStyle: 'solid', borderWidth: '1px', boxSizing: 'border-box', display: 'flex', height: '30px', paddingInline: '12px' }}>
              <div style={{ boxSizing: 'border-box', color: 'var(--goat2-ink, #111113)', fontFamily: '"Inter", system-ui, sans-serif', fontSize: '13px', lineHeight: '16px' }}>
                Upload
              </div>
            </div>
          </div>
        </div>
        <div style={{ boxSizing: 'border-box', display: 'flex', flexBasis: '0%', flexDirection: 'column', flexGrow: '1', gap: '16px', minWidth: 0 }}>
          <div style={{ boxSizing: 'border-box', display: 'flex', flexDirection: 'column', gap: '6px' }}>
            <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted, #5E5E64)', fontFamily: '"Inter", system-ui, sans-serif', fontSize: '12px', fontWeight: 500, lineHeight: '16px' }}>
              Name
            </div>
            <div style={{ borderColor: 'var(--goat2-border, #ECECEE)', borderRadius: '8px', borderStyle: 'solid', borderWidth: '1px', boxSizing: 'border-box', flexShrink: 0, height: '40px', paddingBlock: '10px', paddingInline: '12px' }}>
              {nameInput}
            </div>
          </div>
          <div style={{ boxSizing: 'border-box', display: 'flex', flexDirection: 'column', gap: '6px' }}>
            <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted, #5E5E64)', fontFamily: '"Inter", system-ui, sans-serif', fontSize: '12px', fontWeight: 500, lineHeight: '16px' }}>
              What it does
            </div>
            <div style={{ borderColor: 'var(--goat2-border, #ECECEE)', borderRadius: '8px', borderStyle: 'solid', borderWidth: '1px', boxSizing: 'border-box', flexShrink: 0, height: '60px', paddingBlock: '10px', paddingInline: '12px' }}>
              {purposeInput}
            </div>
          </div>
          {modelPicker ? (
            <div style={{ boxSizing: 'border-box', display: 'flex', flexDirection: 'column', gap: '6px', minWidth: 0 }}>
              <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted, #5E5E64)', fontFamily: '"Inter", system-ui, sans-serif', fontSize: '12px', fontWeight: 500, lineHeight: '16px' }}>
                Model
              </div>
              {modelPicker}
            </div>
          ) : null}
        </div>
      </div>
      <div style={{ boxSizing: 'border-box', display: 'flex', flexDirection: 'column', gap: '10px', paddingBottom: '16px', paddingInline: '24px', paddingTop: '4px' }}>
        <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted, #5E5E64)', fontFamily: '"Inter", system-ui, sans-serif', fontSize: '12px', fontWeight: 500, lineHeight: '16px' }}>
          Shape
        </div>
        {shapes}
      </div>
      <div style={{ boxSizing: 'border-box', display: 'flex', flexDirection: 'column', gap: '10px', paddingBottom: '24px', paddingInline: '24px', paddingTop: '4px' }}>
        <div style={{ boxSizing: 'border-box', color: 'var(--goat2-muted, #5E5E64)', fontFamily: '"Inter", system-ui, sans-serif', fontSize: '12px', fontWeight: 500, lineHeight: '16px' }}>
          Color
        </div>
        {colors}
      </div>
      <div style={{ borderTopColor: 'var(--goat2-border, #ECECEE)', borderTopStyle: 'solid', borderTopWidth: '1px', boxSizing: 'border-box', display: 'flex', gap: '8px', justifyContent: 'end', paddingBlock: '16px', paddingInline: '24px' }}>
        {error}
        <div {...cancel} style={{ alignItems: 'center', borderColor: 'var(--goat2-border, #ECECEE)', borderRadius: '8px', borderStyle: 'solid', borderWidth: '1px', boxSizing: 'border-box', display: 'flex', height: '36px', paddingInline: '14px' }}>
          <div style={{ boxSizing: 'border-box', color: 'var(--goat2-ink, #111113)', fontFamily: '"Inter", system-ui, sans-serif', fontSize: '14px', lineHeight: '18px' }}>
            Cancel
          </div>
        </div>
        <div {...create} style={{ alignItems: 'center', backgroundColor: 'var(--goat2-ink, #111113)', borderRadius: '8px', boxSizing: 'border-box', display: 'flex', height: '36px', paddingInline: '14px' }}>
          <div style={{ boxSizing: 'border-box', color: 'var(--goat2-primary-ink, #FFFFFF)', fontFamily: '"Inter", system-ui, sans-serif', fontSize: '14px', fontWeight: 500, lineHeight: '18px' }}>
            Create bot
          </div>
        </div>
      </div>
    </div>
  );
}

// @paper-parts-segment 61
/** 2PU-1 0.0.0.3.1 */
export function ShapeGrid({ children }: { children: ReactNode }) {
  return (
    <div style={{ boxSizing: 'border-box', display: 'flex', flexWrap: 'wrap', gap: '4px', width: '592px' }}>
      {children}
    </div>
  );
}

// @paper-parts-segment 62
/** 2PU-1 0.0.0.3.1.0 */
export function ShapeOption({ face, root }: { face: ReactNode; root: El }) {
  return (
    <div {...root} style={{ alignItems: 'center', backgroundColor: 'var(--goat2-surface-subtle, #F7F7F8)', borderRadius: '10px', boxSizing: 'border-box', display: 'flex', flexShrink: 0, height: '45px', justifyContent: 'center', width: '45px' }}>
      {face}
    </div>
  );
}

// @paper-parts-segment 63
/** 2PU-1 0.0.0.3.1.1 */
export function ShapeOptionSelected({ face, root }: { face: ReactNode; root: El }) {
  return (
    <div {...root} style={{ alignItems: 'center', backgroundColor: 'var(--goat2-selected-strong, #E9E9EC)', borderRadius: '10px', boxShadow: 'var(--goat2-ink, #111113) 0px 0px 0px 1.5px inset', boxSizing: 'border-box', display: 'flex', flexShrink: 0, height: '45px', justifyContent: 'center', width: '45px' }}>
      {face}
    </div>
  );
}

// @paper-parts-segment 64
/** 2PU-1 0.0.0.4.1 */
export function ColorRow({ children }: { children: ReactNode }) {
  return (
    <div style={{ boxSizing: 'border-box', display: 'flex', gap: '14px', paddingLeft: '2px' }}>
      {children}
    </div>
  );
}

// @paper-parts-segment 65
/** 2PU-1 0.0.0.4.1.0 */
export function ColorOption({ swatch, root }: { swatch: ReactNode; root: El }) {
  return (
    <div {...root} style={{ alignItems: 'center', borderRadius: 'calc(infinity * 1px)', boxSizing: 'border-box', display: 'flex', flexShrink: 0, height: '30px', justifyContent: 'center', width: '30px' }}>
      {swatch}
    </div>
  );
}

// @paper-parts-segment 66
/** 2PU-1 0.0.0.4.1.8 */
export function ColorOptionSelected({ swatch, root }: { swatch: ReactNode; root: El }) {
  return (
    <div {...root} style={{ alignItems: 'center', borderRadius: 'calc(infinity * 1px)', boxShadow: 'var(--goat2-popover, #FFFFFF) 0px 0px 0px 2px, var(--goat2-ink, #111113) 0px 0px 0px 3.5px', boxSizing: 'border-box', display: 'flex', flexShrink: 0, height: '30px', justifyContent: 'center', width: '30px' }}>
      {swatch}
    </div>
  );
}

