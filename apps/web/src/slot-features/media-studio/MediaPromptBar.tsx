// Media Studio prompt bar: the floating single-layer composer at the bottom of the canvas. References, the prompt
// (⌘/Ctrl+Enter generates), a fixed row of option chips that open small menus, and Generate. Shape and resolution share
// one Size chip and one popover whose size never changes with the model (PHIL-04). Without a key for the chosen model it
// offers one action, Connect API key.
import { useEffect, useRef, useState, type ReactNode } from "react";
import { mediaAspect, mediaModelKey, mediaModelRouteKind } from "@goat2/client";
import { useWebT } from "../../i18n/index.ts";
import { modShortcutLabel } from "../../ui-state/shortcuts.ts";
import { observeResize } from "../../uiHelpersEntry.ts";
import { ChevronDownIcon, KeyIcon, RatioGlyph } from "../../media-gen/icons.tsx";
import { HintButton } from "../../media-gen/HintButton.tsx";
import {
  ChoiceChips,
  COUNT_OPTIONS,
  describeSwitchNotice,
  focusPopover,
  MediaProviderMark,
  ModelOptions,
  ModePicker,
  modeLabelKey,
  QualityOptions,
  ReferenceSlots,
  routeShortLabelKey,
  SizeOptions,
  sizeResultText,
  usePopoverDismiss,
} from "./MediaStudioOptions.tsx";
import { formatMediaRatioLabel, mediaQualityLabel, useMediaStudioFocusNonce } from "../../media-gen/studio.ts";
import type { MediaStudioController } from "./useMediaStudioController.ts";

type Menu = "mode" | "model" | "size" | "count" | "length" | "quality" | "add";

const ISSUE_KEYS = {
  needs_source: "mediaGen.issue.needsSource",
  no_model: "mediaGen.issue.noModel",
  too_many_references: "mediaGen.issue.tooManyReferences",
} as const;

/**
 * An option chip the model offers no choices for. It keeps its slot in the chip row, dimmed, showing Auto; it stays
 * focusable (aria-disabled) so its hint and accessible name can say the model sets the value.
 */
function UnavailableChip({ chip, label }: { readonly chip: "size" | "quality" | "length"; readonly label: string }) {
  const t = useWebT();
  const reason = t("mediaGen.studio.setByModel");
  return (
    <HintButton
      type="button"
      className="ms-chip"
      aria-disabled="true"
      aria-label={t("mediaGen.studio.unavailableLabel", { option: label, reason })}
      hint={reason}
      data-media-chip={chip}
      data-media-chip-unavailable=""
    >
      {t("mediaGen.studio.auto")}
    </HintButton>
  );
}

/**
 * Calls update now and whenever the chip row's layout can have changed: the row scrolls or resizes, a chip appears or
 * goes (the model loads), or a chip changes width (a new size label), even while the row's own box keeps its size.
 * Returns the cleanup. Ref callbacks use it, so it never relies on React re-running them.
 */
function watchChipRow(row: HTMLElement, extra: readonly Element[], update: () => void): () => void {
  let stopSizes = () => {};
  const watchSizes = () => {
    stopSizes();
    stopSizes = observeResize([row, ...extra, ...row.children], update);
    update();
  };
  watchSizes();
  row.addEventListener("scroll", update, { passive: true });
  const chips = new MutationObserver(watchSizes);
  chips.observe(row, { childList: true });
  return () => {
    row.removeEventListener("scroll", update);
    chips.disconnect();
    stopSizes();
  };
}

/** Ref callback: the chip row marks the side that has more chips to scroll to, for its edge fade (cleanup on unmount). */
function trackChipOverflow(row: HTMLDivElement | null): (() => void) | undefined {
  if (!row) return undefined;
  return watchChipRow(row, [], () => {
    row.setAttribute("data-overflow-start", row.scrollLeft > 1 ? "true" : "false");
    row.setAttribute("data-overflow-end", row.scrollLeft + row.clientWidth < row.scrollWidth - 1 ? "true" : "false");
  });
}

export function MediaPromptBar({
  studio,
  onConnectKey,
  onPickFromLibrary,
  onAddFile,
  onMask,
  optionsOpen,
  onOpenOptions,
  registerOptionsChip,
}: {
  readonly studio: MediaStudioController;
  readonly onConnectKey: () => void;
  readonly onPickFromLibrary: () => void;
  readonly onAddFile: () => void;
  readonly onMask: (() => void) | undefined;
  /** Set when the frame shows no sidebar: a leading Options chip opens the library filters and create options. */
  readonly onOpenOptions?: (() => void) | undefined;
  readonly optionsOpen?: boolean | undefined;
  readonly registerOptionsChip?: ((el: HTMLButtonElement | null) => void) | undefined;
}) {
  const t = useWebT();
  const { draft, model, options } = studio;
  const [menu, setMenu] = useState<Menu | null>(null);
  const [issue, setIssue] = useState<string | null>(null);
  const [box, setBox] = useState<HTMLDivElement | null>(null);
  const prompt = useRef<HTMLTextAreaElement | null>(null);
  const chips = useRef(new Map<Menu, HTMLElement>());
  const focusNonce = useMediaStudioFocusNonce();

  // ratchet-allow react-effect-hooks -- filling the bar from Edit / Reuse / a starter moves focus into the prompt.
  useEffect(() => {
    if (focusNonce > 0) prompt.current?.focus();
  }, [focusNonce]);

  /** Closes the open menu; focus goes back to the chip that opened it after a pick or Escape. */
  const closeMenu = (returnFocus: boolean) => {
    const opener = menu ? chips.current.get(menu) : undefined;
    setMenu(null);
    if (returnFocus) opener?.focus();
  };
  usePopoverDismiss(menu ? box : null, closeMenu);

  function submit() {
    const code = studio.generate();
    if (code === "empty_prompt") {
      setIssue(null);
      prompt.current?.focus();
      return;
    }
    setIssue(code);
  }

  const chipRef = (m: Menu) => (el: HTMLElement | null) => {
    if (el) chips.current.set(m, el);
    else chips.current.delete(m);
  };
  const toggle = (m: Menu) => {
    // The chip that opens a menu scrolls fully into the chip row first, so the menu opens over it.
    chips.current.get(m)?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
    setMenu((cur) => (cur === m ? null : m));
  };
  /** A click (or Enter) on a single-choice menu closes it; an arrow-key move keeps it open. */
  const picked = (keyboard: boolean) => {
    if (!keyboard) closeMenu(true);
  };
  const isVideo = draft.mode === "video";
  const ratio = options.aspectRatio;
  const issueKey = issue && issue in ISSUE_KEYS ? ISSUE_KEYS[issue as keyof typeof ISSUE_KEYS] : issue ? "mediaGen.issue.generic" : null;
  const maxRefs = Math.max(1, model?.maxReferenceImages ?? 1);
  const durations = model?.durationsSeconds ?? [];
  const duration = options.durationSeconds;
  const sizeLabel = [ratio, options.tier].filter(Boolean).join(" · ");
  const sizeAria = [t("mediaGen.studio.size"), ratio ? formatMediaRatioLabel(ratio, t) : null, options.tier, sizeResultText(studio.expected, t)].filter(Boolean).join(", ");

  const menuBody: ReactNode =
    menu === "mode" ? (
      <ModePicker mode={draft.mode} onChange={(m, keyboard) => { studio.setMode(m); picked(keyboard); }} />
    ) : menu === "model" ? (
      <ModelOptions models={studio.models} activeKey={model ? mediaModelKey(model) : null} onPick={(m, keyboard) => { studio.selectModel(m); picked(keyboard); }} />
    ) : menu === "size" ? (
      <SizeOptions studio={studio} />
    ) : menu === "count" ? (
      <ChoiceChips label={t("mediaGen.studio.count")} options={COUNT_OPTIONS} value={draft.count} format={(n) => "×" + n} onPick={(n, keyboard) => { studio.patch({ count: n }); picked(keyboard); }} />
    ) : menu === "length" ? (
      <ChoiceChips label={t("mediaGen.studio.length")} options={durations} value={duration} format={(s) => t("mediaGen.studio.seconds", { seconds: s })} onPick={(s, keyboard) => { studio.patch({ durationSeconds: s }); picked(keyboard); }} />
    ) : menu === "quality" ? (
      <QualityOptions studio={studio} onPick={(_q, keyboard) => picked(keyboard)} />
    ) : menu === "add" ? (
      <div className="ms-list">
        <button type="button" className="ms-row" onClick={() => { closeMenu(false); onAddFile(); }} data-media-add-upload="">
          <span className="ms-row-label">{t("mediaGen.studio.upload")}</span>
        </button>
        <button type="button" className="ms-row" onClick={() => { closeMenu(false); onPickFromLibrary(); }} data-media-add-library="">
          <span className="ms-row-label">{t("mediaGen.studio.fromLibrary")}</span>
        </button>
      </div>
    ) : null;

  // The notice floats above the bar (it never changes the bar's height) and steps aside while a menu is open there.
  const notice = !issueKey && !menu && studio.notice ? describeSwitchNotice(studio.notice, t) : null;
  /** What Generate still needs, said on hover, on focus and to screen readers while it is dimmed. */
  const blocked = studio.needsKey
    ? t("mediaGen.studio.blockedKey")
    : studio.needsModelSelection || !model || !model.configured
      ? t("mediaGen.studio.blockedModel")
      : draft.prompt.trim().length === 0
        ? t("mediaGen.studio.blockedPrompt")
        : null;
  /**
   * The menu opens above the chip that opened it, kept inside the bar, takes focus once, and follows the chip while the
   * row changes under it (the model loads, the row scrolls). The chip is found in the bar's DOM, not in the chip ref
   * map: React may detach and attach a chip's ref in the same commit that attaches this one. A new render may run it
   * again (cleanup first): placing again is harmless and focus moves only when it is not already inside.
   */
  const placeMenu = (el: HTMLDivElement | null): (() => void) | undefined => {
    if (!el || !box || !menu) return undefined;
    const place = () => {
      const opener = box.querySelector<HTMLElement>('.ms-capsule-foot [data-media-chip="' + (menu === "add" ? "reference" : menu) + '"]') ?? chips.current.get(menu);
      const offset = opener ? opener.getBoundingClientRect().left - box.getBoundingClientRect().left : 0;
      el.style.left = Math.max(0, Math.min(offset, box.clientWidth - el.offsetWidth)) + "px";
    };
    const row = box.querySelector<HTMLElement>(".ms-capsule-chips");
    const stop = row ? watchChipRow(row, [box, el], place) : observeResize([box, el], place);
    place();
    if (!el.contains(document.activeElement)) focusPopover(el);
    return stop;
  };

  return (
    <div className="ms-dock" ref={setBox} data-media-prompt-bar="">
      {menu ? (
        <div key={menu} className="ms-menu" data-media-menu={menu} ref={placeMenu}>
          {menuBody}
        </div>
      ) : null}
      <div className="ms-capsule">
        <div className="ms-capsule-row">
          {draft.mode === "image" && draft.references.length === 0 ? null : (
            <ReferenceSlots
              references={draft.references}
              max={draft.mode === "edit" ? 1 : maxRefs}
              onRemove={studio.removeReference}
              onAdd={() => toggle("add")}
              onMask={onMask}
              hasMask={draft.maskPath !== null}
            />
          )}
          <textarea
            ref={prompt}
            rows={2}
            value={draft.prompt}
            aria-label={t("mediaGen.studio.prompt")}
            placeholder={isVideo ? t("mediaGen.studio.placeholderVideo") : draft.mode === "edit" ? t("mediaGen.studio.placeholderEdit") : t("mediaGen.studio.placeholderImage")}
            data-media-prompt-input=""
            onChange={(e) => { studio.patch({ prompt: e.target.value }); if (issue) setIssue(null); }}
            onKeyDown={(e) => {
              if (e.nativeEvent.isComposing) return;
              if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
                e.preventDefault();
                submit();
              }
            }}
          />
        </div>
        {issueKey ? <div className="ms-hint" role="alert" data-goat-view-enter="">{t(issueKey)}</div> : null}
        {notice ? <div className="ms-hint" role="status" data-media-switch-notice="" data-goat-view-enter="">{notice}</div> : null}
        <div className="ms-capsule-foot">
          {/* Options stays pinned before the scrolling chip row: at narrow widths it is the only way to the filters and More. */}
          {onOpenOptions ? (
              <button
                type="button"
                ref={registerOptionsChip}
                className="ms-chip ms-chip-options"
                aria-haspopup="dialog"
                aria-expanded={optionsOpen === true}
                onClick={() => { closeMenu(false); onOpenOptions(); }}
                data-media-chip="options"
              >
                {t("mediaGen.studio.options")}
                <ChevronDownIcon className="size-3 ms-chip-chevron" />
              </button>
          ) : null}
          <div className="ms-capsule-chips" ref={trackChipOverflow}>
            <button type="button" ref={chipRef("mode")} className="ms-chip" aria-expanded={menu === "mode"} onClick={() => toggle("mode")} data-media-chip="mode">
              {t(modeLabelKey(draft.mode))}
              <ChevronDownIcon className="size-3 ms-chip-chevron" />
            </button>
            {draft.mode === "image" && draft.references.length === 0 ? (
              <button type="button" ref={chipRef("add")} className="ms-chip" aria-expanded={menu === "add"} onClick={() => toggle("add")} data-media-chip="reference">
                {t("mediaGen.studio.reference")}
              </button>
            ) : null}
            {studio.needsKey ? (
              <button type="button" className="ms-chip ms-chip-key" onClick={onConnectKey} data-media-connect-key="">
                <KeyIcon className="size-3.5" />
                {t("mediaGen.studio.connectKey")}
              </button>
            ) : studio.needsModelSelection ? (
              <button type="button" ref={chipRef("model")} className="ms-chip ms-chip-key" aria-expanded={menu === "model"} onClick={() => toggle("model")} data-media-chip="model" data-media-choose-model="">
                <span>{t("mediaGen.studio.chooseModel")}</span>
                <ChevronDownIcon className="size-3 ms-chip-chevron" />
              </button>
            ) : (
              <>
                {model ? (
                  <button type="button" ref={chipRef("model")} className="ms-chip" aria-expanded={menu === "model"} onClick={() => toggle("model")} data-media-chip="model">
                    <MediaProviderMark provider={model.provider} size={12} />
                    <span className="ms-chip-name">{model.displayName}</span>
                    <span className="ms-chip-meta">{t(routeShortLabelKey(mediaModelRouteKind(model)))}</span>
                  </button>
                ) : null}
                {/* Size, quality and count or length keep their slots for every model, so the row never reflows. */}
                {studio.ratios.length > 0 || studio.tiers.length > 0 ? (
                  <button
                    type="button"
                    ref={chipRef("size")}
                    className="ms-chip"
                    aria-expanded={menu === "size"}
                    aria-label={sizeAria}
                    onClick={() => toggle("size")}
                    data-media-chip="size"
                  >
                    <RatioGlyph ratio={mediaAspect(ratio ?? "1:1")} className="size-3.5" />
                    <span className="ms-chip-num">{sizeLabel || t("mediaGen.studio.auto")}</span>
                  </button>
                ) : (
                  <UnavailableChip chip="size" label={t("mediaGen.studio.size")} />
                )}
                {studio.qualities.length > 0 && options.quality ? (
                  <button
                    type="button"
                    ref={chipRef("quality")}
                    className="ms-chip"
                    aria-expanded={menu === "quality"}
                    aria-label={t("mediaGen.studio.qualityValue", { quality: mediaQualityLabel(options.quality, t) })}
                    onClick={() => toggle("quality")}
                    data-media-chip="quality"
                  >
                    {mediaQualityLabel(options.quality, t)}
                  </button>
                ) : (
                  <UnavailableChip chip="quality" label={t("mediaGen.studio.quality")} />
                )}
                {isVideo ? (
                  durations.length > 0 ? (
                    <button type="button" ref={chipRef("length")} className="ms-chip" aria-expanded={menu === "length"} onClick={() => toggle("length")} data-media-chip="length">
                      <span className="ms-chip-num">{t("mediaGen.studio.seconds", { seconds: duration ?? 0 })}</span>
                    </button>
                  ) : (
                    <UnavailableChip chip="length" label={t("mediaGen.studio.length")} />
                  )
                ) : (
                  <button type="button" ref={chipRef("count")} className="ms-chip" aria-expanded={menu === "count"} onClick={() => toggle("count")} data-media-chip="count">
                    <span className="ms-chip-num">×{draft.count}</span>
                  </button>
                )}
              </>
            )}
          </div>
          <HintButton
            type="button"
            className="ms-generate"
            aria-disabled={blocked ? "true" : undefined}
            hint={blocked ?? ""}
            {...(blocked ? { "aria-description": blocked } : {})}
            onClick={() => {
              if (!blocked) submit();
            }}
            data-media-generate=""
          >
            {t("mediaGen.studio.generate")}
            <span className="ms-kbd">{modShortcutLabel("↵")}</span>
          </HintButton>
        </div>
      </div>
    </div>
  );
}
