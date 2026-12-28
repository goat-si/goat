// Shared pieces of composer controls v23 (Wave 5E): the choice list used by the speed and options sub-cards and the
// picker footer dropdowns (one row per choice: optional glyph, 13px title, 12px description, a check on the chosen one),
// the footer dropdown itself, the circular Persistent (∞) button and the short effort labels the vertical fader shows.
import { useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { useWebT } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { HintTooltip } from "../HintTooltip.tsx";
import { isMacPlatform } from "@goat2/client/runtime/shared/keybindings";
import { translateTrait } from "./ModelCatalogBadges.tsx";
import type { PersistenceChoice } from "./PersistenceToggle.tsx";
import { PROVIDERS_CHOICE, ULTRACODE_STEP, type EffortStep } from "./effortModel.ts";
import { CaretGlyph, CheckGlyph, InfinityGlyph } from "./composerGlyphs.tsx";
import "./composerControls.css";

export interface ChoiceRow { readonly key: string; readonly label: string; readonly description?: string | undefined; readonly glyph?: ReactNode }

/** Arrow keys, Home and End move between a menu's rows (they never reach the picker's model-list keys). */
export function moveFocus(e: KeyboardEvent<HTMLElement>) {
  if (isImeComposingEvent(e)) return;
  const rows = [...e.currentTarget.querySelectorAll<HTMLButtonElement>("[data-choice-row]:not(:disabled)")];
  if (rows.length === 0) return;
  const at = rows.indexOf(document.activeElement as HTMLButtonElement);
  const next = e.key === "ArrowDown" ? (at + 1) % rows.length : e.key === "ArrowUp" ? (at <= 0 ? rows.length - 1 : at - 1)
    : e.key === "Home" ? 0 : e.key === "End" ? rows.length - 1 : null;
  if (next === null) return;
  e.preventDefault();
  e.stopPropagation();
  rows[next]?.focus();
}

export function ChoiceList({ label, choices, index, disabled = false, heading, onPick, onDone }: {
  readonly label: string;
  readonly choices: ReadonlyArray<ChoiceRow>;
  readonly index: number;
  readonly disabled?: boolean;
  /** A small muted heading above the rows (the options sub-card names each option). */
  readonly heading?: string | undefined;
  /** Called with a choice other than the chosen one. */
  readonly onPick: (key: string) => void;
  /** Called after any row is clicked (a dropdown closes). */
  readonly onDone?: (() => void) | undefined;
}) {
  const t = useWebT();
  return (
    <div role="menu" aria-label={label} data-choice-list="" onKeyDown={moveFocus}>
      {heading ? <div data-choice-heading="" aria-hidden="true">{heading}</div> : null}
      {choices.map((c, i) => (
        <button key={c.key} type="button" role="menuitemradio" aria-checked={i === index} data-choice-row={c.key}
          disabled={disabled} tabIndex={i === index ? 0 : -1} onClick={() => { onDone?.(); if (i !== index) onPick(c.key); }}>
          <span data-choice-text="">
            <span data-choice-title="">{c.glyph}<span>{translateTrait(c.label, t)}</span></span>
            {c.description ? <span data-choice-description="">{c.description}</span> : null}
          </span>
          <span data-choice-check="" aria-hidden="true">{i === index ? <CheckGlyph /> : null}</span>
        </button>
      ))}
    </div>
  );
}

/**
 * A footer dropdown in the model picker's 36px footer: the chosen value and a caret; the choice list floats above it.
 * Escape and a pick close it and return focus to the button; focus leaving it closes it too.
 */
export function FooterDropdown({ id, label, value, glyph, choices, index, align, on, onPick, kind }: {
  readonly id: string;
  /** The option's name (the menu's accessible name). */
  readonly label: string;
  /** The shown value ("Fast", "1M"). */
  readonly value: string;
  readonly glyph?: ReactNode;
  readonly choices: ReadonlyArray<ChoiceRow>;
  readonly index: number;
  readonly align: "start" | "end";
  /** Away from Standard / the default: the value reads in full ink. */
  readonly on: boolean;
  readonly kind: "speed" | "option";
  readonly onPick: (key: string) => void;
}) {
  const t = useWebT();
  const [open, setOpen] = useState(false);
  const button = useRef<HTMLButtonElement>(null);
  const close = (refocus: boolean) => { setOpen(false); if (refocus) button.current?.focus(); };
  return (
    <div data-footer-dropdown={id} data-footer-dropdown-kind={kind}
      onBlur={(e) => { if (open && !e.currentTarget.contains(e.relatedTarget as Node | null)) setOpen(false); }}
      onKeyDown={(e) => { if (e.key === "Escape" && open && !isImeComposingEvent(e)) { e.preventDefault(); e.stopPropagation(); close(true); } }}>
      <button ref={button} type="button" aria-haspopup="menu" aria-expanded={open} aria-label={label + ": " + translateTrait(value, t)}
        data-footer-dropdown-button="" data-on={on ? "" : undefined}
        {...(kind === "speed" ? { "data-speed-dropdown": "" } : { "data-option-dropdown": id })}
        onClick={() => setOpen((o) => !o)}
        onKeyDown={(e) => { if ((e.key === "ArrowUp" || e.key === "ArrowDown") && !open) { e.preventDefault(); e.stopPropagation(); setOpen(true); } }}>
        {glyph}<span data-footer-dropdown-value="">{translateTrait(value, t)}</span><CaretGlyph />
      </button>
      {open ? (
        <div data-footer-dropdown-menu="" data-align={align}
          ref={(node) => { node?.querySelector<HTMLButtonElement>('[aria-checked="true"]')?.focus({ preventScroll: true }); }}>
          <ChoiceList label={label} choices={choices} index={index} onDone={() => close(true)} onPick={onPick} />
        </div>
      ) : null}
    </div>
  );
}

/** The circular ∞ (Persistent) button: the opt-in Persistence mode switch, beside the slider or atop the fader. */
export function PersistentButton({ choice, size }: { choice: PersistenceChoice; size: "popover" | "fader" }) {
  const t = useWebT();
  if (!choice.supported) return null;
  const mac = typeof navigator !== "undefined" && isMacPlatform(navigator.platform);
  const hint = t("modelChip.persistent") + " · " + (mac ? "⌘⌥P" : "Ctrl+Alt+P");
  return (
    <HintTooltip label={hint}>
      <button type="button" data-persistence-toggle="panel" data-persistent-button={size}
        aria-label={t("thread.persistence.mode")} aria-description={t("thread.persistence.hint")} aria-pressed={choice.enabled}
        aria-keyshortcuts={mac ? "Meta+Alt+P" : "Control+Alt+P"} disabled={choice.disabled} onClick={choice.toggle}>
        <InfinityGlyph size={size === "popover" ? 15 : 14} />
      </button>
    </HintTooltip>
  );
}

/** The fader's compact level label: the long step names shorten, everything else is the translated step name. */
export function shortEffortLabel(step: EffortStep | undefined, t: ReturnType<typeof useWebT>): string {
  if (!step) return "";
  switch (step.id === ULTRACODE_STEP ? "ultracode" : step.id.toLowerCase()) {
    case "xhigh": return t("modelChip.short.xhigh");
    case "medium": return t("modelChip.short.medium");
    case "minimal": return t("modelChip.short.minimal");
    case "ultracode": return t("modelChip.short.ultracode");
    case "ultrabrowse": return t("modelChip.short.ultrabrowse");
    case PROVIDERS_CHOICE: return t("modelChip.short.auto");
    default: return translateTrait(step.label, t);
  }
}

