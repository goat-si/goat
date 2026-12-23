// "Add a provider" (board 1QAN-2): one catalog in the main pane. Built-in kinds, v1's local presets, the ACP registry
// and cloud platforms, ordered On this Mac -> More, with outcome badges and the All / Ready on this Mac / Cloud filters.
import { useState } from "react";
import type { ServerProviderEntry } from "./wire.ts";
import { useProviderCall } from "./context.tsx";
import { catalog, type CatalogFilter, type CatalogItem } from "./view.ts";
import { addCustomAcpAgent, isAddableCatalogItem, performCatalogItem, useAcpRegistrySearch, useCatalogAction, useCopyFeedback } from "./catalogActions.ts";
import { useCatalogRecheck } from "./catalogRecheck.ts";
import { Button, ErrorLine, FAINT, INK, LINE, LinkButton, Logo, MUTED, Plus, Row, text } from "./ui.tsx";
import { openUrl } from "./ProviderDetail.tsx";
import { useWebLocale, useWebT, type WebTranslationKey } from "../i18n/index.ts";

const FILTERS: Array<[CatalogFilter, WebTranslationKey]> = [["all", "providers.catalog.filter.all"], ["ready", "providers.catalog.filter.ready"], ["cloud", "providers.catalog.filter.cloud"]];

export function Catalog({
  entries,
  keptOff,
  hidden,
  onAdded,
  initialCustomName,
}: {
  entries: ServerProviderEntry[];
  keptOff: string[];
  hidden: string[];
  onAdded: (instanceId: string) => void;
  initialCustomName?: string | undefined;
}) {
  const tr = useWebT();
  // catalog() words badges and blurbs in locale, so React Compiler caches the rows on it too: a language switch (or a
  // catalog that finished loading) rebuilds them.
  const locale = useWebLocale();
  const call = useProviderCall();
  const { running: busy, error } = useCatalogAction();
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<CatalogFilter>("all");
  const { registry, registryError } = useAcpRegistrySearch(query, true);
  const copy = useCopyFeedback();
  const [customOpen, setCustomOpen] = useState(Boolean(initialCustomName));
  const [customName, setCustomName] = useState(initialCustomName ?? "");
  const [customCommand, setCustomCommand] = useState("");
  const [customArgs, setCustomArgs] = useState("");
  // Whether any built-in CLI is missing here, whatever the search and filter show: a CLI installed in a terminal
  // meanwhile is picked up when the catalog opens or the window comes back.
  const missing = catalog(entries, keptOff, [], "all", "", hidden).some((i) => i.recheck);
  const recheck = useCatalogRecheck(missing);
  // After the last hook, so React Compiler caches the rows.
  const items = catalog(entries, keptOff, registry, filter, query, hidden, locale);
  const mac = items.filter((i) => i.section === "mac");
  const more = items.filter((i) => i.section === "more");
  const firstAction = items.find(isAddableCatalogItem)?.key;

  const perform = (i: CatalogItem) => {
    void performCatalogItem(call, entries, i, onAdded, copy.report);
  };
  const addCustomAgent = () => {
    void addCustomAcpAgent(
      call,
      entries,
      { name: customName, commandPath: customCommand, commandArgs: customArgs },
      onAdded,
    ).then((ok) => {
      if (!ok) return;
      setCustomName("");
      setCustomCommand("");
      setCustomArgs("");
      setCustomOpen(false);
    });
  };

  return (
    <div data-provider-catalog="" data-settings-ld-pad="" style={{ display: "flex", flexDirection: "column", maxWidth: 760, paddingBlock: 28, paddingInline: 32, width: "100%", boxSizing: "border-box" }}>
      <h1 style={{ margin: 0, ...text(20, INK, 600) }}>{tr("providers.addProvider")}</h1>
      <div style={{ ...text(13, MUTED), marginTop: 4 }}>{tr("providers.catalog.subtitle")}</div>
      <label style={{ alignItems: "center", backgroundColor: "var(--goat2-input-bg, #F3F3F3)", borderRadius: 10, display: "flex", flexShrink: 0, gap: 8, height: 36, marginTop: 16, paddingInline: 12 }}>
        <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true"><circle cx="11" cy="11" r="7" fill="none" stroke={FAINT} strokeWidth="2" /><path d="m20 20-3.5-3.5" stroke={FAINT} strokeWidth="2" strokeLinecap="round" /></svg>
        <input aria-label={tr("providers.catalog.search")} placeholder={tr("providers.catalog.search")} value={query} onChange={(e) => setQuery(e.target.value)}
          style={{ all: "unset", flex: 1, ...text(13) }} />
      </label>
      <div role="group" aria-label={tr("providers.catalog.filterGroup")} style={{ display: "flex", gap: 8, marginTop: 12 }}>
        {FILTERS.map(([id, labelKey]) => (
          <button key={id} type="button" aria-pressed={filter === id} onClick={() => setFilter(id)}
            style={{ all: "unset", boxSizing: "border-box", alignItems: "center", borderRadius: 99, display: "flex", height: 28, paddingInline: 12, cursor: "pointer",
              ...(filter === id ? { backgroundColor: INK } : { boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset" }) }}>
            <span style={text(12, filter === id ? "var(--goat2-primary-ink, #FFFFFF)" : INK, 500)}>{tr(labelKey)}</span>
          </button>
        ))}
      </div>
      <ErrorLine error={error ?? recheck.error} />
      {mac.length > 0 ? <Group title={tr("providers.catalog.groupMac")} first items={mac} primary={firstAction} busy={busy} copied={copy.copied} copyFailed={copy.failed} recheck={recheck} onAct={perform} onCopy={copy.copy} /> : null}
      {more.length > 0 ? <Group title={tr("providers.catalog.groupMore")} items={more} primary={firstAction} busy={busy} copied={copy.copied} copyFailed={copy.failed} recheck={recheck} onAct={perform} onCopy={copy.copy} /> : null}
      {items.length === 0 ? <div style={{ ...text(13, MUTED), marginTop: 16 }}>{query ? tr("providers.catalog.noMatchQuery", { query }) : tr("providers.catalog.noMatchFilter")}</div> : null}
      {registryError ? <div style={{ ...text(12, FAINT), marginTop: 8 }}>{tr("providers.catalog.registryUnavailable", { reason: registryError })}</div> : null}
      <div style={{ display: "flex", flexDirection: "column", gap: 10, marginTop: 14, paddingInline: 4 }}>
        <div style={{ alignItems: "center", display: "flex", gap: 8 }}>
          <LinkButton onClick={() => setCustomOpen((o) => !o)} expanded={customOpen} disabled={busy !== null}>
            <Plus /><span style={text(13, INK, 500)}>{tr("providers.catalog.customToggle")}</span>
          </LinkButton>
          <span style={text(12, FAINT)}>{tr("providers.catalog.customHint")}</span>
        </div>
        {customOpen ? (
          <div data-custom-acp-form="" style={{ borderRadius: 10, boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset", display: "flex", flexDirection: "column", gap: 10, padding: 14 }}>
            <Row label={tr("providers.catalog.customDisplayName")}>
              <input aria-label={tr("providers.catalog.customNameAria")} placeholder={tr("providers.catalog.customNamePlaceholder")} value={customName} onChange={(e) => setCustomName(e.target.value)} disabled={busy !== null}
                style={{ all: "unset", boxSizing: "border-box", width: "100%", height: 28, paddingInline: 8, borderRadius: 8, boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset", ...text(13) }} />
            </Row>
            <Row label={tr("providers.catalog.customCommandPath")}>
              <input aria-label={tr("providers.catalog.customCommandAria")} placeholder={tr("providers.catalog.customCommandPlaceholder")} value={customCommand} onChange={(e) => setCustomCommand(e.target.value)} disabled={busy !== null}
                style={{ all: "unset", boxSizing: "border-box", width: "100%", height: 28, paddingInline: 8, borderRadius: 8, boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset", ...text(13) }} />
            </Row>
            <Row label={tr("providers.catalog.customArgs")}>
              <input aria-label={tr("providers.catalog.customArgsAria")} placeholder={tr("providers.catalog.customArgsPlaceholder")} value={customArgs} onChange={(e) => setCustomArgs(e.target.value)} disabled={busy !== null}
                style={{ all: "unset", boxSizing: "border-box", width: "100%", height: 28, paddingInline: 8, borderRadius: 8, boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset", ...text(13) }} />
            </Row>
            <div style={{ display: "flex", gap: 8 }}>
              <Button primary disabled={busy !== null || !customName.trim() || !customCommand.trim()} onClick={addCustomAgent}>
                {busy === "custom-acp" ? tr("providers.action.adding") : tr("providers.catalog.addCustom")}
              </Button>
              <Button disabled={busy !== null} onClick={() => setCustomOpen(false)}>{tr("providers.action.cancel")}</Button>
            </div>
          </div>
        ) : null}
      </div>
    </div>
  );
}

type Recheck = { checking: boolean; check: () => void };

function Group({ title, items, first, primary, busy, copied, copyFailed, recheck, onAct, onCopy }: {
  title: string; items: CatalogItem[]; first?: boolean; primary: string | undefined; busy: string | null; copied: string | null; copyFailed: string | null; recheck: Recheck; onAct: (i: CatalogItem) => void; onCopy: (key: string, text: string) => void;
}) {
  const tr = useWebT();
  return (
    <section aria-label={title} style={{ marginTop: first ? 16 : 14 }}>
      <div style={{ paddingBlock: 6, paddingInline: 4 }}>
        <div style={{ ...text(12, FAINT, 600), letterSpacing: "0.02em", textTransform: "uppercase" }}>{title}</div>
      </div>
      {items.map((i) => (
        <div key={i.key} data-catalog-item={i.key} style={{ alignItems: "center", borderTop: `1px solid ${LINE}`, display: "flex", ...(copyFailed === i.key ? { flexWrap: "wrap" } : {}), gap: 12, paddingBlock: 12, paddingInline: 4 }}>
          <Logo icon={i.icon} tile={32} />
          <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 2, minWidth: 0 }}>
            <div style={text(14, INK, 600)}>{i.name}</div>
            <div style={text(12, MUTED)}>{i.blurb}</div>
          </div>
          <div style={text(12, i.added ? FAINT : MUTED, 500)}>{i.badge}</div>
          {i.recheck ? (
            <Button actionId="catalog-check" disabled={recheck.checking} onClick={recheck.check}>
              {recheck.checking ? tr("providers.action.checking") : tr("providers.action.check")}
            </Button>
          ) : null}
          <ItemAction i={i} primary={primary === i.key} busy={busy === i.key} locked={busy !== null} copied={copied === i.key} onAct={onAct} onCopy={onCopy} />
          {copyFailed === i.key && (i.action.kind === "copy" || i.action.kind === "localPreset") ? <CopyByHand command={i.action.text} /> : null}
        </div>
      ))}
    </section>
  );
}

/** Under a row whose command could not be copied: why nothing happened, and the command itself to select. */
function CopyByHand({ command }: { command: string }) {
  const tr = useWebT();
  return (
    <div data-copy-failed="" style={{ display: "flex", flexBasis: "100%", flexDirection: "column", gap: 4, minWidth: 0, paddingInlineStart: 44 }}>
      <ErrorLine error={tr("providers.action.copyFailed")} />
      <code style={{ ...text(12, MUTED), fontFamily: "ui-monospace, Menlo, monospace", overflowWrap: "anywhere", userSelect: "text" }}>{command}</code>
    </div>
  );
}

// locked: any catalog action is running. One at a time, so two registry agents whose names slug alike never pick the
// same instance id from the same list (the host would treat the second as an update of the first).
function ItemAction({ i, primary, busy, locked, copied, onAct, onCopy }: { i: CatalogItem; primary: boolean; busy: boolean; locked: boolean; copied: boolean; onAct: (i: CatalogItem) => void; onCopy: (key: string, text: string) => void }) {
  const tr = useWebT();
  const a = i.action;
  if (a.kind === "none") return a.reason ? <Button disabled title={a.reason}>{tr("providers.action.add")}</Button> : null;
  if (a.kind === "copy") return (
    <>
      <Button onClick={() => openUrl(a.docsUrl)}>{tr("providers.action.docs")}</Button>
      <Button onClick={() => onAct(i)} disabled={locked}>{copied ? tr("providers.action.copied") : tr("providers.catalog.copyInstallCommand")}</Button>
    </>
  );
  if (a.kind === "localPreset") return (
    <>
      <Button onClick={() => openUrl(a.docsUrl)}>{tr("providers.action.docs")}</Button>
      <Button onClick={() => onCopy(i.key, a.text)} disabled={locked}>{copied ? tr("providers.action.copied") : tr("providers.catalog.copyInstall")}</Button>
      <Button primary={primary} onClick={() => onAct(i)} disabled={locked}>{busy ? tr("providers.action.adding") : tr("providers.action.add")}</Button>
    </>
  );
  const label = a.kind === "enable" ? tr("providers.action.add") : tr("providers.catalog.installAndAdd");
  return <Button primary={primary} onClick={() => onAct(i)} disabled={locked}>{busy ? (a.kind === "enable" ? tr("providers.action.adding") : tr("providers.action.installing")) : label}</Button>;
}

