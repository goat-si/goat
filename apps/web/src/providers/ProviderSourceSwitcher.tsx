// Dynamic upstream provider/source switcher for multi-source runtimes (e.g. Aside) in the model picker header:
// mirrors AccountSwitcher.tsx & accounts.css with Recessed Precision tokens, keyboard navigation, and focus return.
import "../i18n/groups/providers.ts";
import type { KeyboardEvent, RefObject } from "react";
import { useWebT } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { ProviderGlyph } from "@goat2/provider-icons";
import { CaretGlyph, CheckGlyph } from "./composerGlyphs.tsx";
import { moveFocus } from "./composerChoices.tsx";
import { findCatalogModel } from "./defaultSelection.ts";
import { DotMark } from "./ui.tsx";
import type { Dot } from "./view.ts";
import type { ProviderModelSource, ServerProviderEntry, ServerProviderModel } from "./wire.ts";
import "./accounts.css";

/** Whether a catalog model belongs to a connected provider source (by subProvider or slug prefix). */
export function modelMatchesProviderSource(model: ServerProviderModel, source: ProviderModelSource): boolean {
  const sourceId = source.id.trim().toLowerCase();
  const sourceLabel = source.label.trim().toLowerCase();
  const sub = model.subProvider?.trim().toLowerCase();
  if (sub && (sub === sourceLabel || sub === sourceId)) return true;
  return sourceId.length > 0 && model.slug.trim().toLowerCase().startsWith(`${sourceId}/`);
}

/** Find the connected provider source owning `model`, or null if none match. */
export function sourceForModel(
  entry: ServerProviderEntry,
  model: ServerProviderModel,
): ProviderModelSource | null {
  const sources = entry.probe.providerSources;
  if (!sources || sources.length === 0) return null;
  return sources.find((s) => modelMatchesProviderSource(model, s)) ?? null;
}

/** Active source for a multi-source provider tab: explicit available pick, then selected model's available source, then first available. */
export function resolveActiveProviderSource(
  entry: ServerProviderEntry,
  selectedModelSlug?: string | null,
  selectedSourceId?: string | null,
): ProviderModelSource | null {
  const sources = entry.probe.providerSources;
  if (!sources || sources.length === 0) return null;
  const hasAnyAvailable = sources.some((s) => s.available);
  if (selectedSourceId) {
    const explicit = sources.find((s) => s.id === selectedSourceId);
    if (explicit && (explicit.available || !hasAnyAvailable)) return explicit;
  }
  if (selectedModelSlug) {
    const model = findCatalogModel(entry.probe.models, selectedModelSlug);
    const matched = model ? sources.find((s) => modelMatchesProviderSource(model, s)) : undefined;
    if (matched && (matched.available || !hasAnyAvailable)) return matched;
    const slugLower = selectedModelSlug.trim().toLowerCase();
    const byPrefix = sources.find((s) => {
      const id = s.id.trim().toLowerCase();
      return id.length > 0 && slugLower.startsWith(`${id}/`);
    });
    if (byPrefix && (byPrefix.available || !hasAnyAvailable)) return byPrefix;
  }
  return sources.find((s) => s.available) ?? sources[0] ?? null;
}

const pillDot = (source: ProviderModelSource): Dot =>
  source.available ? "green" : source.status ? "amber" : "grey";

/** Map known upstream model source ids/labels to official GOAT 2 brand glyphs (never a generic fallback). */
export function providerSourceBrandDriver(source: Pick<ProviderModelSource, "id" | "label">): string | null {
  const tokens = [source.id, source.label].map((s) => s.trim().toLowerCase());
  for (const t of tokens) {
    if (t === "aside" || t.startsWith("aside ")) return "aside";
    if (t === "anthropic" || t === "claude" || t === "claude-code" || t.includes("claude")) return "claudeAgent";
    if (t === "openai" || t === "openai-codex" || t === "opencodex" || t === "chatgpt" || t === "codex") return "codex";
    if (t === "google" || t === "gemini" || t === "antigravity" || t.includes("gemini")) return "antigravity";
    if (t === "grok" || t === "xai" || t === "x.ai") return "grok";
    if (t === "cursor") return "cursor";
    if (t === "opencode") return "opencode";
  }
  return null;
}

const sourceDetail = (source: ProviderModelSource, t: ReturnType<typeof useWebT>): string =>
  source.remainingPercent != null
    ? `${source.remainingPercent}%`
    : source.status ?? (source.available ? "" : t("providers.source.unavailable"));

export function ProviderSourceSwitcherPill({ provider, source, open, buttonRef, onToggle }: {
  readonly provider: string;
  readonly source: ProviderModelSource;
  readonly open: boolean;
  readonly buttonRef: RefObject<HTMLButtonElement | null>;
  readonly onToggle: () => void;
}) {
  const t = useWebT();
  const detail = sourceDetail(source, t);
  const ariaDetail = source.remainingPercent != null
    ? t("providers.usage.left", { percent: source.remainingPercent })
    : detail || null;
  return (
    <button ref={buttonRef} type="button" data-account-pill="" data-provider-source-pill=""
      aria-haspopup="menu" aria-expanded={open}
      aria-label={[t("providers.source.switchAria", { provider, source: source.label }), ariaDetail].filter(Boolean).join(", ")}
      onClick={onToggle}>
      <DotMark dot={pillDot(source)} />
      <span data-account-pill-name="">{source.label}</span>
      {detail ? <span data-account-left="">{detail}</span> : null}
      <CaretGlyph />
    </button>
  );
}

export function ProviderSourceMenu({ provider, sources, activeId, buttonRef, onPick, onClose }: {
  readonly provider: string;
  readonly sources: ReadonlyArray<ProviderModelSource>;
  readonly activeId: string;
  readonly buttonRef: RefObject<HTMLButtonElement | null>;
  readonly onPick: (source: ProviderModelSource) => void;
  readonly onClose: (refocus: boolean) => void;
}) {
  const t = useWebT();
  const focusableId =
    sources.find((s) => s.id === activeId && s.available)?.id ??
    sources.find((s) => s.available)?.id ??
    null;
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (isImeComposingEvent(e)) return;
    if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); onClose(true); return; }
    moveFocus(e);
  };
  return (
    <div role="menu" aria-label={t("providers.source.menuLabel", { provider })}
      data-account-menu="" data-provider-source-menu="" onKeyDown={onKeyDown}
      onBlur={(e) => {
        const to = e.relatedTarget as Node | null;
        if (to && !e.currentTarget.contains(to) && to !== buttonRef.current) onClose(false);
      }}
      ref={(node) => {
        if (node && !node.contains(document.activeElement)) {
          (
            node.querySelector<HTMLButtonElement>('[aria-checked="true"]:not(:disabled)') ??
            node.querySelector<HTMLButtonElement>('[data-choice-row]:not(:disabled)')
          )?.focus({ preventScroll: true });
        }
      }}>
      {sources.map((source) => {
        const on = source.id === activeId;
        const detail = sourceDetail(source, t);
        const brandDriver = providerSourceBrandDriver(source);
        return (
          <div key={source.id} role="none" data-account-menu-row={source.id} data-provider-source-row={source.id}>
            <button type="button" role="menuitemradio" aria-checked={on} data-choice-row={source.id}
              tabIndex={source.id === focusableId ? 0 : -1} disabled={!source.available}
              onClick={() => onPick(source)}>
              <DotMark dot={pillDot(source)} />
              {brandDriver ? <ProviderGlyph driver={brandDriver} size={13} /> : null}
              <span data-account-menu-name="">{source.label}</span>
              {detail ? <span data-account-left="">{detail}</span> : null}
              <span data-choice-check="" aria-hidden="true">{on ? <CheckGlyph /> : null}</span>
            </button>
          </div>
        );
      })}
    </div>
  );
}
