// The model picker of composer controls v23 (Wave 5E), split out of ModelChip.tsx: one recessed tray with three fixed,
// full-height columns, so the panel keeps the same size for every model. Left, the provider rail (Favorites, the
// providers you added with their status dots, + to add one anchored at the bottom) scrolls on its own. In the middle,
// the only raised card: a borderless search line, the model list (the selected model reads as a tonal row with a heavier
// name, no check mark; a star shows on hover and stays when starred) and a 36px footer where speed and every other
// option are dropdowns. Right, on the tray itself, the vertical effort fader with the Persistent (∞) switch on top.
// A provider with several accounts is one rail icon: the list header switches between them (AccountSwitcher.tsx), and a
// bar under the footer says when the chosen model runs on another account than the default.
// A provider that needs you says what is missing above its dimmed list, with one button (ModelPickerSetup.tsx), in its own
// tab, in search and in Favorites. A provider that is ready but lists no models offers a refresh (NoModelsYet below).
import "../i18n/groups/providers.ts";
import { useRef, useState, type ReactNode } from "react";
import { useWebT } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { HintTooltip } from "../HintTooltip.tsx";
import { useMinuteNow } from "../mux/minuteNow.ts";
import { favoriteKey, toggleFavorite, useFavorites } from "./favorites.ts";
import { canOpenProviders, openProviders } from "./navigation.ts";
import type { MachineRef } from "@goat2/contracts-rs";
import { addedProviders, providerState, title, titleParts, iconOf } from "./view.ts";
import { useAction, useProviderCall } from "./context.tsx";
import { ModelPickerSetup, setupFirstLabel } from "./ModelPickerSetup.tsx";
import type { ServerProviderEntry, ServerProviderModel } from "./wire.ts";
import { findCatalogModel, type Selection } from "./defaultSelection.ts";
import { Button, ErrorLine, FAINT, INK, MUTED, Logo, text } from "./ui.tsx";
import { lockedProviderReason, matchesProviderLock, type ProviderLock } from "./lock.ts";
import { useAccountView, useProviderOrder } from "./providerOrder.ts";
import { ModelCapabilityPills, ProviderLoginBadge, translateTrait } from "./ModelCatalogBadges.tsx";
import { localizeHostError } from "../i18n/hostErrors";
import { accountGroupKey, accountsOf, isPaused, refusesWork, usesApiKey } from "./accounts.ts";
import { AccountMenu, AccountOverrideBar, AccountSwitcherPill, useAccountName, type AccountScope } from "./AccountSwitcher.tsx";
import {
  ProviderSourceMenu,
  ProviderSourceSwitcherPill,
  modelMatchesProviderSource,
  resolveActiveProviderSource,
  sourceForModel,
} from "./ProviderSourceSwitcher.tsx";
import { NoProvidersPanel } from "./ModelPickerNoProviders.tsx";
import type { PersistenceChoice } from "./PersistenceToggle.tsx";
import { applyOption, applySpeed, persisted, remainingOptions, resolveEffortTrack, resolveSpeed } from "./effortModel.ts";
import { EffortSlider } from "./EffortSliders.tsx";
import { FooterDropdown, PersistentButton, shortEffortLabel } from "./composerChoices.tsx";
import { SpeedGlyph } from "./composerGlyphs.tsx";
import { effortStepSelection } from "./ComposerEffortPopover.tsx";
import { needsYou, StatusDot, setupUnderWay, type NeedsYou } from "./modelPickerStatus.tsx";
import "./composerControls.css";

/** Default choices whose name says nothing on its own: the footer shows the option's name instead. */
const GENERIC_DEFAULT = /^(standard|default|normal|none|auto)$/i;

/**
 * The 3-column model picker (v23): provider rail, the raised list card with its dropdown footer, and the effort fader.
 * Opens on the currently selected model's provider tab without auto-focusing Search; picking a model keeps the panel
 * open so effort, speed and options follow it.
 */
export function ModelPicker({ entries, loaded = true, selection, activeSelection, width, onPick, onClose, locked = null, switchingStopsTurn = false, remote = false, machine = null, onOpenProviders, persistence, accountScope = "here" }: {
  accountScope?: AccountScope;
  persistence?: PersistenceChoice | undefined;
  /** The list came from another machine (its name may be unknown). */
  remote?: boolean;
  /** The other machine these providers belong to; null for this machine. */
  machine?: MachineRef | null;
  onOpenProviders?: (() => void) | undefined;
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
  const savedOrder = useProviderOrder({ scoped: false });
  const providerOrder = savedOrder.order;
  // Accounts: one rail icon per driver, numbered and defaulted as the machine that owns them says. When it is not known
  // which machine that is, they keep their built-in order and offer no "Set default".
  const { view: accountView, setDefault: saveDefault } = useAccountView({ elsewhere: remote || machine !== null, machine });
  // Providers ruled out by a started thread's lock sort last and stay disabled with a clear reason.
  const added = addedProviders(entries, [], [], providerOrder).filter((e) => e.enabled && (e.instanceId === selection.instanceId || !isPaused(e, accountView)));
  const providers = [...added.filter((e) => matchesProviderLock(e, locked)), ...added.filter((e) => !matchesProviderLock(e, locked))];
  const accountName = useAccountName();
  const now = useMinuteNow();
  // The account whose list shows in each group, once the person switched it here.
  const [viewed, setViewed] = useState<Readonly<Record<string, string>>>({});
  const [accountMenu, setAccountMenu] = useState(false);
  const accountPill = useRef<HTMLButtonElement>(null);
  const [selectedSourceByInstance, setSelectedSourceByInstance] = useState<Readonly<Record<string, string>>>({});
  const [sourceMenu, setSourceMenu] = useState(false);
  const sourcePill = useRef<HTMLButtonElement>(null);
  const groups = [...new Set(providers.map(accountGroupKey))].flatMap((key) => {
    const first = providers.find((p) => accountGroupKey(p) === key);
    if (!first) return [];
    const accounts = accountsOf(entries, first, accountView);
    const on = accounts.filter((a) => a.enabled && (a.instanceId === selection.instanceId || !isPaused(a, accountView)));
    const shown = on.find((a) => a.instanceId === viewed[key]) ?? on.find((a) => a.instanceId === selection.instanceId) ?? on[0] ?? first;
    return [{ key, accounts, shown }];
  });
  const groupOf = (instanceId: string) => groups.find((g) => g.accounts.some((a) => a.instanceId === instanceId));
  const [query, setQuery] = useState("");
  const q = query.trim().toLowerCase();
  // #5664: no provider is on, so there is nothing to pick yet: the list says so (ModelPickerNoProviders.tsx). A list that
  // has not arrived says it is loading instead.
  const noProviders = providers.length === 0 && !q;
  // Default to the currently selected model's provider, falling back to first unlocked provider or Favorites.
  const defaultTab = groups.find((g) => g.accounts.some((a) => a.enabled && a.instanceId === selection.instanceId) && matchesProviderLock(g.shown, locked))?.key
    ?? groups.find((g) => matchesProviderLock(g.shown, locked))?.key ?? "favorites";
  const [selectedTab, setSelectedTab] = useState<string | null>(null);
  const active =
    selectedTab === "favorites"
      ? "favorites"
      : selectedTab !== null && groups.some((g) => g.key === selectedTab && (matchesProviderLock(g.shown, locked) || needsYou(g.shown) !== null))
        ? selectedTab
        : defaultTab;
  const scroller = useRef<HTMLDivElement>(null);
  const selectTab = (key: string) => {
    if (query) setQuery("");
    setAccountMenu(false);
    setSourceMenu(false);
    setSelectedTab(key);
    if (scroller.current) scroller.current.scrollTop = 0;
  };
  const activeGroup = !q && active !== "favorites" ? groups.find((g) => g.key === active) : undefined;
  const activeProviderSource = activeGroup
    ? resolveActiveProviderSource(
        activeGroup.shown,
        selection.instanceId === activeGroup.shown.instanceId ? selection.model : null,
        selectedSourceByInstance[activeGroup.shown.instanceId] ?? null,
      )
    : null;

  // Settings > Providers opens on the machine this picker belongs to, never on the one Settings showed last.
  const leaveFor = (target: { view?: "add"; instanceId?: string }) => {
    onClose();
    onOpenProviders?.();
    openProviders({ ...target, scopeMachine: machine?.nodeId ?? null });
  };

  type Row = { entry: ServerProviderEntry; model: ServerProviderModel };
  // Rows with one setup strip above them, or rows that need none. Favorites mixes providers, so it can hold several.
  type Block = { entry: ServerProviderEntry; need: NeedsYou | null; rows: Row[] };
  type Section = { key: string; title: string; entry: ServerProviderEntry | null; handoffHint: boolean; blocks: Block[] };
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
      const matched = p.probe.models.filter((m) => `${m.name} ${m.slug} ${m.subProvider ?? ""} ${title(p)}`.toLowerCase().includes(q));
      const need = needsYou(p);
      // A provider that needs a step may list no models yet: searching its name still finds the step.
      const awaitsSetup = need !== null && p.probe.models.length === 0 && title(p).toLowerCase().includes(q);
      if (matched.length === 0 && !awaitsSetup) continue;
      sections.push({ key: p.instanceId, title: title(p), entry: p, handoffHint: switchesProviderWithHandoff(p), blocks: [{ entry: p, need, rows: sortStarredFirst(p, matched) }] });
    }
  } else if (active === "favorites" && !noProviders) {
    // Dedicated Favorites tab: always reachable even when empty; lists only starred models from unlocked providers.
    // The rows keep their order; a provider that needs a step has its strip right above its own dimmed rows.
    const blocks: Block[] = [];
    for (const p of providers) {
      if (!matchesProviderLock(p, locked)) continue;
      const rows = p.probe.models.filter((m) => favoriteSet.has(favoriteKey(p.instanceId, m.slug))).map((model) => ({ entry: p, model }));
      if (rows.length === 0) continue;
      const need = needsYou(p);
      const above = blocks.at(-1);
      if (above && (need === null ? above.need === null : sharesInstall(above, { entry: p, need }))) above.rows.push(...rows);
      else blocks.push({ entry: p, need, rows });
    }
    sections.push({ key: "favorites", title: t("providers.modelChip.favorites"), entry: null, handoffHint: false, blocks });
  } else {
    // Per-provider single-tab view: render ONLY the selected provider (never concatenate other providers below it).
    const group = activeGroup;
    const p = group?.shown;
    if (group && p) {
      const sources = p.probe.providerSources;
      let visibleModels = p.probe.models;
      if (activeProviderSource && sources && sources.length > 0) {
        const filtered = p.probe.models.filter((m) => modelMatchesProviderSource(m, activeProviderSource));
        const hasSourceMetadata = p.probe.models.some(
          (m) => Boolean(m.subProvider?.trim()) || sources.some((src) => modelMatchesProviderSource(m, src)),
        );
        visibleModels = filtered.length > 0 || !activeProviderSource.available || hasSourceMetadata ? filtered : p.probe.models;
      }
      sections.push({ key: p.instanceId, title: group.accounts.length > 1 ? titleParts(p).name : title(p), entry: p, handoffHint: switchesProviderWithHandoff(p), blocks: [{ entry: p, need: needsYou(p), rows: sortStarredFirst(p, visibleModels) }] });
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
    const matchedSource = sourceForModel(entry, model);
    if (matchedSource) {
      if (!matchedSource.available) return;
      setSelectedSourceByInstance((prev) => ({ ...prev, [entry.instanceId]: matchedSource.id }));
    }
    if (entry.instanceId === selection.instanceId && (current ? current.slug === model.slug : model.slug === selection.model)) return;
    // A model with a Fast switch goes out with Fast stated, as the chip shows it (v1 withImplicitFastModeDefault).
    onPick(persisted({ instanceId: entry.instanceId, model: model.slug }, model));
  };
  // The same model on another account of the same provider; that account's default model when it does not have this one.
  const onAccount = (entry: ServerProviderEntry): Selection | null => {
    const same = findCatalogModel(entry.probe.models, selection.model);
    const model = same ?? entry.probe.models.find((m) => m.isDefault) ?? entry.probe.models[0];
    if (!model || needsYou(entry) !== null || refusesWork(entry, accountView)) return null;
    return persisted({ instanceId: entry.instanceId, model: model.slug, ...(same && selection.options?.length ? { options: selection.options } : {}) }, model);
  };
  const switchAccount = (key: string, entry: ServerProviderEntry) => {
    setViewed((v) => ({ ...v, [key]: entry.instanceId }));
    setAccountMenu(false);
    accountPill.current?.focus();
    // Another provider's accounts only change which list shows; picking a model there moves the thread.
    if (groupOf(selection.instanceId)?.key !== key || entry.instanceId === selection.instanceId) return;
    const next = onAccount(entry);
    if (next) onPick(next);
  };
  const [orderError, setOrderError] = useState<string | null>(null);
  const setDefault = saveDefault === null ? null : (entry: ServerProviderEntry) => {
    setOrderError(null);
    void saveDefault(entries, entry).then(setOrderError);
  };
  // The bar goes with its own buttons, so the focus moves to the switcher, or to the search where no switcher shows.
  const searchInput = useRef<HTMLInputElement>(null);
  const leaveBar = () => (accountPill.current ?? searchInput.current)?.focus();
  // The bar shows only while the chosen model runs on an account other than the default.
  const chosenGroup = groupOf(selection.instanceId);
  const chosenAt = chosenGroup ? chosenGroup.accounts.findIndex((a) => a.instanceId === selection.instanceId) : -1;
  const chosenAccount = chosenGroup && chosenAt > 0 ? chosenGroup.accounts[chosenAt] : undefined;
  const defaultAccount = chosenGroup?.accounts[0];
  const revertTo = defaultAccount ? onAccount(defaultAccount) : null;
  const headerStyle = { ...text(12, FAINT, 500), letterSpacing: "0.02em", lineHeight: "16px" } as const;
  const footerSpeed = resolveSpeed(selection, current);
  const footerOptions = remainingOptions(selection, current);
  return (
    <div role="dialog" aria-label={t("providers.modelChip.choose")} data-model-panel="" data-model-tray="" onKeyDown={onKeyDown} style={{ height: 360, width }}>
      <div role="group" aria-label={t("providers.sidebar.title")} data-model-rail="">
        <div data-model-rail-scroll="">
          <RailButton label={t("providers.modelChip.favorites")} active={!q && active === "favorites"} onClick={() => selectTab("favorites")}><Star filled={!q && active === "favorites"} size={14} /></RailButton>
          <div data-model-rail-sep="" aria-hidden="true" />
          {groups.map(({ key, accounts, shown: p }) => {
            const name = accounts.length > 1 ? titleParts(p).name : title(p);
            return (
            // v1 ModelPickerSidebar.tsx:149-155: an unavailable provider says why first, then a locked-out one gives the lock's reason.
            <RailButton key={key} railId={key} label={needsYou(p) ? t("providers.modelChip.needsYouLabel", { name }) : matchesProviderLock(p, locked) ? name : lockedProviderReason(p, locked)}
              active={!q && active === key} onClick={() => selectTab(key)}
              need={needsYou(p)} underWay={setupUnderWay(p)} lockedOut={!matchesProviderLock(p, locked)}
              description={needsYou(p) && !matchesProviderLock(p, locked) ? lockedProviderReason(p, locked) : undefined}>
              <Logo icon={iconOf(p)} size={15} />
            </RailButton>
            );
          })}
        </div>
        {!remote && canOpenProviders() && <RailButton label={t("providers.addProvider")} active={false} add onClick={() => leaveFor({ view: "add" })}>
          <svg width="14" height="14" viewBox="0 0 16 16" aria-hidden="true"><path d="M8 3.2v9.6M3.2 8h9.6" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" /></svg>
        </RailButton>}
      </div>
      <div data-model-hero="">
        <label data-model-search="">
          <svg width="13" height="13" viewBox="0 0 16 16" aria-hidden="true"><circle cx="7.2" cy="7.2" r="4.8" fill="none" stroke="currentColor" strokeWidth="1.5" /><path d="m11 11 3 3" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" /></svg>
          <input ref={searchInput} aria-label={t("providers.modelChip.searchModels")} placeholder={t("providers.modelChip.searchModels")} value={query}
            onChange={(e) => { setQuery(e.target.value); setAccountMenu(false); setSourceMenu(false); if (scroller.current) scroller.current.scrollTop = 0; }} />
        </label>
        <div ref={scroller} data-model-list="">
          {sections.map((s) => (
            // One section per provider, whichever of its accounts shows: the switcher in it keeps the focus.
            <div key={activeGroup?.key ?? s.key} role="group" aria-label={s.title} data-model-section={s.key}>
              <div style={{ paddingBottom: 3, paddingInline: 8, paddingTop: 7 }}>
                <div style={{ alignItems: "center", display: "flex", gap: 6, justifyContent: "space-between" }}>
                  <div style={headerStyle}>{s.title}</div>
                  <div style={{ alignItems: "center", display: "flex", gap: 4 }}>
                    {activeGroup && activeGroup.accounts.length > 1 && s.entry ? (
                      <AccountSwitcherPill account={s.entry} view={accountView} position={activeGroup.accounts.indexOf(s.entry) + 1} open={accountMenu} now={now} buttonRef={accountPill} onToggle={() => { setSourceMenu(false); setAccountMenu((o) => !o); }} />
                    ) : null}
                    {activeGroup && activeProviderSource && s.entry && (s.entry.probe.providerSources?.length ?? 0) > 0 ? (
                      <ProviderSourceSwitcherPill provider={s.title} source={activeProviderSource} open={sourceMenu} buttonRef={sourcePill} onToggle={() => { setAccountMenu(false); setSourceMenu((o) => !o); }} />
                    ) : !(activeGroup && activeGroup.accounts.length > 1) && s.entry && !s.entry.cloudName && needsYou(s.entry) === null ? <ProviderLoginBadge entry={s.entry} /> : null}
                  </div>
                </div>
                {s.handoffHint ? (
                  <div data-handoff-hint="" style={{ ...text(12, FAINT), marginTop: 2 }}>
                    {handoffHintText}
                  </div>
                ) : null}
              </div>
              {s.blocks.map((b, at) => (
                <div key={b.entry.instanceId} style={at > 0 ? { marginTop: 6 } : undefined}>
                  {/* The strip names only the provider: with several accounts, Favorites says which one it is about. */}
                  {b.need && s.key === "favorites" && (groupOf(b.entry.instanceId)?.accounts.length ?? 1) > 1 && b.rows.every((r) => r.entry === b.entry) ? (
                    <div data-needs-you-account="" style={{ ...headerStyle, paddingBottom: 2, paddingInline: 8, paddingTop: 4 }}>{title(b.entry)}</div>
                  ) : null}
                  {b.need ? <ModelPickerSetup entry={b.entry} need={b.need} machine={machine} remote={remote} onOpen={() => leaveFor({ instanceId: b.entry.instanceId })} /> : null}
                  {b.rows.length > 0 ? (
                    <div role="list" aria-label={t("providers.modelChip.sectionModels", { name: s.key === "favorites" ? [...new Set(b.rows.map((r) => title(r.entry)))].join(", ") : s.title })} style={{ display: "flex", flexDirection: "column", gap: 1 }}>
                      {b.rows.map(({ entry, model }) => {
                        const selected = entry.instanceId === selection.instanceId && (current ? current.slug === model.slug : model.slug === selection.model);
                        const fav = favoriteSet.has(favoriteKey(entry.instanceId, model.slug));
                        const lockedOut = !matchesProviderLock(entry, locked);
                        const modelSource = sourceForModel(entry, model);
                        const sourceUnavailable = modelSource !== null && !modelSource.available;
                        const blocked = lockedOut || needsYou(entry) !== null || sourceUnavailable;
                        const rowHandoffHint = !blocked && entry.instanceId !== runningSelection.instanceId && (locked?.handoff === true || switchingStopsTurn);
                        const showSearchSource = Boolean(q) && Boolean(model.subProvider) && (entry.probe.providerSources?.length ?? 0) > 0;
                        const blockedHint = lockedOut
                          ? lockedProviderReason(entry, locked)
                          : sourceUnavailable
                            ? `${modelSource.label}: ${modelSource.status ?? t("providers.source.unavailable")}`
                            : blocked
                              ? setupFirstLabel(t, needsYou(entry), title(entry), machine?.name.trim() || null)
                              : rowHandoffHint
                                ? handoffHintText
                                : undefined;
                        // Selection reads as a tonal fill and a heavier name (no check mark), as in the v23 picker.
                        return (
                          <div key={entry.instanceId + "/" + model.slug} role="listitem" data-model-row-item="" data-selected={selected ? "true" : undefined}
                            style={{ opacity: blocked ? 0.5 : 1 }}>
                            <HintTooltip label={blockedHint} describe>
                              <button type="button" data-model-row="" aria-pressed={selected} disabled={blocked} onClick={() => pick(entry, model)}
                                style={{ all: "unset", alignItems: "center", display: "flex", flex: "1 1 0%", gap: 6, minWidth: 0, cursor: blocked ? "default" : "pointer", ...text(13, INK, selected ? 600 : undefined) }}>
                                {s.key === "favorites" ? <Logo icon={iconOf(entry)} size={13} /> : null}
                                <span style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                                  {model.name}{s.key === "favorites" ? <span style={{ color: selected ? MUTED : FAINT }}> · {title(entry)}</span> : showSearchSource ? <span style={{ color: selected ? MUTED : FAINT }}> · {model.subProvider}</span> : null}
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
                    </div>
                  ) : b.need === null ? (
                    <NoModelsYet entry={b.entry} ownMachine={!remote && machine === null} onOpen={!remote && canOpenProviders() ? () => leaveFor({ instanceId: b.entry.instanceId }) : null} />
                  ) : null}
                </div>
              ))}
              {s.blocks.length === 0 ? <div style={{ ...text(12, FAINT), padding: "4px 9px" }}>{t("providers.modelChip.starHint")}</div> : null}
            </div>
          ))}
          {orderError ? <div role="alert" style={{ ...text(12, "var(--signal-danger)"), padding: "4px 9px" }}>{t("providers.order.saveFailed", { error: localizeHostError(orderError) })}</div> : null}
          {noProviders ? (loaded ? <NoProvidersPanel remote={remote} onAdd={canOpenProviders() ? () => leaveFor({ view: "add" }) : null} /> : <div data-providers-loading="" style={{ ...text(12, FAINT), padding: "8px 9px" }}>{t("providers.modelChip.loading")}</div>) : sections.length === 0 ? <div style={{ ...text(12, FAINT), padding: "8px 9px" }}>{q ? t("providers.modelChip.noMatch") : t("providers.modelChip.starHint")}</div> : null}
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
        {chosenAccount ? (
          <AccountOverrideBar name={accountName(chosenAccount, chosenAt + 1)} scope={accountScope}
            onSaveDefault={setDefault && !isPaused(chosenAccount, accountView) && !usesApiKey(chosenAccount) ? () => { leaveBar(); setDefault(chosenAccount); } : null}
            onRevert={revertTo && chosenGroup ? () => { leaveBar(); setViewed((v) => ({ ...v, [chosenGroup.key]: revertTo.instanceId })); onPick(revertTo); } : null} />
        ) : null}
        {accountMenu && activeGroup && activeGroup.accounts.length > 1 ? (
          <AccountMenu accounts={activeGroup.accounts} view={accountView} active={activeGroup.shown.instanceId} now={now} buttonRef={accountPill}
            onPick={(entry) => switchAccount(activeGroup.key, entry)} onSetDefault={setDefault}
            onClose={(refocus) => { setAccountMenu(false); if (refocus) accountPill.current?.focus(); }} />
        ) : null}
        {sourceMenu && activeGroup && activeProviderSource && (activeGroup.shown.probe.providerSources?.length ?? 0) > 0 ? (
          <ProviderSourceMenu
            provider={title(activeGroup.shown)}
            sources={activeGroup.shown.probe.providerSources ?? []}
            activeId={activeProviderSource.id}
            buttonRef={sourcePill}
            onPick={(source) => {
              setSelectedSourceByInstance((prev) => ({ ...prev, [activeGroup.shown.instanceId]: source.id }));
              setSourceMenu(false);
              if (scroller.current) scroller.current.scrollTop = 0;
              sourcePill.current?.focus();
            }}
            onClose={(refocus) => {
              setSourceMenu(false);
              if (refocus) sourcePill.current?.focus();
            }}
          />
        ) : null}
      </div>
      <EffortFaderColumn selection={selection} model={current} persistence={persistence} onPick={onPick} />
    </div>
  );
}

type SetupStep = { readonly entry: ServerProviderEntry; readonly need: NeedsYou | null };

/** Two accounts of one provider that both wait for the same program: one install serves both. An account with its own
 * program path is not helped by that install, so it keeps its own strip. */
function sharesInstall(a: SetupStep, b: SetupStep): boolean {
  return a.need === "install" && b.need === "install" && accountGroupKey(a.entry) === accountGroupKey(b.entry)
    && ![a.entry, b.entry].some((e) => e.config?.includes("binaryPath"));
}

/**
 * A provider that is ready but lists no models: says so, checks it again, or opens its page in Settings > Providers.
 * A picker for another machine (ownMachine false) offers no refresh, because the call may go to this machine's host:
 * ScopedProviderEntries keeps its port.
 */
function NoModelsYet({ entry, ownMachine, onOpen }: { entry: ServerProviderEntry; ownMachine: boolean; onOpen: (() => void) | null }) {
  const t = useWebT();
  const call = useProviderCall();
  const act = useAction();
  const canRefresh = ownMachine && entry.enabled && entry.probe.installed && providerState(entry).busy === null;
  return (
    <div data-no-models={entry.instanceId} style={{ display: "flex", flexDirection: "column", gap: 6, paddingBlock: "4px 10px", paddingInline: 8 }}>
      <div style={text(12, MUTED)}>{t("providers.modelChip.noModelsYet")}</div>
      {canRefresh || onOpen ? (
        <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
          {canRefresh ? (
            <Button actionId="refresh-models" disabled={act.busy !== null} onClick={() => void act.run("refresh-models", () => call("server.refreshProviders", { instanceId: entry.instanceId }))}>
              {t(act.busy ? "providers.models.refreshing" : "providers.models.refresh")}
            </Button>
          ) : null}
          {onOpen ? <Button actionId="open-providers" onClick={onOpen}>{t("providers.modelChip.openProviders")}</Button> : null}
        </div>
      ) : null}
      <ErrorLine error={act.error} />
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
function RailButton({ children, label, active, need = null, underWay = false, lockedOut = false, description, railId, add = false, onClick }: { children: ReactNode; label: string; active: boolean; need?: NeedsYou | null; underWay?: boolean; lockedOut?: boolean; description?: string | undefined; railId?: string; add?: boolean; onClick: () => void }) {
  const needs = need !== null;
  const ring = active ? "var(--surface-row-selected, var(--goat2-popover-selected))" : "var(--surface-bevel-outer, var(--goat2-surface-muted))";
  const off = lockedOut && !needs;
  return (
    <HintTooltip label={description ? label + ". " + description : label}>
      <button type="button" data-rail-btn="" data-rail-add={add ? "" : undefined} aria-pressed={add ? undefined : active} aria-label={label} aria-description={description} aria-disabled={off || undefined} data-locked-out={off ? "" : undefined} data-rail-provider={railId}
        onClick={off ? undefined : onClick} style={{ cursor: off ? "not-allowed" : "pointer", ...(off ? { opacity: 0.5 } : {}) }}>
        <span style={{ alignItems: "center", display: "flex", height: 15, justifyContent: "center", width: 15, ...(needs ? { opacity: 0.55 } : {}) }}>{children}</span>
        {need ? <StatusDot ring={ring} need={need} underWay={underWay} corner="tile" /> : null}
      </button>
    </HintTooltip>
  );
}

