// The compact effort popover of composer controls v23 (Wave 5E), opened from the rail's effort label (or ∞): a ~256px
// card with the speed bolt in its top-left corner, the current level and a "Model ›" link (hands off to the 3-column
// picker) in the middle, the options corner (context window, agent, cyber access, other switches) top-right, and the
// horizontal effort slider with the circular Persistent (∞) button beside it. The speed and options corners each open a
// sub-card that floats above the card. Every change goes out through onPick as a selection the host already accepts.
import { useRef, useState } from "react";
import { persistenceEnabled, withPersistence } from "@goat2/client/persistence";
import { useWebT } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { HintTooltip } from "../HintTooltip.tsx";
import { translateTrait } from "./ModelCatalogBadges.tsx";
import type { PersistenceChoice } from "./PersistenceToggle.tsx";
import type { Selection } from "./defaultSelection.ts";
import type { ServerProviderModel } from "./wire.ts";
import {
  applyEffortStep, applyOption, applySpeed, descriptorsOf, hasNonDefaultOption, persisted, remainingOptions, resolveEffortTrack,
  resolveSpeed, type SpeedLevel,
} from "./effortModel.ts";
import { EffortSlider } from "./EffortSliders.tsx";
import { ChoiceList, PersistentButton } from "./composerChoices.tsx";
import { OptionsGlyph, SpeedGlyph } from "./composerGlyphs.tsx";
import "./composerControls.css";

/** The selection after a step on the linear track; a step taken while Persistent is on leaves Persistent. */
export function effortStepSelection(selection: Selection, model: ServerProviderModel | undefined, stepId: string): Selection {
  const next = applyEffortStep(selection, model, stepId);
  return persistenceEnabled(selection) ? withPersistence(next, descriptorsOf(model), false) : next;
}

type Sub = "speed" | "options" | null;

export function ComposerEffortPopover({ persistence, selection: given, model, modelName, disabled, sliderRef, onPick, onOpenPicker }: {
  readonly persistence?: PersistenceChoice | undefined;
  readonly selection: Selection;
  readonly model: ServerProviderModel | undefined;
  /** The model's short name for the "Model ›" link. */
  readonly modelName: string;
  readonly disabled: boolean;
  /** Receives the slider (the popover focuses it when opened from the keyboard). */
  readonly sliderRef?: ((el: HTMLDivElement | null) => void) | undefined;
  readonly onPick: (s: Selection) => void;
  readonly onOpenPicker: () => void;
}) {
  const t = useWebT();
  const [sub, setSub] = useState<Sub>(null);
  const speedCorner = useRef<HTMLButtonElement>(null);
  const optionsCorner = useRef<HTMLButtonElement>(null);
  // A sub-card takes focus on its chosen row when it opens and gives it back to its corner when it closes.
  const closeSub = () => { const corner = sub === "speed" ? speedCorner.current : optionsCorner.current; setSub(null); corner?.focus(); };
  const focusChosen = (card: HTMLDivElement | null) => { card?.querySelector<HTMLButtonElement>('[aria-checked="true"]')?.focus({ preventScroll: true }); };
  const selection = persisted(given, model);
  const track = resolveEffortTrack(selection, model);
  const speed = resolveSpeed(selection, model);
  const options = remainingOptions(selection, model);
  const persistent = persistence?.supported === true ? persistence.enabled : persistenceEnabled(selection);
  const step = track?.steps[track.index];
  const level: SpeedLevel = speed?.choices[speed.index]?.level ?? "standard";
  const speedLabel = speed ? translateTrait(speed.choices[speed.index]?.label ?? "", t) : "";
  const heading = persistent ? t("modelChip.persistent") : step ? translateTrait(step.label, t) : modelName;
  const toggle = (next: Exclude<Sub, null>) => setSub((s) => (s === next ? null : next));
  // While Persistent is on and cannot change (a run is going), the linear track cannot take it off either.
  const sliderOff = disabled || (persistent && persistence?.disabled === true);

  return (
    <div data-effort-stack="" onKeyDown={(e) => {
      // Escape closes an open sub-card first; the next Escape closes the popover (ModelChip's escape tier).
      if (e.key === "Escape" && sub !== null && !isImeComposingEvent(e)) { e.preventDefault(); e.stopPropagation(); closeSub(); }
    }}>
      {sub === "speed" && speed ? (
        <div data-effort-subcard="speed" ref={focusChosen}>
          <ChoiceList label={t("providers.modelChip.speed")} index={speed.index} disabled={disabled}
            choices={speed.choices.map((c) => ({ key: c.key, label: c.label, description: c.description, glyph: <span data-choice-glyph={c.level}><SpeedGlyph level={c.level} size={12} /></span> }))}
            onDone={closeSub} onPick={(key) => onPick(applySpeed(selection, model, key))} />
        </div>
      ) : null}
      {sub === "options" && options.length > 0 ? (
        <div data-effort-subcard="options" role="group" aria-label={t("modelChip.options")} ref={focusChosen}>
          {options.map((o) => (
            <div key={o.id} data-extra-option={o.id}>
              <ChoiceList label={o.label} heading={o.label} index={o.index} disabled={disabled}
                choices={o.choices.map((c) => ({ key: c.key, label: c.label, description: c.description }))}
                onPick={(key) => { const c = o.choices.find((x) => x.key === key); if (c) onPick(applyOption(selection, model, o.id, c.value)); }} />
            </div>
          ))}
        </div>
      ) : null}
      <div role="dialog" aria-label={t("modelChip.effort.reasoning")} data-effort-layer="">
        <div data-effort-head="">
          {speed ? (
            <HintTooltip label={t("providers.modelChip.speed") + ": " + speedLabel}>
              <button ref={speedCorner} type="button" data-effort-corner="speed" data-on={level !== "standard" ? "" : undefined} aria-haspopup="menu" aria-expanded={sub === "speed"}
                aria-label={t("providers.modelChip.speed") + ": " + speedLabel} disabled={disabled} onClick={() => toggle("speed")}>
                <SpeedGlyph level={level} size={14} />
              </button>
            </HintTooltip>
          ) : <span aria-hidden="true" />}
          <div data-effort-center="">
            <span data-effort-level="" aria-live="polite">{heading}</span>
            <button type="button" data-effort-model-link="" aria-label={t("modelChip.changeModel", { model: modelName })} onClick={onOpenPicker}>
              <span>{modelName}</span><span aria-hidden="true">›</span>
            </button>
          </div>
          {options.length > 0 ? (
            <HintTooltip label={t("modelChip.options")}>
              <button ref={optionsCorner} type="button" data-effort-corner="options" aria-haspopup="true" aria-expanded={sub === "options"}
                aria-label={t("modelChip.options")} disabled={disabled} onClick={() => toggle("options")}>
                <OptionsGlyph size={14} />
                {hasNonDefaultOption(options) ? <span data-effort-corner-dot="" aria-hidden="true" /> : null}
              </button>
            </HintTooltip>
          ) : <span aria-hidden="true" />}
        </div>
        {track || persistence?.supported ? (
          <div data-effort-slider-row="">
            {track ? (
              <EffortSlider orientation="horizontal" steps={track.steps} index={track.index} label={t("modelChip.effort.reasoning")}
                disabled={sliderOff} dimmed={persistent} sliderRef={sliderRef}
                onCommit={(id) => onPick(effortStepSelection(selection, model, id))} />
            ) : <span data-effort-slider-spacer="" />}
            {persistence ? <PersistentButton choice={persistence} size="popover" /> : null}
          </div>
        ) : null}
        {!persistent && step?.description ? <div data-effort-description="">{step.description}</div> : null}
      </div>
    </div>
  );
}

