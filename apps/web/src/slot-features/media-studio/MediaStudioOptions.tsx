// Media Studio options: the pickers the page's sidebar shows in full and the prompt bar opens as small menus (mode,
// model, ratio, quality, count, length) plus the reference / mask slots. One implementation, two placements.
import type { ReactNode } from "react";
import { ProviderGlyph } from "@goat2/provider-icons";
import {
  groupMediaModelsByRoute,
  MEDIA_STUDIO_MAX_COUNT,
  MEDIA_STUDIO_MODES,
  mediaAspect,
  mediaModelKey,
  mediaModelRouteKind,
  type MediaModelCapability,
  type MediaRouteKind,
  type MediaStudioMode,
  type MediaStudioReference,
} from "@goat2/client";
import { useWebT } from "../../i18n/index.ts";
import { CloseSmallIcon, GeminiBrandIcon, MaskBrushIcon, MediaImageIcon, MediaVideoIcon, EditPencilIcon, PlusIcon, RatioGlyph, SparkleIcon } from "../../media-gen/icons.tsx";
import { HintButton } from "../../media-gen/HintButton.tsx";
import { formatMediaRatioLabel } from "../../media-gen/studio.ts";
import { useMediaFileSrc } from "../../media-gen/useMediaFileSrc.ts";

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
  return driver ? <ProviderGlyph driver={driver} size={size} /> : <SparkleIcon className="size-3.5" />;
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

function ModeIcon({ mode }: { readonly mode: MediaStudioMode }) {
  if (mode === "video") return <MediaVideoIcon className="size-3.5" />;
  if (mode === "edit") return <EditPencilIcon className="size-3.5" />;
  return <MediaImageIcon className="size-3.5" />;
}

export function ModePicker({ mode, onChange }: { readonly mode: MediaStudioMode; readonly onChange: (mode: MediaStudioMode) => void }) {
  const t = useWebT();
  return (
    <div className="goat2-segmented" data-fill="" role="radiogroup" aria-label={t("mediaGen.studio.mode")} data-media-mode-picker="">
      {MEDIA_STUDIO_MODES.map((m) => (
        <button key={m} type="button" role="radio" aria-checked={mode === m} className="goat2-segment" data-media-mode={m} onClick={() => onChange(m)}>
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
  readonly onPick: (model: MediaModelCapability) => void;
}) {
  const t = useWebT();
  const configured = models.filter((m) => m.configured);
  const groups = groupMediaModelsByRoute(configured);
  return (
    <div role="radiogroup" aria-label={t("mediaGen.studio.model")} className="ms-list" data-media-model-picker="">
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
                className="ms-row"
                data-media-model={m.modelId}
                data-media-provider={m.provider}
                data-media-route-kind={routeKind}
                onClick={() => onPick(m)}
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
  if (ratios.length === 0) return <UnavailableOption label={t("mediaGen.studio.ratio")} />;
  return (
    <div className="goat2-segmented ms-ratios" role="radiogroup" aria-label={t("mediaGen.studio.ratio")} data-media-ratio-picker="">
      {ratios.map((r) => (
        <button
          key={r}
          type="button"
          role="radio"
          aria-checked={value === r}
          aria-label={formatMediaRatioLabel(r, t)}
          className="goat2-segment ms-ratio"
          data-media-ratio={r}
          onClick={() => onPick(r)}
        >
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
  if (options.length === 0) return <UnavailableOption label={label} />;
  return (
    <div className="goat2-segmented ms-choice" data-fill="auto" role="radiogroup" aria-label={label}>
      {options.map((o) => (
        <button key={String(o)} type="button" role="radio" aria-checked={value === o} className="goat2-segment" onClick={() => onPick(o)}>
          {format ? format(o) : String(o)}
        </button>
      ))}
    </div>
  );
}

export const COUNT_OPTIONS: ReadonlyArray<number> = Array.from({ length: MEDIA_STUDIO_MAX_COUNT }, (_, i) => i + 1);

/**
 * A picker the chosen model offers no choices for keeps its place: the words "Auto" and who sets it as plain
 * text, so the options column does not jump when the model changes.
 */
export function UnavailableOption({ label }: { readonly label: string }) {
  const t = useWebT();
  return (
    <div className="ms-option-fact" role="group" aria-label={label} data-media-option-unavailable="">
      <span>{t("mediaGen.studio.auto")}</span>
      <span aria-hidden="true">·</span>
      <span>{t("mediaGen.studio.setByModel")}</span>
    </div>
  );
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
