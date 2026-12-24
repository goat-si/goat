// Media Studio options: the pickers the page's sidebar shows in full and the prompt bar opens as small menus (mode,
// model, size = shape + resolution with one result line, quality, count, length, format, transparent background) plus
// the reference / mask slots. One implementation, two placements. Every radio group moves with the arrow keys; a
// control the model offers no choice for stays in place as quiet text, and says why on hover, on focus and in its label.
import { useEffect, useId, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { ProviderGlyph } from "@goat2/provider-icons";
import {
  groupMediaModelsByRoute,
  isLargeMediaTier,
  MEDIA_STUDIO_MAX_COUNT,
  MEDIA_STUDIO_MODES,
  mediaAspect,
  mediaModelKey,
  mediaModelRouteKind,
  type MediaModelCapability,
  type MediaRouteKind,
  type MediaStudioExpectedOutput,
  type MediaStudioMode,
  type MediaStudioOptionChange,
  type MediaStudioReference,
} from "@goat2/client";
import { useWebT, type WebTranslationKey, type WebTranslationVars } from "../../i18n/index.ts";
import { ChevronDownIcon, CloseSmallIcon, GeminiBrandIcon, MaskBrushIcon, MediaImageIcon, MediaVideoIcon, EditPencilIcon, PlusIcon, RatioGlyph } from "../../media-gen/icons.tsx";
import { HintButton } from "../../media-gen/HintButton.tsx";
import { formatMediaRatioLabel, formatMediaSizeLabel, mediaFormatLabel, mediaQualityLabel } from "../../media-gen/studio.ts";
import { useMediaFileSrc } from "../../media-gen/useMediaFileSrc.ts";
import { observeResize } from "../../uiHelpersEntry.ts";
import type { MediaStudioController, MediaStudioSwitchNotice } from "./useMediaStudioController.ts";

type T = (key: WebTranslationKey, vars?: WebTranslationVars) => string;

const PROVIDER_DRIVER: Record<string, string> = {
  openai: "codex",
  codex_cli: "codex",
  antigravity_cli: "antigravity",
  grok_cli: "grok",
  xai: "grok",
};

export function MediaProviderMark({ provider, size = 13 }: { readonly provider: string; readonly size?: number }) {
  if (provider === "google") {
    return <GeminiBrandIcon size={size} />;
  }
  const driver = PROVIDER_DRIVER[provider];
  return driver ? <ProviderGlyph driver={driver} size={size} /> : <MediaImageIcon className="size-3.5" />;
}

export function routeGroupLabelKey(routeKind: MediaRouteKind) {
  if (routeKind === "byos_cli") return "mediaGen.route.byosCli" as const;
  return "mediaGen.route.byok" as const;
}

export function routeShortLabelKey(routeKind: MediaRouteKind) {
  if (routeKind === "byos_cli") return "mediaGen.route.shortCli" as const;
  return "mediaGen.route.shortApi" as const;
}

export function modeLabelKey(mode: MediaStudioMode) {
  return mode === "video" ? ("mediaGen.mode.video" as const) : mode === "edit" ? ("mediaGen.mode.edit" as const) : ("mediaGen.mode.image" as const);
}

/** A pick from a radio group; `keyboard` is true for an arrow-key move (a menu stays open for those). */
export type OptionPick<V> = (value: V, keyboard: boolean) => void;

const STEP: Readonly<Record<string, number>> = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 };

/** Arrow keys (and Home / End) move the choice inside one radio group and keep focus on the chosen radio. */
export function radioGroupKeys<V>(options: ReadonlyArray<V>, value: V | null, onPick: OptionPick<V>) {
  return (event: KeyboardEvent<HTMLElement>) => {
    if (options.length === 0) return;
    const current = options.findIndex((o) => o === value);
    let next: number;
    const step = STEP[event.key];
    if (step !== undefined) next = current < 0 ? 0 : (current + step + options.length) % options.length;
    else if (event.key === "Home") next = 0;
    else if (event.key === "End") next = options.length - 1;
    else return;
    event.preventDefault();
    const option = options[next];
    if (option === undefined) return;
    onPick(option, true);
    event.currentTarget.querySelectorAll<HTMLElement>('[role="radio"]')[next]?.focus();
  };
}

/** Roving tab stop: the chosen radio (or the first when none is) is the group's one Tab stop. */
function tabStop(checked: boolean, index: number, anyChecked: boolean): number {
  return checked || (!anyChecked && index === 0) ? 0 : -1;
}

/**
 * An open popover closes on an outside press (focus stays put) or Escape (focus goes back to its trigger). With
 * `nested`, Escape is left to an open inner popover matching it (the sheet's model picker closes first).
 */
export function usePopoverDismiss(box: HTMLElement | null, onClose: (returnFocus: boolean) => void, nested?: string): void {
  // ratchet-allow react-effect-hooks -- an open option popover closes on an outside press or Escape.
  useEffect(() => {
    if (!box) return;
    function onDown(event: PointerEvent) {
      if (box && !box.contains(event.target as Node)) onClose(false);
    }
    function onKey(event: globalThis.KeyboardEvent) {
      if (event.key === "Escape") {
        if (nested && box?.querySelector(nested)) return;
        event.stopPropagation();
        onClose(true);
      }
    }
    document.addEventListener("pointerdown", onDown, true);
    document.addEventListener("keydown", onKey, true);
    return () => {
      document.removeEventListener("pointerdown", onDown, true);
      document.removeEventListener("keydown", onKey, true);
    };
  }, [box, onClose, nested]);
}

/**
 * The studio's options when the frame shows no sidebar (narrow windows, or the sidebar closed): the same library
 * filters and create options in one opaque sheet over the stage, opened from the prompt bar. Escape, the backdrop or
 * Close dismiss it; focus goes back to the chip that opened it.
 */
export function OptionsSheet({ label, onClose, children }: { readonly label: string; readonly onClose: (returnFocus: boolean) => void; readonly children: ReactNode }) {
  const t = useWebT();
  const [box, setBox] = useState<HTMLDivElement | null>(null);
  usePopoverDismiss(box, onClose, ".ms-menu");
  return (
    <>
      <div className="ms-sheet-scrim" aria-hidden="true" data-media-options-scrim="" />
      <div
        className="ms-sheet"
        role="dialog"
        aria-modal="true"
        aria-label={label}
        data-media-options-sheet=""
        ref={(el) => {
          setBox(el);
          if (el && !el.contains(document.activeElement)) focusPopover(el);
        }}
      >
        <div className="ms-sheet-head">
          <span className="ms-side-title">{label}</span>
          <button type="button" className="ms-sheet-close" aria-label={t("mediaGen.lightbox.close")} onClick={() => onClose(true)} data-media-options-close="">
            <CloseSmallIcon className="size-3.5" />
          </button>
        </div>
        {children}
      </div>
    </>
  );
}

/** Moves focus into a popover that just opened: its chosen radio, else its first control. */
export function focusPopover(menu: HTMLElement | null): void {
  const target =
    menu?.querySelector<HTMLElement>('[role="radio"][aria-checked="true"]') ??
    menu?.querySelector<HTMLElement>('[role="radio"]:not([aria-disabled="true"]), button:not([aria-disabled="true"])');
  // Focus never scrolls the page or the sidebar behind the popover.
  target?.focus({ preventScroll: true });
}

function ModeIcon({ mode }: { readonly mode: MediaStudioMode }) {
  if (mode === "video") return <MediaVideoIcon className="size-3.5" />;
  if (mode === "edit") return <EditPencilIcon className="size-3.5" />;
  return <MediaImageIcon className="size-3.5" />;
}

/**
 * Ref callback: when a label too long for three equal segments (German Bearbeiten) would overflow, the group gets
 * data-compact and all three drop their icon together; it comes back once the group is wide enough again.
 */
function fitModeSegments(group: HTMLDivElement | null): (() => void) | undefined {
  if (!group) return undefined;
  let needed = 0;
  const check = () => {
    if (group.getAttribute("data-compact") !== "true") {
      if (group.scrollWidth > group.clientWidth + 1) {
        needed = group.scrollWidth;
        group.setAttribute("data-compact", "true");
      }
    } else if (needed > 0 && group.clientWidth >= needed) {
      group.removeAttribute("data-compact");
    }
  };
  check();
  // The segments too: the chosen label is heavier, so a pick can widen a segment while the group keeps its width.
  return observeResize([group, ...group.children], check);
}

export function ModePicker({ mode, onChange }: { readonly mode: MediaStudioMode; readonly onChange: OptionPick<MediaStudioMode> }) {
  const t = useWebT();
  return (
    <div
      ref={fitModeSegments}
      className="goat2-segmented"
      data-fill=""
      role="radiogroup"
      aria-label={t("mediaGen.studio.mode")}
      data-media-mode-picker=""
      onKeyDown={radioGroupKeys(MEDIA_STUDIO_MODES, mode, onChange)}
    >
      {MEDIA_STUDIO_MODES.map((m, i) => (
        <button
          key={m}
          type="button"
          role="radio"
          aria-checked={mode === m}
          tabIndex={tabStop(mode === m, i, true)}
          className="goat2-segment"
          data-media-mode={m}
          onClick={() => onChange(m, false)}
        >
          <ModeIcon mode={m} />
          {t(modeLabelKey(m))}
        </button>
      ))}
    </div>
  );
}

export function ModelOptions({
  models,
  activeKey,
  onPick,
}: {
  readonly models: ReadonlyArray<MediaModelCapability>;
  readonly activeKey: string | null;
  readonly onPick: OptionPick<MediaModelCapability>;
}) {
  const t = useWebT();
  const configured = models.filter((m) => m.configured);
  const groups = groupMediaModelsByRoute(configured);
  const ordered = groups.flatMap((g) => g.models);
  const active = ordered.find((m) => mediaModelKey(m) === activeKey) ?? null;
  return (
    <div role="radiogroup" aria-label={t("mediaGen.studio.model")} className="ms-list" data-media-model-picker="" onKeyDown={radioGroupKeys(ordered, active, onPick)}>
      {groups.map((group) => (
        <div key={group.routeKind} className="ms-group" data-media-route-group={group.routeKind}>
          <div className="ms-group-label">{t(routeGroupLabelKey(group.routeKind))}</div>
          {group.models.map((m) => {
            const key = mediaModelKey(m);
            const routeKind = mediaModelRouteKind(m);
            return (
              <button
                key={key}
                type="button"
                role="radio"
                aria-checked={key === activeKey}
                tabIndex={tabStop(key === activeKey, ordered.indexOf(m), active !== null)}
                className="ms-row"
                data-media-model={m.modelId}
                data-media-provider={m.provider}
                data-media-route-kind={routeKind}
                onClick={() => onPick(m, false)}
              >
                <MediaProviderMark provider={m.provider} />
                <span className="ms-row-label">{m.displayName}</span>
                <span className="ms-row-meta">{t(routeShortLabelKey(routeKind))}</span>
              </button>
            );
          })}
        </div>
      ))}
    </div>
  );
}

/**
 * The sidebar's model control: one row with the chosen model that opens the grouped list in a popover, so a long
 * model list never pushes Size and the options below it off a laptop screen.
 */
export function ModelPicker({
  models,
  model,
  needsSelection,
  onPick,
}: {
  readonly models: ReadonlyArray<MediaModelCapability>;
  readonly model: MediaModelCapability | null;
  readonly needsSelection: boolean;
  readonly onPick: (model: MediaModelCapability) => void;
}) {
  const t = useWebT();
  const [open, setOpen] = useState(false);
  const [box, setBox] = useState<HTMLDivElement | null>(null);
  const trigger = useRef<HTMLButtonElement | null>(null);
  const menuId = useId();
  /** The sidebar keeps the scroll position it had before the list opened. */
  const scrollBefore = useRef<number | null>(null);
  const close = (returnFocus: boolean) => {
    setOpen(false);
    if (returnFocus) trigger.current?.focus({ preventScroll: true });
    const side = trigger.current?.closest<HTMLElement>(".ms-side");
    if (side && scrollBefore.current !== null) side.scrollTop = scrollBefore.current;
    scrollBefore.current = null;
  };
  usePopoverDismiss(open ? box : null, close);
  const shown = needsSelection ? null : model;
  return (
    <div className="ms-picker" ref={setBox} data-media-model-control="">
      <button
        ref={trigger}
        type="button"
        className="ms-row ms-picker-trigger"
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-controls={open ? menuId : undefined}
        aria-label={shown ? t("mediaGen.studio.modelValue", { model: shown.displayName }) : t("mediaGen.studio.chooseModel")}
        data-media-model-open=""
        onClick={() => {
          if (open) {
            close(false);
            return;
          }
          scrollBefore.current = trigger.current?.closest<HTMLElement>(".ms-side")?.scrollTop ?? null;
          setOpen(true);
        }}
      >
        {shown ? <MediaProviderMark provider={shown.provider} /> : null}
        <span className="ms-row-label">{shown ? shown.displayName : t("mediaGen.studio.chooseModel")}</span>
        {shown ? <span className="ms-row-meta">{t(routeShortLabelKey(mediaModelRouteKind(shown)))}</span> : null}
        <ChevronDownIcon className="size-3 ms-chip-chevron" />
      </button>
      {open ? (
        <div id={menuId} className="ms-menu ms-picker-menu" role="dialog" aria-label={t("mediaGen.studio.model")} ref={focusPopover}>
          <ModelOptions
            models={models}
            activeKey={shown ? mediaModelKey(shown) : null}
            onPick={(m, keyboard) => {
              onPick(m);
              if (!keyboard) close(true);
            }}
          />
        </div>
      ) : null}
    </div>
  );
}

export function RatioOptions({
  ratios,
  value,
  onPick,
}: {
  readonly ratios: ReadonlyArray<string>;
  readonly value: string | null;
  readonly onPick: OptionPick<string>;
}) {
  const t = useWebT();
  if (ratios.length === 0) return <UnavailableOption label={t("mediaGen.studio.shape")} />;
  const anyChecked = value !== null && ratios.includes(value);
  return (
    <div className="goat2-segmented ms-ratios" role="radiogroup" aria-label={t("mediaGen.studio.shape")} data-media-ratio-picker="" onKeyDown={radioGroupKeys(ratios, value, onPick)}>
      {ratios.map((r, i) => (
        <button
          key={r}
          type="button"
          role="radio"
          aria-checked={value === r}
          tabIndex={tabStop(value === r, i, anyChecked)}
          aria-label={formatMediaRatioLabel(r, t)}
          className="goat2-segment ms-ratio"
          data-media-ratio={r}
          onClick={() => onPick(r, false)}
        >
          <RatioGlyph ratio={mediaAspect(r)} className="size-4" />
          {r}
        </button>
      ))}
    </div>
  );
}

export function ChoiceChips<V extends string | number>({
  label,
  options,
  value,
  format,
  hint,
  nameHint,
  onPick,
  name,
  unavailableReason,
}: {
  readonly label: string;
  readonly options: ReadonlyArray<V>;
  readonly value: V | null;
  readonly format?: (option: V) => ReactNode;
  /** A per-option note read on focus (aria-description), e.g. that 4K takes longer. */
  readonly hint?: (option: V) => string | null;
  /** A one-word note shown on hover and focus and read as part of the option's name, e.g. Low "Faster". */
  readonly nameHint?: (option: V) => string | null;
  readonly onPick: OptionPick<V>;
  readonly name?: string;
  /** Why the model offers no choice here (defaults to "Set by the model"). */
  readonly unavailableReason?: string | undefined;
}) {
  if (options.length === 0) return <UnavailableOption label={label} reason={unavailableReason} />;
  const anyChecked = value !== null && options.includes(value);
  return (
    <div className="goat2-segmented ms-choice" data-fill="auto" role="radiogroup" aria-label={label} data-media-choice={name} onKeyDown={radioGroupKeys(options, value, onPick)}>
      {options.map((o, i) => {
        const note = hint?.(o) ?? null;
        const short = nameHint?.(o) ?? null;
        const shown = format ? format(o) : String(o);
        if (short) {
          return (
            <HintButton
              key={String(o)}
              hint={short}
              type="button"
              role="radio"
              aria-checked={value === o}
              aria-label={(typeof shown === "string" ? shown : String(o)) + ", " + short}
              tabIndex={tabStop(value === o, i, anyChecked)}
              className="goat2-segment"
              data-media-choice-value={String(o)}
              {...(note ? { "aria-description": note } : {})}
              onClick={() => onPick(o, false)}
            >
              {shown}
            </HintButton>
          );
        }
        return (
          <button
            key={String(o)}
            type="button"
            role="radio"
            aria-checked={value === o}
            tabIndex={tabStop(value === o, i, anyChecked)}
            className="goat2-segment"
            data-media-choice-value={String(o)}
            {...(note ? { "aria-description": note } : {})}
            onClick={() => onPick(o, false)}
          >
            {format ? format(o) : String(o)}
          </button>
        );
      })}
    </div>
  );
}

export const COUNT_OPTIONS: ReadonlyArray<number> = Array.from({ length: MEDIA_STUDIO_MAX_COUNT }, (_, i) => i + 1);

/**
 * A picker the chosen model offers no choices for keeps its place: the quiet word Auto, which says the model sets it
 * on hover, on focus and in its accessible name, so the options column does not jump when the model changes.
 */
export function UnavailableOption({ label, reason }: { readonly label: string; readonly reason?: string | undefined }) {
  const t = useWebT();
  const why = reason ?? t("mediaGen.studio.setByModel");
  return (
    <div role="group" aria-label={label} data-media-option-unavailable="">
      <HintButton type="button" className="ms-option-fact" aria-disabled="true" aria-label={t("mediaGen.studio.unavailableLabel", { option: label, reason: why })} hint={why}>
        {t("mediaGen.studio.auto")}
      </HintButton>
    </div>
  );
}

/** "1536 × 1024", "About 1536 × 1024" for a target the host asks for, or that the model decides. */
export function sizeResultText(expected: MediaStudioExpectedOutput, t: T): string {
  if (expected.modelDecides || expected.width === null || expected.height === null) return t("mediaGen.studio.sizeByModel");
  return formatMediaSizeLabel(expected.width, expected.height, expected.approximate, t);
}

export function SizeResult({ expected }: { readonly expected: MediaStudioExpectedOutput }) {
  const t = useWebT();
  const large = isLargeMediaTier(expected.tier);
  return (
    <div className="ms-size-result" data-media-size-result="" aria-live="polite">
      <span className="ms-size-value" data-media-size-known={expected.modelDecides ? undefined : ""}>
        {sizeResultText(expected, t)}
      </span>
      {large ? (
        <span className="ms-size-note" data-media-large-note="">
          {t("mediaGen.studio.largeNote")}
        </span>
      ) : null}
    </div>
  );
}

/** Size is one decision: Shape plus Resolution, with the result line under both. */
export function SizeOptions({ studio, onPicked }: { readonly studio: MediaStudioController; readonly onPicked?: (() => void) | undefined }) {
  const t = useWebT();
  return (
    <div className="ms-size" data-media-size="">
      <div className="ms-size-group" data-media-size-part="shape">
        <span className="ms-size-label">{t("mediaGen.studio.shape")}</span>
        <RatioOptions
          ratios={studio.ratios}
          value={studio.options.aspectRatio}
          onPick={(r) => {
            studio.setShape(r);
            onPicked?.();
          }}
        />
      </div>
      <div className="ms-size-group" data-media-size-part="resolution">
        <span className="ms-size-label">{t("mediaGen.studio.resolution")}</span>
        <ChoiceChips
          name="resolution"
          label={t("mediaGen.studio.resolution")}
          options={studio.tiers}
          value={studio.options.tier}
          hint={(tier) => (isLargeMediaTier(tier) ? t("mediaGen.studio.largeNote") : null)}
          unavailableReason={studio.shapeSetsSize ? t("mediaGen.studio.shapeSetsSize") : undefined}
          onPick={(tier) => {
            studio.setTier(tier);
            onPicked?.();
          }}
        />
      </div>
      <SizeResult expected={studio.expected} />
    </div>
  );
}

export function QualityOptions({ studio, onPick }: { readonly studio: MediaStudioController; readonly onPick?: OptionPick<string> | undefined }) {
  const t = useWebT();
  return (
    <ChoiceChips
      name="quality"
      label={t("mediaGen.studio.quality")}
      options={studio.qualities}
      value={studio.options.quality}
      format={(q) => mediaQualityLabel(q, t)}
      nameHint={(q) => mediaQualityHint(q, t)}
      onPick={(q, keyboard) => {
        studio.setQuality(q);
        onPick?.(q, keyboard);
      }}
    />
  );
}

/** What each rendering effort trades, in one word (ima2-gen parity, ledger row 3); Auto says the model chooses. */
export function mediaQualityHint(quality: string, t: T): string | null {
  switch (quality.toLowerCase()) {
    case "auto":
      return t("mediaGen.studio.setByModel");
    case "low":
      return t("mediaGen.quality.hintLow");
    case "medium":
    case "standard":
      return t("mediaGen.quality.hintMedium");
    case "high":
    case "hd":
      return t("mediaGen.quality.hintHigh");
    default:
      return null;
  }
}

/** Format and Transparent background: one chip grammar (PHIL-05), the toggle is a segment that is pressed or not. */
export function FormatOptions({ studio }: { readonly studio: MediaStudioController }) {
  const t = useWebT();
  const transparentLabel = t("mediaGen.studio.transparent");
  return (
    <div className="ms-more-body">
      <span className="ms-size-label">{t("mediaGen.studio.format")}</span>
      <ChoiceChips
        name="format"
        label={t("mediaGen.studio.format")}
        options={studio.formats}
        value={studio.options.outputFormat}
        format={(f) => mediaFormatLabel(f)}
        onPick={(f) => studio.setFormat(f)}
      />
      <div data-media-transparent-row="">
        {studio.supportsTransparent ? (
          <div className="goat2-segmented">
            <button
              type="button"
              className="goat2-segment"
              aria-pressed={studio.options.transparentBackground}
              data-media-transparent=""
              onClick={() => studio.setTransparent(!studio.options.transparentBackground)}
            >
              {transparentLabel}
            </button>
          </div>
        ) : (
          <HintButton
            type="button"
            className="ms-option-fact"
            aria-disabled="true"
            aria-label={t("mediaGen.studio.unavailableLabel", { option: transparentLabel, reason: t("mediaGen.studio.notOffered") })}
            hint={t("mediaGen.studio.notOffered")}
            data-media-transparent=""
            data-media-option-unavailable=""
          >
            {transparentLabel}
          </HintButton>
        )}
      </div>
    </div>
  );
}

/** The sidebar's More: Format and Transparent background, closed by default; the header names only what differs. */
export function MoreOptions({ studio }: { readonly studio: MediaStudioController }) {
  const t = useWebT();
  const [open, setOpen] = useState(false);
  const bodyId = useId();
  const changed: string[] = [];
  const format = studio.options.outputFormat;
  // Only a format the person picked and the model runs: a kept value the model does not list never shows here.
  if (format && studio.draft.outputFormat?.toLowerCase() === format.toLowerCase() && format.toLowerCase() !== "png") changed.push(mediaFormatLabel(format));
  if (studio.options.transparentBackground) changed.push(t("mediaGen.studio.transparentShort"));
  return (
    <div className="ms-side-section" data-media-side-section="more">
      <button type="button" className="ms-row ms-more" aria-expanded={open} aria-controls={bodyId} onClick={() => setOpen((cur) => !cur)} data-media-more="">
        <span className="ms-row-label">{t("mediaGen.studio.more")}</span>
        {changed.length > 0 ? <span className="ms-row-meta">{changed.join(" · ")}</span> : null}
        <ChevronDownIcon className="size-3 ms-chip-chevron" />
      </button>
      {open ? (
        <div id={bodyId}>
          <FormatOptions studio={studio} />
        </div>
      ) : null}
    </div>
  );
}

/** A whole sentence per option, so no language has to glue a label to a verb (N1). */
const BY_MODEL: Readonly<Record<Exclude<MediaStudioOptionChange["field"], "transparentBackground">, WebTranslationKey>> = {
  aspectRatio: "mediaGen.change.byModelRatio",
  resolution: "mediaGen.change.byModelResolution",
  quality: "mediaGen.change.byModelQuality",
  outputFormat: "mediaGen.change.byModelFormat",
  durationSeconds: "mediaGen.change.byModelLength",
};

const CHANGE_LABEL: Readonly<Record<MediaStudioOptionChange["field"], WebTranslationKey>> = {
  aspectRatio: "mediaGen.studio.shape",
  resolution: "mediaGen.studio.resolution",
  quality: "mediaGen.studio.quality",
  outputFormat: "mediaGen.studio.format",
  transparentBackground: "mediaGen.studio.transparent",
  durationSeconds: "mediaGen.studio.length",
};

function changeValue(change: MediaStudioOptionChange, value: string | number | boolean, t: T): string {
  if (change.field === "quality") return mediaQualityLabel(String(value), t);
  if (change.field === "outputFormat") return mediaFormatLabel(String(value));
  if (change.field === "durationSeconds") return t("mediaGen.studio.seconds", { seconds: String(value) });
  return String(value);
}

/** One quiet line naming what a model switch changed: "For Grok Imagine: Resolution 4K → 2k · Shape 21:9 → 16:9". */
export function describeSwitchNotice(notice: MediaStudioSwitchNotice, t: T): string {
  const parts = notice.changes.map((change) => {
    if (change.field === "transparentBackground") return t("mediaGen.change.transparentOff");
    if (change.to === null) return t(BY_MODEL[change.field]);
    const option = t(CHANGE_LABEL[change.field]);
    return t("mediaGen.change.value", { option, from: changeValue(change, change.from, t), to: changeValue(change, change.to, t) });
  });
  return t("mediaGen.change.line", { model: notice.modelName, changes: parts.join(" · ") });
}

function ReferenceThumb({ reference, onRemove }: { readonly reference: MediaStudioReference; readonly onRemove: () => void }) {
  const t = useWebT();
  const remote = reference.previewUrl?.startsWith("/api/") ? reference.previewUrl : null;
  const fetched = useMediaFileSrc(remote);
  const src = remote ? fetched : (reference.previewUrl ?? null);
  return (
    <span className="ms-ref" data-media-reference={reference.path}>
      {src ? <img src={src} alt="" /> : <MediaImageIcon className="size-4" />}
      <button type="button" className="ms-ref-remove" aria-label={t("mediaGen.studio.removeReference")} onClick={onRemove}>
        <CloseSmallIcon className="size-2.5" />
      </button>
    </span>
  );
}

export function ReferenceSlots({
  references,
  max,
  onRemove,
  onAdd,
  onMask,
  hasMask,
}: {
  readonly references: ReadonlyArray<MediaStudioReference>;
  readonly max: number;
  readonly onRemove: (path: string) => void;
  readonly onAdd: () => void;
  /** Edit mode on a model that takes a mask: paint one on the source. */
  readonly onMask?: (() => void) | undefined;
  readonly hasMask?: boolean | undefined;
}) {
  const t = useWebT();
  return (
    <div className="ms-refs" data-media-references="">
      {references.map((r) => (
        <ReferenceThumb key={r.path} reference={r} onRemove={() => onRemove(r.path)} />
      ))}
      {references.length < max ? (
        <HintButton type="button" className="ms-ref-add" aria-label={t("mediaGen.studio.addReference")} hint={t("mediaGen.studio.addReference")} onClick={onAdd} data-media-add-reference="">
          <PlusIcon className="size-4" />
        </HintButton>
      ) : null}
      {onMask ? (
        <HintButton
          type="button"
          className="ms-ref-add"
          aria-pressed={hasMask === true}
          aria-label={t("mediaGen.studio.mask")}
          hint={t("mediaGen.studio.mask")}
          onClick={onMask}
          data-media-mask=""
        >
          <MaskBrushIcon className="size-4" />
        </HintButton>
      ) : null}
    </div>
  );
}
