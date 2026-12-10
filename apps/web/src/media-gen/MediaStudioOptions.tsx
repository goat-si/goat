// Media Studio options: the pickers the page's sidebar shows in full and the prompt bar opens as small menus (mode,
// model, ratio, quality, count, length) plus the reference / mask slots. One implementation, two placements.
import type { ReactNode } from "react";
import { ProviderGlyph } from "@goat2/provider-icons";
import { HintTooltip } from "@v1/hint-tooltip";
import {
  MEDIA_STUDIO_MAX_COUNT,
  MEDIA_STUDIO_MODES,
  mediaAspect,
  type MediaModelCapability,
  type MediaStudioMode,
  type MediaStudioReference,
} from "@goat2/client";
import { useWebT } from "../i18n/index.ts";
import { CloseSmallIcon, KeyIcon, MaskBrushIcon, MediaImageIcon, MediaVideoIcon, EditPencilIcon, PlusIcon, RatioGlyph, SparkleIcon } from "./icons.tsx";
import { HintButton } from "./HintButton.tsx";
import { useMediaFileSrc } from "./useMediaFileSrc.ts";

const PROVIDER_DRIVER: Record<string, string> = { openai: "codex", xai: "grok" };

export function MediaProviderMark({ provider, size = 13 }: { readonly provider: string; readonly size?: number }) {
  const driver = PROVIDER_DRIVER[provider];
  return driver ? <ProviderGlyph driver={driver} size={size} /> : <SparkleIcon className="size-3.5" />;
}

export function modeLabelKey(mode: MediaStudioMode) {
  return mode === "video" ? ("mediaGen.mode.video" as const) : mode === "edit" ? ("mediaGen.mode.edit" as const) : ("mediaGen.mode.image" as const);
}

function ModeIcon({ mode }: { readonly mode: MediaStudioMode }) {
  if (mode === "video") return <MediaVideoIcon className="size-3.5" />;
  if (mode === "edit") return <EditPencilIcon className="size-3.5" />;
  return <MediaImageIcon className="size-3.5" />;
}

export function ModePicker({ mode, onChange }: { readonly mode: MediaStudioMode; readonly onChange: (mode: MediaStudioMode) => void }) {
  const t = useWebT();
  return (
    <div className="ms-seg" role="radiogroup" aria-label={t("mediaGen.studio.mode")} data-media-mode-picker="">
      {MEDIA_STUDIO_MODES.map((m) => (
        <button key={m} type="button" role="radio" aria-checked={mode === m} className="ms-seg-btn" data-media-mode={m} onClick={() => onChange(m)}>
          <ModeIcon mode={m} />
          {t(modeLabelKey(m))}
        </button>
      ))}
    </div>
  );
}

export function ModelOptions({
  models,
  activeId,
  onPick,
}: {
  readonly models: ReadonlyArray<MediaModelCapability>;
  readonly activeId: string | null;
  readonly onPick: (model: MediaModelCapability) => void;
}) {
  const t = useWebT();
  return (
    <div role="radiogroup" aria-label={t("mediaGen.studio.model")} className="flex flex-col gap-0.5" data-media-model-picker="">
      {models.map((m) => (
        <button
          key={m.modelId}
          type="button"
          role="radio"
          aria-checked={m.modelId === activeId}
          className="ms-row"
          data-media-model={m.modelId}
          onClick={() => onPick(m)}
        >
          <MediaProviderMark provider={m.provider} />
          <span className="ms-row-label">{m.displayName}</span>
          {m.configured ? null : (
            <HintTooltip label={t("mediaGen.studio.needsKey")}>
              <span className="ms-row-meta" aria-label={t("mediaGen.studio.needsKey")}>
                <KeyIcon className="size-3" />
              </span>
            </HintTooltip>
          )}
        </button>
      ))}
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
  readonly onPick: (ratio: string) => void;
}) {
  const t = useWebT();
  if (ratios.length === 0) return null;
  return (
    <div className="ms-ratios" role="radiogroup" aria-label={t("mediaGen.studio.ratio")} data-media-ratio-picker="">
      {ratios.map((r) => (
        <button key={r} type="button" role="radio" aria-checked={value === r} className="ms-ratio" data-media-ratio={r} onClick={() => onPick(r)}>
          <RatioGlyph ratio={mediaAspect(r)} className="size-4" />
          {r}
        </button>
      ))}
    </div>
  );
}

export function ChoiceChips<T extends string | number>({
  label,
  options,
  value,
  format,
  onPick,
}: {
  readonly label: string;
  readonly options: ReadonlyArray<T>;
  readonly value: T | null;
  readonly format?: (option: T) => ReactNode;
  readonly onPick: (option: T) => void;
}) {
  if (options.length === 0) return null;
  return (
    <div className="ms-chips" role="radiogroup" aria-label={label}>
      {options.map((o) => (
        <button key={String(o)} type="button" role="radio" aria-checked={value === o} className="ms-pill" onClick={() => onPick(o)}>
          {format ? format(o) : String(o)}
        </button>
      ))}
    </div>
  );
}

export const COUNT_OPTIONS: ReadonlyArray<number> = Array.from({ length: MEDIA_STUDIO_MAX_COUNT }, (_, i) => i + 1);

function ReferenceThumb({ reference, onRemove }: { readonly reference: MediaStudioReference; readonly onRemove: () => void }) {
  const t = useWebT();
  const remote = reference.previewUrl?.startsWith("/api/") ? reference.previewUrl : null;
  const fetched = useMediaFileSrc(remote);
  const src = remote ? fetched : (reference.previewUrl ?? null);
  return (
    <span className="ms-ref" data-media-reference={reference.path}>
      {src ? <img src={src} alt="" /> : <MediaImageIcon className="m-auto size-4" />}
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
          style={hasMask ? { borderStyle: "solid", color: "var(--fg-primary)" } : undefined}
          onClick={onMask}
          data-media-mask=""
        >
          <MaskBrushIcon className="size-4" />
        </HintButton>
      ) : null}
    </div>
  );
}
