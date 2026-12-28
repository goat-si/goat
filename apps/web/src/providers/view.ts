// The provider screens' view of the host's provider list (boards 1PBB-2, 1Q0P-2, 1QAN-2, 2LEU-2, 2LEV-2): which
// providers are added, each one's state line and dot, the catalog and the first-run list. Pure, so it is tested
// without React. Inputs are the approved wire entries (docs/part2/provider-wire.md).
import type { AcpRegistrySearchAgent, ServerProviderEntry } from "./wire.ts";
import { CLOUD, DRIVERS, PRESETS, driverLabel } from "./catalogMeta.ts";
import { webT, type WebLocale } from "../i18n/index.ts";
import { deriveAvailableInstanceId, deriveInstanceId } from "@goat2/client/provider-instance-ids";
import { isCloudProviderEntry } from "@goat2/client";

const isCloudEntry = (e: ServerProviderEntry): boolean => isCloudProviderEntry(e) || Boolean(CLOUD[e.driver]);

/** Board colours: green ready, blue under way or not installed, needs a sign-in the person owes (the amber of "needs you"),
 * red broken, amber at a limit; grey for off or unknown. */
export type Dot = "green" | "blue" | "needs" | "red" | "amber" | "grey";
export const DOT_COLOR: Record<Dot, string> = {
  green: "var(--goat2-status-ready, #1F9D55)",
  blue: "var(--goat2-status-info, #2F6FED)",
  needs: "var(--signal-needs)",
  red: "var(--goat2-danger, #D83A3A)",
  amber: "var(--goat2-status-warn, #C27A0E)",
  grey: "var(--goat2-status-idle, #B4B4B4)",
};

export type Need = "none" | "sign-in" | "install" | "repair" | "unknown";
export interface ProviderState { dot: Dot; word: string; need: Need; busy: "installing" | "signing-in" | null }

const INSTALLING = new Set(["downloading", "extracting", "verifying"]);
const SIGNING_IN = new Set(["starting", "waiting", "verifying"]);

/** Placeholder rows the seam adds for drivers this host build lacks (seam/goat2/providerPort.ts unservedPlaceholders). */
export const isUnserved = (e: ServerProviderEntry) => !e.enabled && e.probe.status === "disabled" && /does not include|later GOAT 2 release/.test(e.probe.message ?? "");

/** The host keeps a turned-on provider listed while its probe runs ("Checking status…"), and after a finished sign-in
 * until the re-probe lands. */
export const isProbeChecking = (p: ServerProviderEntry["probe"]) => p.status === "warning" && /^Checking/.test(p.message ?? "");

/** Probe failures rooted in provider home materialization, private-home permissions, or unsupported
 * platform home layout cannot be fixed by reinstalling the CLI binary (#6803). */
export function isNonReinstallableFailure(message?: string | null): boolean {
  if (!message) return false;
  return (
    message.includes("Failed to materialize the Codex shadow home")
    || message.includes("Could not prepare this provider's private home folder")
    || message.includes("could not make its Claude home private")
    || message.includes("symlinks are not supported on this platform")
  );
}

export function providerState(e: ServerProviderEntry): ProviderState {
  if (e.install && INSTALLING.has(e.install.phase)) {
    const pct = e.install.totalBytes ? Math.round((e.install.downloadedBytes / e.install.totalBytes) * 100) : null;
    return { dot: "blue", word: pct === null ? webT("providers.state.installing") : webT("providers.state.installingPercent", { percent: pct }), need: "none", busy: "installing" };
  }
  if (!e.enabled) return { dot: "grey", word: webT("providers.state.off"), need: "none", busy: null };
  if (e.authFlow && SIGNING_IN.has(e.authFlow.phase)) return { dot: "blue", word: webT("providers.state.signingIn"), need: "sign-in", busy: "signing-in" };
  const p = e.probe;
  // Not installed and signed out are setup steps, never failures (issue 4258): blue for the install and the amber of
  // "needs you" for the sign-in (owner 2026-12-25), each with its card on the detail page; red stays for a provider that
  // is installed and broken.
  if (!p.installed || p.cli === "missing") {
    return { dot: "blue", word: webT("providers.state.notInstalled"), need: "install", busy: null };
  }
  // Not signed in comes before a failure: a driver that cannot start without sign-in reports both (Claude:
  // status error + unauthenticated, "not signed in for GOAT"); signing in is the next step.
  if (p.auth.status === "unauthenticated" || p.auth.expired === true || p.auth.planRequired === true || p.auth.action) {
    return { dot: "needs", word: webT("providers.state.needsSignIn"), need: "sign-in", busy: null };
  }
  if (p.status === "error") return { dot: "red", word: webT("providers.state.needsRepair"), need: "repair", busy: null };
  // Green is Ready and nothing else: callers test the dot, never the (translated) word.
  if (p.status === "ready") return { dot: "green", word: webT("providers.state.ready"), need: "none", busy: null };
  if (p.status === "disabled") return { dot: "grey", word: webT("providers.state.unavailable"), need: "unknown", busy: null };
  // The host keeps a turned-on provider listed while its probe runs (lane E: "Checking status…").
  if (isProbeChecking(p)) return { dot: "grey", word: webT("providers.state.checking"), need: "unknown", busy: null };
  return { dot: "grey", word: webT("providers.state.unknown"), need: "unknown", busy: null };
}

/** "Codex", with the chosen or automatic account label; registry agents use their name. */
export function titleParts(e: ServerProviderEntry): { name: string; account: string | null } {
  if (e.driver === "acpRegistry") return { name: e.displayName ?? e.acpAgentId ?? e.instanceId, account: null };
  return { name: e.cloudName ?? driverLabel(e.driver), account: e.displayName || e.accountName || null };
}
export const title = (e: ServerProviderEntry) => { const t = titleParts(e); return t.account ? `${t.name} \u00b7 ${t.account}` : t.name; };

/** "127.0.0.1:10100" when the instance sends its requests through another endpoint (v1 auth.endpoint, a routed Codex). */
export function routedVia(e: ServerProviderEntry): string | null {
  const ep = e.probe.auth.endpoint;
  if (!ep) return null;
  try { return new URL(ep).host || ep; } catch { return ep; }
}

/** Sidebar line: the state word, then what helps tell rows apart (plan, model sources, route). */
export function rowLine(e: ServerProviderEntry): string {
  const s = providerState(e);
  const routed = e.probe.auth.status === "unknown" ? routedVia(e) : null;
  const extra = s.dot === "green" ? e.probe.auth.label ?? (routed ? webT("providers.row.routedThrough", { endpoint: routed }) : undefined) : undefined;
  return extra ? `${s.word} \u00b7 ${extra}` : s.word;
}

/** Detail header line: state (or the word given for it), version, when it was checked. */
export function headerLine(e: ServerProviderEntry, now: number, locale: import("../i18n/index.ts").WebLocale, word = providerState(e).word): string {
  const parts = [word];
  if (e.probe.version) parts.push(`v${e.probe.version}`);
  parts.push(webT("providers.header.checked", { ago: ago(e.probe.checkedAt, now) }, locale));
  return parts.join(" \u00b7 ");
}

/** What a ready provider's check said, such as an ACP agent with no full-access mode (v1 getProviderSummary:
 *  the detail of an available provider is its message, providerStatus.ts:97-107). Other states show their
 *  message in their own banner or card. */
export function readyNote(e: ServerProviderEntry): string | null {
  return e.enabled && providerState(e).dot === "green" ? e.probe.message ?? null : null;
}

/** What an enabled provider's check said when it asks for no step (no sign-in, install or repair) and is not ready: an
 *  external server that cannot be reached, a CLI that answered too slowly. A provider GOAT can sign in to says this in
 *  its account row instead (ProviderDetail AccountSection), so only the others show it here. */
export function warningNote(e: ServerProviderEntry): string | null {
  if (!e.enabled || e.setup?.canAuthenticate !== false) return null;
  if (e.probe.status !== "warning" || isProbeChecking(e.probe) || providerState(e).need !== "unknown") return null;
  return e.probe.message ?? null;
}


export function ago(iso: string, now: number): string {
  const s = Math.max(0, Math.round((now - Date.parse(iso)) / 1000));
  if (!Number.isFinite(s) || s < 45) return webT("providers.ago.justNow");
  const m = Math.round(s / 60);
  if (m < 60) return webT("providers.ago.minutes", { count: m });
  const h = Math.round(m / 60);
  return h < 24 ? webT("providers.ago.hours", { count: h }) : webT("providers.ago.days", { count: Math.round(h / 24) });
}

/** Masked account email as the boards show it (y\u2022\u2022\u2022@example.com). */
export function maskEmail(email: string): string {
  const at = email.indexOf("@");
  return at <= 0 ? email : `${email[0]}\u2022\u2022\u2022${email.slice(at)}`;
}

/**
 * Added = the person uses it: switched on, or configured (named, a registry agent), or switched off from its detail
 * page (kept in ui-state so it stays listed). Everything else lives in the catalog (principle 7).
 */
const retired = (e: ServerProviderEntry) => ["cursor", "cursorCloud", "gemini", "gemini-cli", "geminiCli"].includes(e.driver)
  || (e.driver === "acpRegistry" && e.acpAgentId === "gemini");

export function isAdded(e: ServerProviderEntry, keptOff: ReadonlyArray<string>, hidden: ReadonlyArray<string> = []): boolean {
  if (retired(e) || isUnserved(e)) return false;
  // Removed from the list here (no delete command on the wire): switched off and hidden until it is added again.
  if (!e.enabled && hidden.includes(e.instanceId)) return false;
  return e.enabled || e.acpAgentId !== undefined || e.displayName !== undefined || (e.driver !== "acpRegistry" && e.instanceId.toLowerCase() !== e.driver.toLowerCase()) || keptOff.includes(e.instanceId);
}

/** Sidebar order of board 1PBB-2. */
const KIND_ORDER = ["codex", "claudeAgent", "opencode", "antigravity", "aside", "pi", "omo", "mhc", "muse", "grok", "fx", "acpRegistry"];

/** The mark of an entry: the driver's, or a registry agent's icon from the registry CDN (v1 acpRegistry.ts icon URL). */
export const iconOf = (e: ServerProviderEntry): { driver: string } | { url: string } =>
  e.acpAgentId ? { url: `https://cdn.agentclientprotocol.com/registry/v1/latest/${e.acpAgentId}.svg` } : { driver: e.driver };
/**
 * The providers you added, in your order (host setting `providerOrder`, goat-si/goat#4257): listed instances first in
 * that order, then every other one in the board's kind order (a new provider lands at the end); a listed id the host no
 * longer reports is skipped. Settings > Providers and the model picker's rail both list them this way.
 */
export function addedProviders(entries: ReadonlyArray<ServerProviderEntry>, keptOff: ReadonlyArray<string>, hidden: ReadonlyArray<string> = [], order: ReadonlyArray<string> = []): ServerProviderEntry[] {
  const position = new Map(order.map((id, i) => [id, i] as const));
  const placed = (e: ServerProviderEntry) => position.get(e.instanceId) ?? order.length;
  const rank = (e: ServerProviderEntry) => { const i = KIND_ORDER.indexOf(e.driver); return i < 0 ? KIND_ORDER.length : i; };
  return entries.map((e, i) => ({ e, i })).filter(({ e }) => isAdded(e, keptOff, hidden))
    .sort((a, b) => placed(a.e) - placed(b.e) || rank(a.e) - rank(b.e) || a.i - b.i).map(({ e }) => e);
}

/** `ids` with `id` moved to `toIndex` (clamped to the list); an id not in the list leaves it as it is. */
export function moveProvider(ids: ReadonlyArray<string>, id: string, toIndex: number): string[] {
  const from = ids.indexOf(id);
  if (from < 0) return [...ids];
  const rest = ids.filter((other) => other !== id);
  const to = Math.max(0, Math.min(rest.length, toIndex));
  return [...rest.slice(0, to), id, ...rest.slice(to)];
}

export function matches(e: ServerProviderEntry, query: string): boolean {
  const q = query.trim().toLowerCase();
  return !q || [title(e), e.accountName ?? "", e.driver, e.probe.auth.label ?? "", e.probe.auth.email ?? ""].some((s) => s.toLowerCase().includes(q));
}

// ---------------------------------------------------------------- catalog (board 1QAN-2)

export type CatalogFilter = "all" | "ready" | "cloud";
export type CatalogAction =
  | { kind: "enable"; instanceId: string; driver: string }
  | { kind: "install"; instanceId: string; driver: string }
  | { kind: "registry"; agentId: string; name: string }
  | { kind: "localPreset"; presetId: string; name: string; text: string; docsUrl: string }
  | { kind: "copy"; text: string; docsUrl: string }
  | { kind: "none"; reason: string };
export interface CatalogItem {
  /** added: the person already added it (its badge says so in the language shown). */
  key: string; name: string; blurb: string; badge: string; added: boolean; section: "mac" | "more";
  icon: { driver: string } | { url: string }; action: CatalogAction; cloud: boolean; installed: boolean;
  /** A built-in provider the host checked and found not installed: checking again finds a CLI installed since. */
  recheck?: true;
}

/** The catalog rows. locale words the badges and notes (the page locale when absent); driver blurbs follow the page. */
export function catalog(entries: ReadonlyArray<ServerProviderEntry>, keptOff: ReadonlyArray<string>,
  registry: ReadonlyArray<AcpRegistrySearchAgent>, filter: CatalogFilter, query: string, hidden: ReadonlyArray<string> = [], locale?: WebLocale): CatalogItem[] {
  const added = addedProviders(entries, keptOff, hidden);
  const items: CatalogItem[] = [];
  const kinds = new Set<string>();
  for (const e of entries) {
    if (retired(e) || e.driver === "acpRegistry" || isCloudEntry(e) || kinds.has(e.driver)) continue;
    kinds.add(e.driver);
    const mine = added.filter((a) => a.driver === e.driver);
    const base = entries.find((x) => x.driver === e.driver && x.instanceId === e.driver) ?? e;
    const meta = DRIVERS[e.driver];
    const name = driverLabel(e.driver);
    const blurb = meta?.blurb ?? "";
    const installed = installKnown(base) && base.probe.installed && base.probe.cli !== "missing";
    if (mine.length > 0) {
      items.push({ key: e.driver, name, blurb: mine.length > 1 ? webT("providers.catalog.alreadyAddedAccounts", { count: mine.length }, locale) : webT("providers.catalog.alreadyAdded", undefined, locale),
        badge: webT("providers.badge.added", undefined, locale), added: true, section: "mac", icon: { driver: e.driver }, action: { kind: "none", reason: "" }, cloud: false, installed: true });
    } else if (isUnserved(base)) {
      items.push({ key: e.driver, name, blurb, badge: webT("providers.badge.notInBuild", undefined, locale), added: false, section: "more", icon: { driver: e.driver },
        action: { kind: "none", reason: base.probe.message ?? "" }, cloud: false, installed: false });
    } else if (!installKnown(base)) {
      items.push({ key: e.driver, name, blurb, badge: webT("providers.badge.notChecked", undefined, locale), added: false, section: "more", icon: { driver: e.driver },
        action: { kind: "enable", instanceId: base.instanceId, driver: e.driver }, cloud: false, installed: false });
    } else if (installed) {
      items.push({ key: e.driver, name, blurb, badge: webT("providers.badge.installed", undefined, locale), added: false, section: "mac", icon: { driver: e.driver },
        action: { kind: "enable", instanceId: base.instanceId, driver: e.driver }, cloud: false, installed: true });
    } else if (base.setup?.canInstall) {
      items.push({ key: e.driver, name, blurb, badge: webT("providers.badge.oneClick", undefined, locale), added: false, section: "more", icon: { driver: e.driver },
        action: { kind: "install", instanceId: base.instanceId, driver: e.driver }, cloud: false, installed: false, recheck: true });
    } else {
      // How to get it, in the row itself (the disabled Add only carries it as a tooltip).
      const hint = webT("providers.catalog.installThenRefresh", { name }, locale);
      items.push({ key: e.driver, name, blurb: blurb ? `${blurb} ${hint}` : hint, badge: webT("providers.badge.notInstalled", undefined, locale), added: false, section: "more", icon: { driver: e.driver },
        action: { kind: "none", reason: hint }, cloud: false, installed: false, recheck: true });
    }
  }
  // Local kinds the host does not report: its build lacks the driver (lane E lists only built-in drivers).
  for (const [driver, meta] of Object.entries(DRIVERS)) {
    if (driver === "acpRegistry" || kinds.has(driver)) continue;
    const name = driverLabel(driver);
    items.push({ key: driver, name, blurb: meta.blurb, badge: webT("providers.badge.notInBuild", undefined, locale), added: false, section: "more", icon: { driver },
      action: { kind: "none", reason: webT("providers.catalog.driverMissing", { name }, locale) }, cloud: false, installed: false });
  }
  for (const p of PRESETS) {
    const have = entries.some((e) => e.driver === "acpRegistry" && e.acpAgentId === p.id && isAdded(e, keptOff, hidden));
    items.push({ key: `preset:${p.id}`, name: p.label, blurb: have ? webT("providers.catalog.alreadyAdded", undefined, locale) : webT("providers.catalog.presetBlurb", undefined, locale),
      badge: have ? webT("providers.badge.added", undefined, locale) : webT("providers.badge.localPreset", undefined, locale), added: have, section: have ? "mac" : "more", icon: { url: p.iconUrl },
      action: have ? { kind: "none", reason: "" } : { kind: "localPreset", presetId: p.id, name: p.label, text: p.installHint, docsUrl: p.docsUrl },
      cloud: false, installed: have });
  }
  for (const a of registry) {
    if (a.id === "cursor" || a.id === "gemini") continue;
    const have = entries.some((e) => e.acpAgentId === a.id && isAdded(e, keptOff, hidden));
    items.push({ key: `acp:${a.id}`, name: a.name, blurb: a.description, badge: have ? webT("providers.badge.added", undefined, locale) : webT("providers.badge.oneClick", undefined, locale), added: have,
      section: have ? "mac" : "more", icon: a.icon ? { url: a.icon } : { driver: "acpRegistry" },
      action: have ? { kind: "none", reason: "" } : { kind: "registry", agentId: a.id, name: a.name }, cloud: false, installed: have });
  }
  const q = query.trim().toLowerCase();
  for (const [driver, c] of Object.entries(CLOUD)) {
    // Counterparts live on their local provider (principle 9) and show under Cloud or when searched for (brief).
    if (!c.platform && filter !== "cloud" && !q) continue;
    items.push({ key: driver, name: c.label, blurb: c.blurb, badge: webT("providers.badge.cloud", undefined, locale), added: false, section: "more", icon: { driver },
      action: { kind: "none", reason: webT("providers.cloud.later", undefined, locale) }, cloud: true, installed: false });
  }
  return items.filter((i) => (filter === "all" || (filter === "ready" ? i.installed : i.cloud))
    && (!q || `${i.name} ${i.blurb} ${i.key.replace(/^(?:preset|acp):/, "")}`.toLowerCase().includes(q)))
    .sort((a, b) => (a.section === b.section ? Number(a.added) - Number(b.added) : a.section === "mac" ? -1 : 1));
}

/** Not added, switched off, not checked yet: GOAT learns whether they are installed once they are added. */
export function unchecked(entries: ReadonlyArray<ServerProviderEntry>, keptOff: ReadonlyArray<string>, hidden: ReadonlyArray<string> = []): ServerProviderEntry[] {
  return entries.filter((e) => !retired(e) && e.driver !== "acpRegistry" && !isCloudEntry(e) && !isAdded(e, keptOff, hidden) && !isUnserved(e) && !installKnown(e) && e.instanceId === e.driver);
}

/** First run (board 2LEV-2): providers found on this Mac that are not added yet. */
export function detected(entries: ReadonlyArray<ServerProviderEntry>, keptOff: ReadonlyArray<string>, hidden: ReadonlyArray<string> = []): ServerProviderEntry[] {
  return entries.filter((e) => !retired(e) && e.driver !== "acpRegistry" && !isCloudEntry(e) && !isAdded(e, keptOff, hidden) && !isUnserved(e)
    && installKnown(e) && e.probe.installed && e.probe.cli !== "missing" && e.instanceId === e.driver);
}

export function detectedLine(e: ServerProviderEntry): string {
  const a = e.probe.auth;
  if (a.status === "authenticated") return a.email ? webT("providers.detected.signedInAs", { email: maskEmail(a.email) }) : webT("providers.detected.signedIn");
  if (a.status === "unauthenticated") return webT("providers.detected.needsSignIn");
  return webT("providers.badge.installed");
}

/**
 * Drivers whose instances keep separate sign-ins and limits. The host gives every non-default instance its own home
 * (goat2 6919a56); a driver must isolate credentials per instance before a second instance is a second account:
 * - `codex`: shadow-home overlay (`CODEX_HOME`, goat2 0005ccb / `goat2-engine-codex/src/home_layout.rs`)
 * - `claudeAgent`: per-instance `CLAUDE_CONFIG_DIR` (`goat2-engine-claude/src/engine.rs`)
 * - `antigravity`: per-instance `AntigravityProfile` (`AcpFlavor::with_home`, `goat2-engine-acp/src/agents/antigravity.rs`)
 * - `grok`: per-instance xAI API key file (`GrokAuth::credential_path`, `goat2-engine-acp/src/agents/grok_auth.rs`)
 * Until other drivers isolate credentials per home, "Add another account" stays disabled for them with the reason.
 */
export const SEPARATE_ACCOUNT_DRIVERS: ReadonlySet<string> = new Set<string>([
  "codex",
  "claudeAgent",
  "antigravity",
  "grok",
]);

/** set_provider_instance turning an instance on with what the host already stores for it (it replaces the whole instance). */
export function enableBody(e: ServerProviderEntry) {
  return { instanceId: e.instanceId, driver: e.driver, enabled: true, ...(e.displayName ? { displayName: e.displayName } : {}), ...(e.acpAgentId ? { acpAgentId: e.acpAgentId } : {}) };
}

/**
 * A switched-off instance gets a status-only row (probe status "disabled"): its install state is not known, except
 * for a built-in GOAT switched off because its check found it missing (installed: false, cli: missing; issue 4258).
 */
export const knownMissing = (e: ServerProviderEntry) => !e.probe.installed && e.probe.cli === "missing";
export const installKnown = (e: ServerProviderEntry) => e.probe.status !== "disabled" || knownMissing(e);

/**
 * The instance id for a registry agent being added. An agent that already has an instance (e.g. removed from the list
 * earlier) keeps it. A new one gets v1's id (AddProviderInstanceDialog handleAcpPrepared): acpRegistry_<slug of its
 * name>, slug cut to 48 characters, _2, _3, ... while taken. Registry agent ids may hold '.' or run to 128 characters,
 * which the host's instance-id rule refuses, so the id is never built from the agent id. Taken is compared without
 * letter case, as the host refuses ids that differ only in case.
 */
export function registryInstanceId(entries: ReadonlyArray<ServerProviderEntry>, agentId: string, name: string,
  reserved: ReadonlyMap<string, string> = new Map(), handedOut: ReadonlySet<string> = new Set()): string {
  const existing = entries.find((e) => e.driver === "acpRegistry" && e.acpAgentId === agentId);
  if (existing) return existing.instanceId;
  // reserved: agent id -> the id last handed to an add for it (it may not be in the list yet, or ever): the same agent
  // gets it again. handedOut: every id ever handed out, superseded ones too: a new id never takes one of them.
  const held = reserved.get(agentId);
  // A held id that the list now shows for something else (e.g. another window added an agent under it) is not this
  // agent's any more: pick a fresh one. Ids are compared without case, as the host compares them.
  if (held && !entries.some((e) => e.instanceId.toLowerCase() === held.toLowerCase())) return held;
  const taken = new Set([...entries.map((e) => e.instanceId), ...reserved.values(), ...handedOut].map((id) => id.toLowerCase()));
  const caseless = { has: (id: string) => taken.has(id.toLowerCase()) } as ReadonlySet<string>;
  // A name with no latin letters or digits slugs to nothing: fall back to the agent id, then to "agent".
  const label = [name, agentId].find((l) => deriveInstanceId("acpRegistry", l) !== "") ?? "agent";
  return deriveAvailableInstanceId((l) => deriveInstanceId("acpRegistry", l), label, caseless);
}

/** Instance id for a custom local ACP agent, case-insensitively unique and matching the host's id rule. */
export function customAcpInstanceId(
  entries: ReadonlyArray<ServerProviderEntry>,
  name: string,
  handedOut: ReadonlySet<string> = new Set(),
): string {
  const taken = new Set([...entries.map((e) => e.instanceId), ...handedOut].map((id) => id.toLowerCase()));
  const caseless = { has: (id: string) => taken.has(id.toLowerCase()) } as ReadonlySet<string>;
  const label = deriveInstanceId("acpRegistry", name) !== "" ? name : "custom-agent";
  return deriveAvailableInstanceId((l) => deriveInstanceId("acpRegistry", l), label, caseless);
}

/** The next free instance id for another account of a driver: codex-2, codex-3, ... */
export function nextInstanceId(entries: ReadonlyArray<ServerProviderEntry>, driver: string, held: (id: string) => boolean = () => false): string {
  for (let n = 2; ; n++) if (!entries.some((e) => e.instanceId.toLowerCase() === `${driver}-${n}`.toLowerCase()) && !held(`${driver}-${n}`)) return `${driver}-${n}`;
}

