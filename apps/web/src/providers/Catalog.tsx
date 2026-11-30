// "Add a provider" (board 1QAN-2): one catalog in the main pane. Built-in kinds, v1's local presets, the ACP registry
// and cloud platforms, ordered On this Mac -> More, with outcome badges and the All / Ready on this Mac / Cloud filters.
import { useEffect, useMemo, useState, useSyncExternalStore } from "react";
import type { AcpRegistrySearchAgent, AcpRegistrySearchResult, ServerProviderEntry } from "./wire.ts";
import { useProviderCall } from "./context.tsx";
import { catalog, customAcpInstanceId, enableBody, registryInstanceId, type CatalogFilter, type CatalogItem } from "./view.ts";
import { Button, ErrorLine, FAINT, INK, LINE, LinkButton, Logo, MUTED, Plus, Row, text } from "./ui.tsx";
import { openUrl } from "./ProviderDetail.tsx";

const FILTERS: Array<[CatalogFilter, string]> = [["all", "All"], ["ready", "Ready on this Mac"], ["cloud", "Cloud"]];

/**
 * Instance ids handed to registry adds this session. HANDED_OUT holds every one and is never cleared: an add's outcome
 * can stay unknown (a timed-out command may still apply on the host), so no moment is safe to free an id, and keeping
 * it costs at most a skipped _2. No other agent ever gets one of them, so no add can overwrite another agent's
 * instance. AGENT_IDS (agent id -> its latest id) lets the same agent get its id again; replacing an entry there never
 * frees the old id, which stays in HANDED_OUT. Module scope on purpose: it outlives the catalog view.
 */
const HANDED_OUT = new Set<string>();
const AGENT_IDS = new Map<string, string>();

/**
 * The catalog action that is running (its item key, or null) and the last action's failure as a sentence. Module scope,
 * so a catalog closed and reopened while an add runs still shows it, keeps every other action locked (one catalog
 * action at a time) and shows that add's failure when it comes, e.g. the host refusing an id another window took.
 */
interface CatalogAction { running: string | null; error: string | null }
let action: CatalogAction = { running: null, error: null };
const actionListeners = new Set<() => void>();
function setAction(next: CatalogAction) { action = next; for (const f of actionListeners) f(); }
const subscribeAction = (f: () => void) => { actionListeners.add(f); return () => { actionListeners.delete(f); }; };
const useCatalogAction = () => useSyncExternalStore(subscribeAction, () => action);

export function Catalog({ entries, keptOff, hidden, onAdded }: { entries: ServerProviderEntry[]; keptOff: string[]; hidden: string[]; onAdded: (instanceId: string) => void }) {
  const call = useProviderCall();
  const { running: busy, error } = useCatalogAction();
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<CatalogFilter>("all");
  const [registry, setRegistry] = useState<AcpRegistrySearchAgent[]>([]);
  const [registryError, setRegistryError] = useState<string | null>(null);
  const [copied, setCopied] = useState<string | null>(null);
  const [customOpen, setCustomOpen] = useState(false);
  const [customName, setCustomName] = useState("");
  const [customCommand, setCustomCommand] = useState("");
  const [customArgs, setCustomArgs] = useState("");
  useEffect(() => {
    let live = true;
    const timer = setTimeout(() => {
      call<AcpRegistrySearchResult>("server.searchAcpRegistry", { query: query.trim(), limit: 20 })
        .then((r) => { if (live) { setRegistry([...(r?.agents ?? [])]); setRegistryError(null); } })
        .catch((e: unknown) => { if (live) { setRegistry([]); setRegistryError(e instanceof Error ? e.message : String(e)); } });
    }, query ? 250 : 0);
    return () => { live = false; clearTimeout(timer); };
  }, [call, query]);
  const items = useMemo(() => catalog(entries, keptOff, registry, filter, query, hidden), [entries, keptOff, registry, filter, query, hidden]);
  const mac = items.filter((i) => i.section === "mac");
  const more = items.filter((i) => i.section === "more");
  const firstAction = items.find((i) => i.action.kind === "enable" || i.action.kind === "install" || i.action.kind === "registry" || i.action.kind === "localPreset")?.key;

  const perform = (i: CatalogItem) => {
    if (action.running !== null) return; // one at a time, across remounts too
    setAction({ running: i.key, error: null });
    performNow(i).then(
      () => setAction({ running: null, error: null }),
      (e: unknown) => setAction({ running: null, error: e instanceof Error ? e.message : String(e) }),
    );
  };
  const copyHint = (key: string, hint: string) => {
    void navigator.clipboard?.writeText(hint).then(() => setCopied(key)).catch(() => {});
  };
  const addCustomAgent = () => {
    if (action.running !== null) return;
    const name = customName.trim();
    const commandPath = customCommand.trim();
    const commandArgs = customArgs.trim();
    if (!name || !commandPath) return;
    setAction({ running: "custom-acp", error: null });
    const instanceId = customAcpInstanceId(entries, name, HANDED_OUT);
    HANDED_OUT.add(instanceId);
    call("goat2.setProviderInstance", {
      instanceId,
      driver: "acpRegistry",
      enabled: true,
      displayName: name,
      config: {
        source: "local",
        commandPath,
        ...(commandArgs ? { commandArgs } : {}),
      },
    }).then(
      () => {
        setAction({ running: null, error: null });
        setCustomName("");
        setCustomCommand("");
        setCustomArgs("");
        setCustomOpen(false);
        onAdded(instanceId);
      },
      (e: unknown) => setAction({ running: null, error: e instanceof Error ? e.message : String(e) }),
    );
  };
  const performNow = async (i: CatalogItem) => {
    const a = i.action;
    const stored = (id: string, driver: string) => { const e = entries.find((x) => x.instanceId === id); return e ? enableBody(e) : { instanceId: id, driver, enabled: true }; };
    if (a.kind === "enable") {
      await call("goat2.setProviderInstance", stored(a.instanceId, a.driver));
      onAdded(a.instanceId);
    } else if (a.kind === "install") {
      await call("goat2.setProviderInstance", stored(a.instanceId, a.driver));
      await call("providerInstall.start", { instanceId: a.instanceId });
      onAdded(a.instanceId);
    } else if (a.kind === "registry") {
      // Chosen and reserved before the (slow) install, so an add started meanwhile (another click, or the catalog
      // closed and reopened) never picks it: the host would treat that add as an update of this one.
      const instanceId = registryInstanceId(entries, a.agentId, a.name, AGENT_IDS, HANDED_OUT);
      HANDED_OUT.add(instanceId);
      AGENT_IDS.set(a.agentId, instanceId);
      await call("server.prepareAcpRegistryAgent", { agentId: a.agentId });
      await call("goat2.setProviderInstance", { instanceId, driver: "acpRegistry", acpAgentId: a.agentId, enabled: true, displayName: a.name });
      onAdded(instanceId);
    } else if (a.kind === "localPreset") {
      const instanceId = registryInstanceId(entries, a.presetId, a.name, AGENT_IDS, HANDED_OUT);
      HANDED_OUT.add(instanceId);
      AGENT_IDS.set(a.presetId, instanceId);
      await call("goat2.setProviderInstance", {
        instanceId,
        driver: "acpRegistry",
        acpAgentId: a.presetId,
        enabled: true,
        displayName: a.name,
        config: {
          source: "local",
          ...(a.presetId === "minimax-code" ? { readMiniMaxCodeQuota: "true" } : {}),
        },
      });
      onAdded(instanceId);
    } else if (a.kind === "copy") {
      await navigator.clipboard?.writeText(a.text);
      setCopied(i.key);
    }
  };

  return (
    <div data-provider-catalog="" style={{ display: "flex", flexDirection: "column", maxWidth: 760, paddingBlock: 28, paddingInline: 32, width: "100%", boxSizing: "border-box" }}>
      <h1 style={{ margin: 0, ...text(20, INK, 600) }}>Add a provider</h1>
      <div style={{ ...text(13, MUTED), marginTop: 4 }}>Coding agents GOAT can run for you. Ones already on this Mac come first; GOAT installs the rest.</div>
      <label style={{ alignItems: "center", backgroundColor: "var(--goat2-input-bg, #F3F3F3)", borderRadius: 10, display: "flex", flexShrink: 0, gap: 8, height: 36, marginTop: 16, paddingInline: 12 }}>
        <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true"><circle cx="11" cy="11" r="7" fill="none" stroke={FAINT} strokeWidth="2" /><path d="m20 20-3.5-3.5" stroke={FAINT} strokeWidth="2" strokeLinecap="round" /></svg>
        <input aria-label="Search providers and agents" placeholder="Search providers and agents" value={query} onChange={(e) => setQuery(e.target.value)}
          style={{ all: "unset", flex: 1, ...text(13) }} />
      </label>
      <div role="group" aria-label="Show" style={{ display: "flex", gap: 8, marginTop: 12 }}>
        {FILTERS.map(([id, label]) => (
          <button key={id} type="button" aria-pressed={filter === id} onClick={() => setFilter(id)}
            style={{ all: "unset", boxSizing: "border-box", alignItems: "center", borderRadius: 99, display: "flex", height: 28, paddingInline: 12, cursor: "pointer",
              ...(filter === id ? { backgroundColor: INK } : { boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset" }) }}>
            <span style={text(12, filter === id ? "var(--goat2-primary-ink, #FFFFFF)" : INK, 500)}>{label}</span>
          </button>
        ))}
      </div>
      <ErrorLine error={error} />
      {mac.length > 0 ? <Group title="On this Mac" first items={mac} primary={firstAction} busy={busy} copied={copied} onAct={perform} onCopy={copyHint} /> : null}
      {more.length > 0 ? <Group title="More" items={more} primary={firstAction} busy={busy} copied={copied} onAct={perform} onCopy={copyHint} /> : null}
      {items.length === 0 ? <div style={{ ...text(13, MUTED), marginTop: 16 }}>Nothing matches {query ? `\u201c${query}\u201d` : "this filter"}.</div> : null}
      {registryError ? <div style={{ ...text(12, FAINT), marginTop: 8 }}>Registry agents are not available: {registryError}</div> : null}
      <div style={{ display: "flex", flexDirection: "column", gap: 10, marginTop: 14, paddingInline: 4 }}>
        <div style={{ alignItems: "center", display: "flex", gap: 8 }}>
          <LinkButton onClick={() => setCustomOpen((o) => !o)} expanded={customOpen} disabled={busy !== null}>
            <Plus /><span style={text(13, INK, 500)}>Add a custom agent</span>
          </LinkButton>
          <span style={text(12, FAINT)}>for any local agent that speaks ACP</span>
        </div>
        {customOpen ? (
          <div data-custom-acp-form="" style={{ borderRadius: 10, boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset", display: "flex", flexDirection: "column", gap: 10, padding: 14 }}>
            <Row label="Display name">
              <input aria-label="Custom agent name" placeholder="My ACP Agent" value={customName} onChange={(e) => setCustomName(e.target.value)} disabled={busy !== null}
                style={{ all: "unset", boxSizing: "border-box", width: "100%", height: 28, paddingInline: 8, borderRadius: 8, boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset", ...text(13) }} />
            </Row>
            <Row label="Command path">
              <input aria-label="Custom agent command" placeholder="my-agent or /usr/local/bin/my-agent" value={customCommand} onChange={(e) => setCustomCommand(e.target.value)} disabled={busy !== null}
                style={{ all: "unset", boxSizing: "border-box", width: "100%", height: 28, paddingInline: 8, borderRadius: 8, boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset", ...text(13) }} />
            </Row>
            <Row label="Arguments">
              <input aria-label="Custom agent arguments" placeholder="acp --stdio (optional)" value={customArgs} onChange={(e) => setCustomArgs(e.target.value)} disabled={busy !== null}
                style={{ all: "unset", boxSizing: "border-box", width: "100%", height: 28, paddingInline: 8, borderRadius: 8, boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset", ...text(13) }} />
            </Row>
            <div style={{ display: "flex", gap: 8 }}>
              <Button primary disabled={busy !== null || !customName.trim() || !customCommand.trim()} onClick={addCustomAgent}>
                {busy === "custom-acp" ? "Adding\u2026" : "Add custom agent"}
              </Button>
              <Button disabled={busy !== null} onClick={() => setCustomOpen(false)}>Cancel</Button>
            </div>
          </div>
        ) : null}
      </div>
    </div>
  );
}

function Group({ title, items, first, primary, busy, copied, onAct, onCopy }: {
  title: string; items: CatalogItem[]; first?: boolean; primary: string | undefined; busy: string | null; copied: string | null; onAct: (i: CatalogItem) => void; onCopy: (key: string, text: string) => void;
}) {
  return (
    <section aria-label={title} style={{ marginTop: first ? 16 : 14 }}>
      <div style={{ paddingBlock: 6, paddingInline: 4 }}>
        <div style={{ ...text(12, FAINT, 600), letterSpacing: "0.02em", textTransform: "uppercase" }}>{title}</div>
      </div>
      {items.map((i) => (
        <div key={i.key} data-catalog-item={i.key} style={{ alignItems: "center", borderTop: `1px solid ${LINE}`, display: "flex", gap: 12, paddingBlock: 12, paddingInline: 4 }}>
          <Logo icon={i.icon} tile={32} />
          <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 2, minWidth: 0 }}>
            <div style={text(14, INK, 600)}>{i.name}</div>
            <div style={text(12, MUTED)}>{i.blurb}</div>
          </div>
          <div style={text(12, i.badge === "Added" ? FAINT : MUTED, 500)}>{i.badge}</div>
          <ItemAction i={i} primary={primary === i.key} busy={busy === i.key} locked={busy !== null} copied={copied === i.key} onAct={onAct} onCopy={onCopy} />
        </div>
      ))}
    </section>
  );
}

// locked: any catalog action is running. One at a time, so two registry agents whose names slug alike never pick the
// same instance id from the same list (the host would treat the second as an update of the first).
function ItemAction({ i, primary, busy, locked, copied, onAct, onCopy }: { i: CatalogItem; primary: boolean; busy: boolean; locked: boolean; copied: boolean; onAct: (i: CatalogItem) => void; onCopy: (key: string, text: string) => void }) {
  const a = i.action;
  if (a.kind === "none") return a.reason ? <Button disabled title={a.reason}>Add</Button> : null;
  if (a.kind === "copy") return (
    <>
      <Button onClick={() => openUrl(a.docsUrl)}>Docs</Button>
      <Button onClick={() => onAct(i)} disabled={locked}>{copied ? "Copied" : "Copy install command"}</Button>
    </>
  );
  if (a.kind === "localPreset") return (
    <>
      <Button onClick={() => openUrl(a.docsUrl)}>Docs</Button>
      <Button onClick={() => onCopy(i.key, a.text)} disabled={locked}>{copied ? "Copied" : "Copy install"}</Button>
      <Button primary={primary} onClick={() => onAct(i)} disabled={locked}>{busy ? "Adding\u2026" : "Add"}</Button>
    </>
  );
  const label = a.kind === "enable" ? "Add" : "Install and add";
  return <Button primary={primary} onClick={() => onAct(i)} disabled={locked}>{busy ? (a.kind === "enable" ? "Adding\u2026" : "Installing\u2026") : label}</Button>;
}

