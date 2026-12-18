// Media Studio prompt bar: the floating single-layer composer at the bottom of the canvas. References, the prompt
// (⌘/Ctrl+Enter generates), summary chips that open small option menus, and Generate. Without a key for the chosen
// model it offers one action, Connect API key.
import { useEffect, useRef, useState, type ReactNode } from "react";
import { mediaAspect, mediaModelKey, mediaModelRouteKind } from "@goat2/client";
import { useWebT } from "../../i18n/index.ts";
import { modShortcutLabel } from "../../ui-state/shortcuts.ts";
import { ChevronDownIcon, KeyIcon, RatioGlyph, SparkleIcon } from "../../media-gen/icons.tsx";
import { HintButton } from "../../media-gen/HintButton.tsx";
import {
  ChoiceChips,
  COUNT_OPTIONS,
  MediaProviderMark,
  ModelOptions,
  ModePicker,
  modeLabelKey,
  RatioOptions,
  ReferenceSlots,
  routeShortLabelKey,
} from "./MediaStudioOptions.tsx";
import { formatMediaRatioLabel, useMediaStudioFocusNonce } from "../../media-gen/studio.ts";
import type { MediaStudioController } from "./useMediaStudioController.ts";

type Menu = "mode" | "model" | "ratio" | "count" | "length" | "quality" | "add";

const ISSUE_KEYS = {
  needs_source: "mediaGen.issue.needsSource",
  no_model: "mediaGen.issue.noModel",
  too_many_references: "mediaGen.issue.tooManyReferences",
} as const;

/**
 * An option chip the model offers no choices for. It keeps its slot in the chip row, dimmed, showing Auto; it stays
 * focusable (aria-disabled) so its hint can say the model sets the value.
 */
function UnavailableChip({ chip, label }: { readonly chip: "ratio" | "quality" | "length"; readonly label: string }) {
  const t = useWebT();
  return (
    <HintButton
      type="button"
      className="ms-chip"
      aria-disabled="true"
      aria-label={`${label}: ${t("mediaGen.studio.auto")}`}
      hint={t("mediaGen.studio.setByModel")}
      data-media-chip={chip}
      data-media-chip-unavailable=""
    >
      {t("mediaGen.studio.auto")}
    </HintButton>
  );
}

export function MediaPromptBar({
  studio,
  onConnectKey,
  onPickFromLibrary,
  onAddFile,
  onMask,
}: {
  readonly studio: MediaStudioController;
  readonly onConnectKey: () => void;
  readonly onPickFromLibrary: () => void;
  readonly onAddFile: () => void;
  readonly onMask: (() => void) | undefined;
}) {
  const t = useWebT();
  const { draft, model } = studio;
  const [menu, setMenu] = useState<Menu | null>(null);
  const [issue, setIssue] = useState<string | null>(null);
  const [box, setBox] = useState<HTMLDivElement | null>(null);
  const prompt = useRef<HTMLTextAreaElement | null>(null);
  const focusNonce = useMediaStudioFocusNonce();

  // ratchet-allow react-effect-hooks -- filling the bar from Edit / Reuse / a starter moves focus into the prompt.
  useEffect(() => {
    if (focusNonce > 0) prompt.current?.focus();
  }, [focusNonce]);

  // ratchet-allow react-effect-hooks -- an open option menu closes on an outside press or Escape.
  useEffect(() => {
    if (!menu || !box) return;
    function onDown(event: PointerEvent) {
      if (box && !box.contains(event.target as Node)) setMenu(null);
    }
    function onKey(event: KeyboardEvent) {
      if (event.key === "Escape") {
        event.stopPropagation();
        setMenu(null);
      }
    }
    document.addEventListener("pointerdown", onDown, true);
    document.addEventListener("keydown", onKey, true);
    return () => {
      document.removeEventListener("pointerdown", onDown, true);
      document.removeEventListener("keydown", onKey, true);
    };
  }, [menu, box]);

  function submit() {
    const code = studio.generate();
    if (code === "empty_prompt") {
      setIssue(null);
      prompt.current?.focus();
      return;
    }
    setIssue(code);
  }

  const toggle = (m: Menu) => setMenu((cur) => (cur === m ? null : m));
  const isVideo = draft.mode === "video";
  const ratio = draft.aspectRatio && studio.ratios.includes(draft.aspectRatio) ? draft.aspectRatio : null;
  const issueKey = issue && issue in ISSUE_KEYS ? ISSUE_KEYS[issue as keyof typeof ISSUE_KEYS] : issue ? "mediaGen.issue.generic" : null;
  const maxRefs = Math.max(1, model?.maxReferenceImages ?? 1);
  const resolutions = model?.resolutions ?? [];
  const durations = model?.durationsSeconds ?? [];
  const duration = draft.durationSeconds ?? durations[0] ?? null;

  const menuBody: ReactNode =
    menu === "mode" ? (
      <ModePicker mode={draft.mode} onChange={(m) => { studio.setMode(m); setMenu(null); }} />
    ) : menu === "model" ? (
      <ModelOptions models={studio.models} activeKey={model ? mediaModelKey(model) : null} onPick={(m) => { studio.selectModel(m); setMenu(null); }} />
    ) : menu === "ratio" ? (
      <RatioOptions ratios={studio.ratios} value={ratio} onPick={(r) => { studio.patch({ aspectRatio: r }); setMenu(null); }} />
    ) : menu === "count" ? (
      <ChoiceChips label={t("mediaGen.studio.count")} options={COUNT_OPTIONS} value={draft.count} format={(n) => `×${n}`} onPick={(n) => { studio.patch({ count: n }); setMenu(null); }} />
    ) : menu === "length" ? (
      <ChoiceChips label={t("mediaGen.studio.length")} options={durations} value={duration} format={(s) => `${s}s`} onPick={(s) => { studio.patch({ durationSeconds: s }); setMenu(null); }} />
    ) : menu === "quality" ? (
      <ChoiceChips label={t("mediaGen.studio.quality")} options={resolutions} value={draft.resolution} onPick={(r) => { studio.patch({ resolution: r }); setMenu(null); }} />
    ) : menu === "add" ? (
      <div className="ms-list">
        <button type="button" className="ms-row" onClick={() => { setMenu(null); onAddFile(); }} data-media-add-upload="">
          <span className="ms-row-label">{t("mediaGen.studio.upload")}</span>
        </button>
        <button type="button" className="ms-row" onClick={() => { setMenu(null); onPickFromLibrary(); }} data-media-add-library="">
          <span className="ms-row-label">{t("mediaGen.studio.fromLibrary")}</span>
        </button>
      </div>
    ) : null;

  return (
    <div className="ms-dock" ref={setBox} data-media-prompt-bar="">
      {menu ? <div className="ms-menu" style={{ left: 0 }}>{menuBody}</div> : null}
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
        <div className="ms-capsule-foot">
          <div className="ms-capsule-chips">
            <button type="button" className="ms-chip" aria-expanded={menu === "mode"} onClick={() => toggle("mode")} data-media-chip="mode">
              {t(modeLabelKey(draft.mode))}
              <ChevronDownIcon className="size-3 ms-chip-chevron" />
            </button>
            {draft.mode === "image" && draft.references.length === 0 ? (
              <button type="button" className="ms-chip" aria-expanded={menu === "add"} onClick={() => toggle("add")} data-media-chip="reference">
                {t("mediaGen.studio.reference")}
              </button>
            ) : null}
            {studio.needsKey ? (
              <button type="button" className="ms-chip ms-chip-key" onClick={onConnectKey} data-media-connect-key="">
                <KeyIcon className="size-3.5" />
                {t("mediaGen.studio.connectKey")}
              </button>
            ) : studio.needsModelSelection ? (
              <button type="button" className="ms-chip ms-chip-key" aria-expanded={menu === "model"} onClick={() => toggle("model")} data-media-chip="model" data-media-choose-model="">
                <span>{t("mediaGen.studio.chooseModel")}</span>
                <ChevronDownIcon className="size-3 ms-chip-chevron" />
              </button>
            ) : (
              <>
                {model ? (
                  <button type="button" className="ms-chip" aria-expanded={menu === "model"} onClick={() => toggle("model")} data-media-chip="model">
                    <MediaProviderMark provider={model.provider} size={12} />
                    <span>{model.displayName}</span>
                    <span className="ms-chip-meta">{t(routeShortLabelKey(mediaModelRouteKind(model)))}</span>
                  </button>
                ) : null}
                {/* Ratio, quality and count or length keep their slots for every model, so the row never reflows. */}
                {studio.ratios.length > 0 ? (
                  <button
                    type="button"
                    className="ms-chip"
                    aria-expanded={menu === "ratio"}
                    aria-label={ratio ? formatMediaRatioLabel(ratio, t) : t("mediaGen.studio.ratio")}
                    onClick={() => toggle("ratio")}
                    data-media-chip="ratio"
                  >
                    <RatioGlyph ratio={mediaAspect(ratio ?? "1:1")} className="size-3.5" />
                    {ratio ?? t("mediaGen.studio.auto")}
                  </button>
                ) : (
                  <UnavailableChip chip="ratio" label={t("mediaGen.studio.ratio")} />
                )}
                {resolutions.length > 0 ? (
                  <button type="button" className="ms-chip" aria-expanded={menu === "quality"} onClick={() => toggle("quality")} data-media-chip="quality">
                    {draft.resolution ?? t("mediaGen.studio.auto")}
                  </button>
                ) : (
                  <UnavailableChip chip="quality" label={t("mediaGen.studio.quality")} />
                )}
                {isVideo ? (
                  durations.length > 0 ? (
                    <button type="button" className="ms-chip" aria-expanded={menu === "length"} onClick={() => toggle("length")} data-media-chip="length">
                      {duration}s
                    </button>
                  ) : (
                    <UnavailableChip chip="length" label={t("mediaGen.studio.length")} />
                  )
                ) : (
                  <button type="button" className="ms-chip" aria-expanded={menu === "count"} onClick={() => toggle("count")} data-media-chip="count">
                    ×{draft.count}
                  </button>
                )}
              </>
            )}
          </div>
          <button type="button" className="ms-generate" disabled={studio.needsKey || studio.needsModelSelection || !model || !model.configured || draft.prompt.trim().length === 0} onClick={submit} data-media-generate="">
            <SparkleIcon className="size-3.5" />
            {t("mediaGen.studio.generate")}
            <span className="ms-kbd">{modShortcutLabel("↵")}</span>
          </button>
        </div>
      </div>
    </div>
  );
}
