import { useWebT } from "../../../../i18n/index.ts";
// Compact strip displaying collapsed >= 32KB pasted text chips above the composer editor.
// Each pill shows its size/line count, lets the user expand/preview or inline it, and lets them remove it.
import { useState } from "react";
import { ChevronDownIcon, ChevronRightIcon, FileTextIcon, XIcon } from "../../../components/solar";
import { formatLargePasteLabel, type LargePasteChip } from "./largePaste.ts";
import { HintTooltip } from "../HintTooltip.tsx";

const PREVIEW_MAX_CHARS = 400;

export function LargePasteStrip(props: {
  readonly pastes: ReadonlyArray<LargePasteChip>;
  readonly disabled?: boolean;
  readonly onRemove: (id: string) => void;
  readonly onExpandInline?: (id: string) => void;
}) {
  const t = useWebT();
  const { pastes, disabled = false, onRemove, onExpandInline } = props;
  const [previewId, setPreviewId] = useState<string | null>(null);

  if (pastes.length === 0) return null;

  const activePreview = pastes.find((paste) => paste.id === previewId) ?? null;

  return (
    <div
      data-composer-large-pastes="true"
      className="mb-2 flex flex-col gap-1.5"
    >
      <div className="flex flex-wrap items-center gap-1.5" role="list" aria-label={t("composer.collapsedPastedText")}>
        {pastes.map((paste) => {
          const expanded = activePreview?.id === paste.id;
          const label = formatLargePasteLabel(paste.byteLength, paste.lineCount);
          return (
            <div
              key={paste.id}
              role="listitem"
              data-large-paste-chip={paste.id}
              className="inline-flex max-w-full items-center gap-1 rounded-md border border-border/80 bg-muted/60 px-2 py-1 text-xs text-foreground"
            >
              <button
                type="button"
                className="inline-flex min-w-0 items-center gap-1 text-left hover:text-foreground focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring"
                aria-expanded={expanded}
                aria-label={t(expanded ? "composer.hidePreview" : "composer.preview", { label: label })}
                onClick={() => setPreviewId((current) => (current === paste.id ? null : paste.id))}
              >
                <FileTextIcon className="size-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />
                <span className="truncate font-medium">{label}</span>
                {expanded ? (
                  <ChevronDownIcon className="size-3 shrink-0 text-muted-foreground" aria-hidden="true" />
                ) : (
                  <ChevronRightIcon className="size-3 shrink-0 text-muted-foreground" aria-hidden="true" />
                )}
              </button>
              {onExpandInline && !disabled ? (
                <HintTooltip label={t("composer.expandIntoEditor")} describe>
                  <button
                    type="button"
                    data-large-paste-inline={paste.id}
                    className="shrink-0 rounded px-1 text-[11px] text-muted-foreground hover:bg-accent hover:text-foreground"
                    aria-label={t("composer.expandPaste", { label: label })}
                    onClick={() => {
                      if (previewId === paste.id) setPreviewId(null);
                      onExpandInline(paste.id);
                    }}
                  >
                    {t("composer.inline")}
                  </button>
                </HintTooltip>
              ) : null}
              {!disabled ? (
                <button
                  type="button"
                  data-large-paste-remove={paste.id}
                  className="inline-flex size-4 shrink-0 items-center justify-center rounded text-muted-foreground hover:bg-accent hover:text-foreground"
                  aria-label={t("composer.remove", { label: label })}
                  onClick={() => {
                    if (previewId === paste.id) setPreviewId(null);
                    onRemove(paste.id);
                  }}
                >
                  <XIcon className="size-3" aria-hidden="true" />
                </button>
              ) : null}
            </div>
          );
        })}
      </div>
      {activePreview ? (
        <div
          data-large-paste-preview={activePreview.id}
          className="max-h-32 overflow-y-auto rounded-md border border-border/70 bg-muted/40 px-2.5 py-1.5 font-mono text-[11px] leading-relaxed whitespace-pre-wrap break-words text-muted-foreground"
        >
          {activePreview.text.length > PREVIEW_MAX_CHARS
            ? `${activePreview.text.slice(0, PREVIEW_MAX_CHARS)}…`
            : activePreview.text}
        </div>
      ) : null}
    </div>
  );
}
