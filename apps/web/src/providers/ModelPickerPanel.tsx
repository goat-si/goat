// The model picker of composer controls v23 (Wave 5E), split out of ModelChip.tsx: one recessed tray with three fixed,
// full-height columns, so the panel keeps the same size for every model. Left, the provider rail (Favorites, the
// providers you added with their status dots, + to add one anchored at the bottom) scrolls on its own. In the middle,
// the only raised card: a borderless search line, the model list (the selected model reads as a tonal row with a heavier
// name, no check mark; a star shows on hover and stays when starred) and a 36px footer where speed and every other
// option are dropdowns. Right, on the tray itself, the vertical effort fader with the Persistent (∞) switch on top.
// A provider that needs you offers its sign-in in place of its list (principle 8: pickers pick).
import { useRef, useState, type ReactNode } from "react";
import { useWebT } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { HintTooltip } from "../HintTooltip.tsx";
import { useProviderCall } from "./context.tsx";
import { favoriteKey, toggleFavorite, useFavorites } from "./favorites.ts";
import { openProviders } from "./navigation.ts";
import { DOT_COLOR, addedProviders, providerState, title, titleParts, iconOf } from "./view.ts";
import type { ServerProviderEntry, ServerProviderModel } from "./wire.ts";
import { findCatalogModel, type Selection } from "./defaultSelection.ts";
import { FAINT, INK, LINE, MUTED, Logo, text } from "./ui.tsx";
import { lockedProviderReason, matchesProviderLock, type ProviderLock } from "./lock.ts";
import { useProviderOrder } from "./providerOrder.ts";
import { ModelCapabilityPills, ProviderLoginBadge, translateTrait } from "./ModelCatalogBadges.tsx";
import { NoProvidersPanel } from "./ModelPickerNoProviders.tsx";
import type { PersistenceChoice } from "./PersistenceToggle.tsx";
import { applyOption, applySpeed, persisted, remainingOptions, resolveEffortTrack, resolveSpeed } from "./effortModel.ts";
import { EffortSlider } from "./EffortSliders.tsx";
import { FooterDropdown, PersistentButton, shortEffortLabel } from "./composerChoices.tsx";
import { SpeedGlyph } from "./composerGlyphs.tsx";
import { effortStepSelection } from "./ComposerEffortPopover.tsx";
import "./composerControls.css";

/** Default choices whose name says nothing on its own: the footer shows the option's name instead. */
const GENERIC_DEFAULT = /^(standard|default|normal|none|auto)$/i;

export const needsYou = (e: ServerProviderEntry | undefined) => {
  const need = e ? providerState(e).need : "none";
  return need === "sign-in" || need === "install" || need === "repair" ? need : null;
};

type NeedsYou = NonNullable<ReturnType<typeof needsYou>>;

/** v1 ProviderInstanceIcon statusDot: 8px, top-left, ringed in the surface colour behind it. The Providers screen's
 * colours: red for Needs repair, blue for a setup step (sign in, install; issue 4258). */
export function StatusDot({ ring, need, corner = "logo" }: { ring: string; need: NeedsYou; corner?: "logo" | "tile" }) {
  return <span data-status-dot={need} aria-hidden="true" style={{ backgroundColor: DOT_COLOR[need === "repair" ? "red" : "blue"], borderRadius: 99, boxShadow: ring + " 0px 0px 0px 2px", height: 7, position: "absolute", width: 7, ...(corner === "tile" ? { right: 2, top: 2 } : { right: -3, top: -3 }) }} />;
}

/**
 * The 3-column model picker (v23): provider rail, the raised list card with its dropdown footer, and the effort fader.
 * Opens on the currently selected model's provider tab without auto-focusing Search; picking a model keeps the panel
 * open so effort, speed and options follow it.
 */
export function ModelPicker({ entries, loaded = true, selection, activeSelection, width, onPick, onClose, locked = null, switchingStopsTurn = false, remote = false, persistence }: {
  persistence?: PersistenceChoice | undefined;
  remote?: boolean;
  entries: ServerProviderEntry[];
  /** False while the provider list has not arrived (or another machine's read failed): nothing is known to be missing. */
  loaded?: boolean;
  selection: Selection;
  /** Currently running selection when a cross-provider switch is deferred until next turn. */
  activeSelection?: Selection;
  width: number;
  onPick: (s: Selection) => void;
  onClose: () => void;
  locked?: ProviderLock | null;
  switchingStopsTurn?: boolean;
}) {
  const t = useWebT();
  const runningSelection = activeSelection ?? selection;
  const handoffHintText = switchingStopsTurn
    ? locked?.handoff === true
      ? t("providers.modelChip.nextTurnHandoff")
      : t("providers.modelChip.nextTurn")
    : t("providers.modelChip.handoffReady");
  const favorites = useFavorites();
  const favoriteSet = new Set(favorites);
  // goat-si/goat#4257: the rail lists providers in the person's order from Settings > Providers (this machine's).
  const providerOrder = useProviderOrder({ scoped: false }).order;
  // Providers ruled out by a started thread's lock sort last and stay disabled with a clear reason.
  const added = addedProviders(entries, [], [], providerOrder).filter((e) => e.enabled);
  const providers = [...added.filter((e) => matchesProviderLock(e, locked)), ...added.filter((e) => !matchesProviderLock(e, locked))];
  const [query, setQuery] = useState("");
  const q = query.trim().toLowerCase();
  // #5664: no provider is on, so there is nothing to pick yet: the list says so (ModelPickerNoProviders.tsx). A list that
  // has not arrived says it is loading instead.
  const noProviders = providers.length === 0 && !q;
  // Default to the currently selected model's provider, falling back to first unlocked provider or Favorites.
  const defaultTab = providers.some((p) => p.instanceId === selection.instanceId && matchesProviderLock(p, locked))
    ? selection.instanceId
    : (providers.find((p) => matchesProviderLock(p, locked))?.instanceId ?? "favorites");
  const [selectedTab, setSelectedTab] = useState<string | null>(null);
  const active =
    selectedTab === "favorites"
      ? "favorites"
      : selectedTab !== null && providers.some((p) => p.instanceId === selectedTab && (matchesProviderLock(p, locked) || needsYou(p) !== null))
        ? selectedTab
        : defaultTab;
  const scroller = useRef<HTMLDivElement>(null);
  const selectTab = (key: string) => {
    if (query) setQuery("");
    setSelectedTab(key);
    if (scroller.current) scroller.current.scrollTop = 0;
  };

  type Row = { entry: ServerProviderEntry; model: ServerProviderModel };
  type Section = { key: string; title: string; entry: ServerProviderEntry | null; need: ReturnType<typeof needsYou>; handoffHint: boolean; rows: Row[] };
  // Group starred models first within a provider tab while preserving catalog order.
  const sortStarredFirst = (entry: ServerProviderEntry, models: ReadonlyArray<ServerProviderModel>): Row[] => [
    ...models.filter((m) => favoriteSet.has(favoriteKey(entry.instanceId, m.slug))),
    ...models.filter((m) => !favoriteSet.has(favoriteKey(entry.instanceId, m.slug))),
  ].map((model) => ({ entry, model }));
  const switchesProviderWithHandoff = (entry: ServerProviderEntry): boolean =>
    needsYou(entry) === null &&
    matchesProviderLock(entry, locked) &&
    entry.instanceId !== runningSelection.instanceId &&
    (locked?.handoff === true || switchingStopsTurn);

  const sections: Section[] = [];
  if (q) {
    // Non-empty search: search across all unlocked providers, grouped cleanly by provider.
    for (const p of providers) {
      if (!matchesProviderLock(p, locked)) continue;
      const matched = p.probe.models.filter((m) => `${m.name} ${m.slug} ${title(p)}`.toLowerCase().includes(q));
      if (matched.length === 0) continue;
      sections.push({ key: p.instanceId, title: title(p), entry: p, need: null, handoffHint: switchesProviderWithHandoff(p), rows: sortStarredFirst(p, matched) });
    }
  } else if (active === "favorites" && !noProviders) {
    // Dedicated Favorites tab: always reachable even when empty; lists only starred models from unlocked providers.
    const favRows: Row[] = [];
    for (const p of providers) {
      if (!matchesProviderLock(p, locked)) continue;
      for (const m of p.probe.models) {
        if (favoriteSet.has(favoriteKey(p.instanceId, m.slug))) favRows.push({ entry: p, model: m });
      }
    }
    sections.push({ key: "favorites", title: t("providers.modelChip.favorites"), entry: null, need: null, handoffHint: false, rows: favRows });
  } else {
    // Per-provider single-tab view: render ONLY the selected provider (never concatenate other providers below it).
    const p = providers.find((x) => x.instanceId === active);
    if (p) {
      sections.push({ key: p.instanceId, title: title(p), entry: p, need: needsYou(p), handoffHint: switchesProviderWithHandoff(p), rows: sortStarredFirst(p, p.probe.models) });
    }
  }

  // Arrow keys move through every pickable row of the active list (from search, rail, or rows), without hijacking Effort slider arrows.
  const onKeyDown = (e: React.KeyboardEvent) => {
    if (isImeComposingEvent(e)) return;
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    if (e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
    if ((e.target as HTMLElement | null)?.closest('[data-effort-column], [data-model-footer], [role="slider"], [role="menu"]')) return;
    const buttons = [...(scroller.current?.querySelectorAll<HTMLButtonElement>("button[data-model-row]:not(:disabled)") ?? [])];
    if (buttons.length === 0) return;
    e.preventDefault();
    const activeEl = document.activeElement as HTMLElement | null;
    let at = buttons.indexOf(activeEl as HTMLButtonElement);
    if (at < 0) {
      const rowBtn = activeEl?.closest('[role="listitem"]')?.querySelector<HTMLButtonElement>("button[data-model-row]:not(:disabled)") ?? null;
      if (rowBtn) at = buttons.indexOf(rowBtn);
    }
    const next = at < 0 ? (e.key === "ArrowDown" ? 0 : buttons.length - 1) : Math.min(buttons.length - 1, Math.max(0, at + (e.key === "ArrowDown" ? 1 : -1)));
    buttons[next]?.focus();
    buttons[next]?.scrollIntoView({ block: "nearest" });
  };
  const current = findCatalogModel(entries.find((e) => e.instanceId === selection.instanceId)?.probe.models, selection.model);
  const pick = (entry: ServerProviderEntry, model: ServerProviderModel) => {
    if (entry.instanceId === selection.instanceId && (current ? current.slug === model.slug : model.slug === selection.model)) return;
    // A model with a Fast switch goes out with Fast stated, as the chip shows it (v1 withImplicitFastModeDefault).
    onPick(persisted({ instanceId: entry.instanceId, model: model.slug }, model));
  };
  const headerStyle = { ...text(12, FAINT, 500), letterSpacing: "0.02em", lineHeight: "16px" } as const;
  const footerSpeed = resolveSpeed(selection, current);
  const footerOptions = remainingOptions(selection, current);
  return (
    <div role="dialog" aria-label={t("providers.modelChip.choose")} data-model-panel="" data-model-tray="" onKeyDown={onKeyDown} style={{ height: 360, width }}>
      <div role="group" aria-label={t("providers.sidebar.title")} data-model-rail="">
        <div data-model-rail-scroll="">
          <RailButton label={t("providers.modelChip.favorites")} active={!q && active === "favorites"} onClick={() => selectTab("favorites")}><Star filled={!q && active === "favorites"} size={14} /></RailButton>
          <div data-model-rail-sep="" aria-hidden="true" />
          {providers.map((p) => (
            // v1 ModelPickerSidebar.tsx:149-155: an unavailable provider says why first, then a locked-out one gives the lock's reason.
            <RailButton key={p.instanceId} railId={p.instanceId} label={needsYou(p) ? t("providers.modelChip.needsYouLabel", { name: title(p) }) : matchesProviderLock(p, locked) ? title(p) : lockedProviderReason(p, locked)}
              active={!q && active === p.instanceId} onClick={() => selectTab(p.instanceId)}
              need={needsYou(p)} lockedOut={!matchesProviderLock(p, locked)}
              description={needsYou(p) && !matchesProviderLock(p, locked) ? lockedProviderReason(p, locked) : undefined}>
              <Logo icon={iconOf(p)} size={15} />
            </RailButton>
          ))}
        </div>
        {!remote && <RailButton label={t("providers.addProvider")} active={false} add onClick={() => { onClose(); openProviders({ view: "add" }); }}>
          <svg width="14" height="14" viewBox="0 0 16 16" aria-hidden="true"><path d="M8 3.2v9.6M3.2 8h9.6" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" /></svg>
        </RailButton>}
      </div>
      <div data-model-hero="">
        <label data-model-search="">
          <svg width="13" height="13" viewBox="0 0 16 16" aria-hidden="true"><circle cx="7.2" cy="7.2" r="4.8" fill="none" stroke="currentColor" strokeWidth="1.5" /><path d="m11 11 3 3" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" /></svg>
          <input aria-label={t("providers.modelChip.searchModels")} placeholder={t("providers.modelChip.searchModels")} value={query}
            onChange={(e) => { setQuery(e.target.value); if (scroller.current) scroller.current.scrollTop = 0; }} />
        </label>
        <div ref={scroller} data-model-list="">
          {sections.map((s) => (
            <div key={s.key} role="group" aria-label={s.title} data-model-section={s.key}>
              <div style={{ paddingBottom: 3, paddingInline: 8, paddingTop: 7 }}>
                <div style={{ alignItems: "center", display: "flex", gap: 6, justifyContent: "space-between" }}>
                  <div style={headerStyle}>{s.title}</div>
                  {s.entry ? <ProviderLoginBadge entry={s.entry} /> : null}
                </div>
                {s.handoffHint ? (
                  <div data-handoff-hint="" style={{ ...text(12, FAINT), marginTop: 2 }}>
                    {handoffHintText}
                  </div>
                ) : null}
              </div>
              {s.need && s.entry ? remote ? <div style={{ ...text(12, MUTED), padding: 8 }}>{t("providers.modelChip.remoteSetup")}</div> : <NeedsYouPanel entry={s.entry} need={s.need} onDone={onClose} /> : null}
              <div role="list" aria-label={t("providers.modelChip.sectionModels", { name: s.title })} style={{ display: "flex", flexDirection: "column", gap: 1 }}>
                {s.rows.map(({ entry, model }) => {
                  const selected = entry.instanceId === selection.instanceId && (current ? current.slug === model.slug : model.slug === selection.model);
                  const fav = favoriteSet.has(favoriteKey(entry.instanceId, model.slug));
                  const lockedOut = !matchesProviderLock(entry, locked);
                  const blocked = lockedOut || needsYou(entry) !== null;
                  const rowHandoffHint = !blocked && entry.instanceId !== runningSelection.instanceId && (locked?.handoff === true || switchingStopsTurn);
                  // Selection reads as a tonal fill and a heavier name (no check mark), as in the v23 picker.
                  return (
                    <div key={entry.instanceId + "/" + model.slug} role="listitem" data-model-row-item="" data-selected={selected ? "true" : undefined}
                      style={{ opacity: blocked ? 0.5 : 1 }}>
                      <HintTooltip label={lockedOut ? lockedProviderReason(entry, locked) : blocked ? t("providers.modelChip.needsYouFirst", { name: title(entry) }) : rowHandoffHint ? handoffHintText : undefined} describe>
                        <button type="button" data-model-row="" aria-pressed={selected} disabled={blocked} onClick={() => pick(entry, model)}
                          style={{ all: "unset", alignItems: "center", display: "flex", flex: "1 1 0%", gap: 6, minWidth: 0, cursor: blocked ? "default" : "pointer", ...text(13, INK, selected ? 600 : undefined) }}>
                          {s.key === "favorites" ? <Logo icon={iconOf(entry)} size={13} /> : null}
                          <span style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                            {model.name}{s.key === "favorites" ? <span style={{ color: selected ? MUTED : FAINT }}> · {title(entry)}</span> : null}
                          </span>
                        </button>
                      </HintTooltip>
                      <ModelCapabilityPills model={model} />
                      <button type="button" data-model-fav={fav ? "true" : "false"} aria-label={fav ? t("providers.modelChip.favRemove", { model: model.name }) : t("providers.modelChip.favAdd", { model: model.name })} aria-pressed={fav}
                        onClick={() => toggleFavorite(favoriteKey(entry.instanceId, model.slug))}
                        style={{ alignItems: "center", background: "transparent", border: 0, cursor: "pointer", display: "flex", flexShrink: 0, height: 22, justifyContent: "center", padding: 0, width: 18 }}>
                        <Star filled={fav} size={12} />
                      </button>
                    </div>
                  );
                })}
                {s.rows.length === 0 && !s.need ? (
                  <div style={{ ...text(12, FAINT), padding: "4px 9px" }}>
                    {s.key === "favorites" ? t("providers.modelChip.starHint") : t("providers.modelChip.noModelsYet")}
                  </div>
                ) : null}
              </div>
            </div>
          ))}
          {noProviders ? (loaded ? <NoProvidersPanel remote={remote} onClose={onClose} /> : <div data-providers-loading="" style={{ ...text(12, FAINT), padding: "8px 9px" }}>{t("providers.modelChip.loading")}</div>) : sections.length === 0 ? <div style={{ ...text(12, FAINT), padding: "8px 9px" }}>{q ? t("providers.modelChip.noMatch") : t("providers.modelChip.starHint")}</div> : null}
        </div>
        <div data-model-footer="">
          <div data-model-footer-group="start">
            {footerSpeed ? (
              <FooterDropdown id={footerSpeed.id} kind="speed" label={t("providers.modelChip.speed")} align="start"
                value={footerSpeed.choices[footerSpeed.index]?.label ?? ""} on={footerSpeed.index > 0}
                glyph={<SpeedGlyph level={footerSpeed.choices[footerSpeed.index]?.level ?? "standard"} size={12} />}
                choices={footerSpeed.choices.map((c) => ({ key: c.key, label: c.label, description: c.description, glyph: <span data-choice-glyph={c.level}><SpeedGlyph level={c.level} size={12} /></span> }))}
                index={footerSpeed.index} onPick={(key) => onPick(applySpeed(selection, current, key))} />
            ) : <span data-model-footer-static="" aria-hidden="true">{t("modelChip.effort.standard")}</span>}
          </div>
          <div data-model-footer-group="end">
            {footerOptions.map((o) => {
              const chosen = o.choices[o.index];
              // A switch reads "Web search" when on and "Web search: Off" when off; a select shows its choice ("1M",
              // "Plan"), or its own name while it sits on a generic default ("Cyber Access", not a second "Standard").
              const shownValue = typeof chosen?.value === "boolean" ? (chosen.value ? o.label : o.label + ": " + chosen.label)
                : chosen && !(chosen.isDefault && GENERIC_DEFAULT.test(chosen.label)) ? chosen.label : o.label;
              return (
                <FooterDropdown key={o.id} id={o.id} kind="option" label={o.label} align="end" value={shownValue}
                  on={chosen?.isDefault === false && o.choices.some((c) => c.isDefault)}
                  choices={o.choices.map((c) => ({ key: c.key, label: c.label, description: c.description }))} index={o.index}
                  onPick={(key) => { const c = o.choices.find((x) => x.key === key); if (c) onPick(applyOption(selection, current, o.id, c.value)); }} />
              );
            })}
          </div>
        </div>
      </div>
      <EffortFaderColumn selection={selection} model={current} persistence={persistence} onPick={onPick} />
    </div>
  );
}

/**
 * The picker's right column: the circular Persistent (∞) switch when the model offers it, the current level, and a
 * full-height vertical fader on the tray (no card around it). A model with a thinking switch gets Off / On; a model with
 * no reasoning keeps the column mounted, dimmed at Off, so the picker never changes width.
 */
function EffortFaderColumn({ selection, model, persistence, onPick }: { selection: Selection; model: ServerProviderModel | undefined; persistence?: PersistenceChoice | undefined; onPick: (s: Selection) => void }) {
  const t = useWebT();
  const track = resolveEffortTrack(selection, model);
  const persistent = persistence?.supported === true && persistence.enabled;
  const step = track?.steps[track.index];
  const levelText = persistent ? t("modelChip.short.persistent") : track ? shortEffortLabel(step, t) : t("modelChip.off");
  const fullText = persistent ? t("modelChip.persistent") : step ? translateTrait(step.label, t) : t("modelChip.noReasoning");
  return (
    <div data-effort-column="" data-disabled={track ? undefined : ""}>
      {persistence?.supported ? <PersistentButton choice={persistence} size="fader" /> : null}
      <HintTooltip label={fullText}>
        <span data-effort-column-level="" aria-hidden="true">{levelText}</span>
      </HintTooltip>
      <EffortSlider orientation="vertical" steps={track?.steps ?? []} index={track?.index ?? 0} label={t("modelChip.effort.reasoning")}
        disabled={!track || (persistent && persistence?.disabled === true)} dimmed={persistent}
        onCommit={(id) => onPick(effortStepSelection(selection, model, id))} />
    </div>
  );
}

/**
 * A provider that needs you, in place of its list (board 2O3S-0 state 4): what is missing (v1 getProviderStatusMessage
 * semantics) and the next step. Sign in / Install / Repair starts it on the host and opens Settings > Providers on the
 * provider, where the flow continues (board 1Q0P-2); its models stay below, dimmed and not pickable.
 */
function NeedsYouPanel({ entry, need, onDone }: { entry: ServerProviderEntry; need: "sign-in" | "install" | "repair"; onDone: () => void }) {
  const t = useWebT();
  const call = useProviderCall();
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const name = titleParts(entry).name;
  const heading = need === "sign-in" ? t("providers.modelChip.needsSignIn", { name }) : need === "install" ? t("providers.modelChip.notInstalled", { name }) : t("providers.modelChip.needsRepair", { name });
  const body = need === "sign-in" ? t("providers.modelChip.bodySignIn")
    : need === "install" ? t("providers.modelChip.bodyInstall")
    : t("providers.modelChip.bodyRepair", { message: entry.probe.message ?? t("providers.modelChip.cantStart") });
  const action = need === "sign-in" ? t("providers.auth.signIn") : need === "install" ? t("providers.action.install") : t("providers.action.reinstall");
  const can = need === "sign-in" ? entry.setup?.canAuthenticate !== false : entry.setup?.canInstall === true;
  const go = async () => {
    setBusy(true); setFailure(null);
    await (async () => {
      try {
        if (need === "sign-in") await call("providerAuth.start", { instanceId: entry.instanceId });
        else await call("providerInstall.start", { instanceId: entry.instanceId });
        onDone();
        openProviders({ instanceId: entry.instanceId });
      } catch (e) {
        setFailure(e instanceof Error ? e.message : String(e));
      }
    })().finally(() => setBusy(false));
  };
  return (
    <>
      <div data-needs-you={entry.instanceId} style={{ display: "flex", flexDirection: "column", gap: 4, paddingBottom: 12, paddingInline: 10, paddingTop: 10 }}>
        <div style={{ alignItems: "center", display: "flex", gap: 8 }}>
          <Logo icon={iconOf(entry)} />
          <span style={text(14, INK, 600)}>{heading}</span>
        </div>
        <div style={text(12, MUTED)}>{body}</div>
        <div style={{ display: "flex", gap: 6, marginTop: 8 }}>
          {can ? (
            <button type="button" disabled={busy} onClick={() => void go()}
              style={{ all: "unset", alignItems: "center", backgroundColor: INK, borderRadius: 8, cursor: busy ? "default" : "pointer", display: "flex", height: 28, paddingInline: 12, opacity: busy ? 0.6 : 1 }}>
              <span style={text(12, "var(--goat2-primary-ink, #FFFFFF)", 600)}>{action}</span>
            </button>
          ) : null}
          <button type="button" onClick={() => { onDone(); openProviders({ instanceId: entry.instanceId }); }}
            style={{ all: "unset", alignItems: "center", borderRadius: 8, boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset", cursor: "pointer", display: "flex", height: 28, paddingInline: 12 }}>
            <span style={text(12, INK, 500)}>{t("providers.modelChip.openProviders")}</span>
          </button>
        </div>
        {failure ? <div role="alert" style={text(12, "var(--goat2-danger, #D83A3A)")}>{failure}</div> : null}
      </div>
      <div style={{ backgroundColor: LINE, flexShrink: 0, height: 1, marginBottom: 4, marginInline: 10, marginTop: 2 }} />
    </>
  );
}

function Star({ filled, size = 14 }: { filled: boolean; size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden="true">
      <path d="m12 2 3.09 6.26L22 9.27l-5 4.87 1.18 6.88L12 17.77l-6.18 3.25L7 14.14 2 9.27l6.91-1.01L12 2z" fill={filled ? INK : "none"} stroke={filled ? INK : FAINT} strokeWidth="1.8" strokeLinejoin="round" />
    </svg>
  );
}

/**
 * A rail button (30px). A provider that needs you: icon dimmed (0.55 for crisp contrast on dark surfaces), status dot
 * at full opacity (board 2O3S-0). A provider a started thread's lock rules out: disabled at half opacity (v1
 * ModelPickerSidebar.tsx:139-160), unless it needs you: its tab then opens the sign-in panel (owner 2026-11-30). The
 * chosen tab is a tonal tile, with no side bar and no divider line.
 */
function RailButton({ children, label, active, need = null, lockedOut = false, description, railId, add = false, onClick }: { children: ReactNode; label: string; active: boolean; need?: NeedsYou | null; lockedOut?: boolean; description?: string | undefined; railId?: string; add?: boolean; onClick: () => void }) {
  const needs = need !== null;
  const ring = active ? "var(--surface-row-selected, var(--goat2-popover-selected))" : "var(--surface-bevel-outer, var(--goat2-surface-muted))";
  const off = lockedOut && !needs;
  return (
    <HintTooltip label={description ? label + ". " + description : label}>
      <button type="button" data-rail-btn="" data-rail-add={add ? "" : undefined} aria-pressed={add ? undefined : active} aria-label={label} aria-description={description} aria-disabled={off || undefined} data-locked-out={off ? "" : undefined} data-rail-provider={railId}
        onClick={off ? undefined : onClick} style={{ cursor: off ? "not-allowed" : "pointer", ...(off ? { opacity: 0.5 } : {}) }}>
        <span style={{ alignItems: "center", display: "flex", height: 15, justifyContent: "center", width: 15, ...(needs ? { opacity: 0.55 } : {}) }}>{children}</span>
        {need ? <StatusDot ring={ring} need={need} corner="tile" /> : null}
      </button>
    </HintTooltip>
  );
}

