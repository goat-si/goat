// App Connections' pure rules: one list of apps from the host's catalog, installed connectors, built-in channels and
// sign-in status, and one state per app that says what the person does next. The host decides what is recommended,
// featured, unavailable or needs the person's own client (ConnectorsSnapshot), so every GOAT app shows the same list.
import type {
  ConnectorManifestRecord,
  ConnectorTopic,
  ConnectorUnavailableReason,
  ConnectorsSnapshot,
  McpOAuthConnection,
} from "@goat2/contracts-rs";
import { googleAppOf } from "./googleApps.ts";
import type { McpOAuthFailure } from "../settings/mcp/mcpOAuthClient.ts";

export type AppState =
  | "not_connected"
  | "connecting"
  /** Signed in: the person still has to allow what the app offers (the host never allows it by itself). */
  | "review"
  | "connected"
  | "needs_login"
  | "failed"
  | "cancelled"
  | "off"
  /** A bot asked for this app; the person approves or declines it in Settings. */
  | "approval"
  /** Installed without a sign-in: the host has not seen it work yet. It may still wait for its key. */
  | "added"
  | "unavailable";

/** What this window knows about a connect the person started here, before or beside the host's own status. */
export type AppFlow =
  | { readonly kind: "starting" }
  /** Just cancelled: said for a moment, then the app reads as before ("dismissed"). */
  | { readonly kind: "cancelled" }
  /** Cancelled a while ago. A sign-in page still open in the browser may finish; until then nothing waits here. */
  | { readonly kind: "dismissed" }
  | { readonly kind: "failed"; readonly code: AppProblem };

export type AppProblem = McpOAuthFailure | "install_failed" | "busy" | "not_answering";

export interface AppEntry {
  readonly id: string;
  /** Catalog id for the icon and the words, for an app installed under another id. */
  readonly presetId: string;
  readonly name: string;
  /** The host's own English line, for an app this client has no words for. */
  readonly hostDescription: string;
  readonly kind: "connector" | "channel";
  readonly topic: ConnectorTopic | null;
  readonly featured: boolean;
  readonly recommended: boolean;
  readonly unavailable: ConnectorUnavailableReason | null;
  /** Sign-in needs an OAuth client the person makes, and none is saved yet. */
  readonly needsClient: boolean;
  /** Sign-in uses a client the person saved, which they can replace. */
  readonly ownClient: boolean;
  /** A Google app: its page says where content goes before the sign-in, and one saved client serves them all. */
  readonly isGoogle: boolean;
  readonly state: AppState;
  readonly problem: AppProblem | null;
  readonly record: ConnectorManifestRecord | null;
  readonly connection: McpOAuthConnection | null;
}

function recordFailed(record: ConnectorManifestRecord): boolean {
  return record.onboardingState === "failed" || record.health === "degraded" || record.health === "unreachable" || record.health === "refused";
}

/** Whether the app's own sign-in stopped working. A sign-out by the person is not that: its session is just gone. */
function sessionExpired(record: ConnectorManifestRecord | null, connection: McpOAuthConnection | null): boolean {
  if (connection?.state === "needs_sign_in") return true;
  return record?.onboardingState === "expired";
}

export function connectorState(
  record: ConnectorManifestRecord | null,
  connection: McpOAuthConnection | null,
  flow: AppFlow | null,
): { readonly state: AppState; readonly problem: AppProblem | null } {
  // What the person did here last counts more than a sign-in the host still waits for.
  const started = flow?.kind === "starting" || (connection?.state === "pending" && flow === null);
  if (started) return { state: "connecting", problem: null };
  const reported = flow?.kind === "failed" ? flow.code : connection?.error ?? null;
  // The host remembers a declined sign-in. That was the person's own choice, not a state of the app.
  const problem = reported === "access_denied" ? null : reported;
  if (record?.onboardingState === "pending_approval") return { state: "approval", problem: null };
  if (record && !record.enabled) return { state: "off", problem: flow?.kind === "failed" ? problem : null };
  if (record?.onboardingState === "needs_reconsent") return { state: "review", problem: null };
  if (record?.onboardingState === "connected" && record.health === "healthy" && !sessionExpired(record, connection)) {
    return { state: "connected", problem: flow?.kind === "failed" ? problem : null };
  }
  if (sessionExpired(record, connection)) return { state: "needs_login", problem: flow?.kind === "failed" ? problem : null };
  if (flow?.kind === "cancelled") return { state: "cancelled", problem: null };
  if (problem !== null) return { state: "failed", problem };
  if (record && recordFailed(record)) return { state: "failed", problem: "not_answering" };
  if (record && record.spec.tierKind === "mcp" && !record.spec.oauth_supported) return { state: "added", problem: null };
  return { state: "not_connected", problem: null };
}

/** Where a connector the person added connects to. */
export const recordUrl = (record: ConnectorManifestRecord): string | null => (record.spec.tierKind === "mcp" ? record.spec.url ?? null : null);

/**
 * Whether the app works through a sign-in that can be ended here. One with a saved key or its own header works without: a
 * sign-out would leave it working, so it is switched off instead.
 */
export function usesSignIn({ record, connection }: Pick<AppEntry, "record" | "connection">): boolean {
  if (record?.spec.tierKind !== "mcp" || !record.spec.oauth_supported) return false;
  return record.accounts.length > 0 || (connection !== null && connection.state !== "signed_out");
}

/** The Google app this is, which decides what is sent and what the host keeps the agreement under, whatever name the server was saved under. */
export const googleAppId = (entry: Pick<AppEntry, "record" | "presetId">): string => googleAppOf("", entry.record && recordUrl(entry.record)) ?? entry.presetId;

export function appEntries(
  snapshot: ConnectorsSnapshot | null,
  connections: Readonly<Record<string, McpOAuthConnection>>,
  flows: Readonly<Record<string, AppFlow>>,
): AppEntry[] {
  if (snapshot === null) return [];
  const recommended = snapshot.recommendedIds ?? [];
  const ownClients = snapshot.ownClientIds ?? [];
  const byPreset = new Map(snapshot.connectors.map((record) => [record.catalogPresetId ?? record.id, record]));
  const channels = new Map(snapshot.channels.map((channel) => [channel.platform, channel]));
  const listed = new Set<string>();
  const entries: AppEntry[] = snapshot.catalog.map((entry) => {
    const base = {
      presetId: entry.id,
      name: entry.displayName,
      hostDescription: entry.description,
      topic: entry.topic ?? null,
      featured: entry.featured === true,
      recommended: recommended.includes(entry.id),
      unavailable: entry.unavailableReason ?? null,
      isGoogle: entry.category === "google_workspace",
    };
    if (entry.category === "first_party_channel") {
      const channel = channels.get(entry.channelPlatform ?? entry.id);
      return { ...base, id: entry.id, kind: "channel" as const, needsClient: false, ownClient: false, state: channel?.connected ? "connected" as const : "not_connected" as const, problem: null, record: null, connection: null };
    }
    const record = byPreset.get(entry.id) ?? null;
    if (record) listed.add(record.id);
    const id = record?.id ?? entry.id;
    const connection = connections[id] ?? null;
    // A server can take a catalog app's name and still be Google's: the address decides too.
    const isGoogle = base.isGoogle || (record !== null && googleAppOf(record.id, recordUrl(record)) !== null);
    const ownsClient = entry.requiresAppRegistration && entry.managedOauthClient !== true;
    if (base.unavailable !== null && record?.onboardingState !== "connected") {
      return { ...base, id, kind: "connector" as const, needsClient: false, ownClient: false, state: "unavailable" as const, problem: null, record, connection };
    }
    return {
      ...base,
      isGoogle,
      id,
      kind: "connector" as const,
      needsClient: ownsClient && !ownClients.includes(entry.id),
      ownClient: ownsClient && ownClients.includes(entry.id),
      ...connectorState(record, connection, flows[id] ?? null),
      record,
      connection,
    };
  });
  for (const record of snapshot.connectors) {
    if (listed.has(record.id)) continue;
    const connection = connections[record.id] ?? null;
    entries.push({
      id: record.id, presetId: record.catalogPresetId ?? record.id, name: record.displayName, hostDescription: "", kind: "connector",
      topic: null, featured: false, recommended: false, unavailable: null, needsClient: false, ownClient: false,
      isGoogle: googleAppOf(record.catalogPresetId ?? record.id, recordUrl(record)) !== null,
      ...connectorState(record, connection, flows[record.id] ?? null), record, connection,
    });
  }
  return entries;
}

export const connectedCount = (entries: readonly AppEntry[]): number => entries.filter((entry) => entry.state === "connected").length;

/** An app the person had working stopped: the only thing the entry buttons mark. */
export const needsLoginAgain = (entries: readonly AppEntry[]): boolean => entries.some((entry) => entry.state === "needs_login");

/** The topics with a chip, in order. A newer host may name others: those apps stay in the full list. */
const TOPIC_ORDER = ["productivity", "communication", "developer", "design", "device"] as const;
export type AppTopic = (typeof TOPIC_ORDER)[number];

/** Topics with at least one app the person can connect. A chip never leads to a list of dead ends. */
export function availableTopics(entries: readonly AppEntry[]): AppTopic[] {
  return TOPIC_ORDER.filter((topic) => entries.some((entry) => entry.topic === topic && entry.state !== "unavailable"));
}

export type AppSectionId = "yours" | "recommended" | "featured" | "more";
export interface AppSection {
  readonly id: AppSectionId;
  readonly entries: readonly AppEntry[];
}

const YOURS: ReadonlySet<AppState> = new Set<AppState>(["connected", "needs_login", "off", "approval", "added"]);

/**
 * Every app once. "Yours" holds what the person already has. An app being connected keeps its place, so the row does not
 * jump away under the pointer while its sign-in runs, fails or is cancelled.
 */
export function appSections(entries: readonly AppEntry[]): AppSection[] {
  const rank = (entry: AppEntry) => (entry.state === "needs_login" ? 0 : entry.state === "approval" ? 1 : 2);
  const yours = entries.filter((entry) => YOURS.has(entry.state));
  const rest = entries.filter((entry) => !YOURS.has(entry.state));
  const recommended = rest.filter((entry) => entry.recommended && entry.state !== "unavailable");
  const featured = rest.filter((entry) => !entry.recommended && entry.featured && entry.state !== "unavailable");
  const taken = new Set([...recommended, ...featured]);
  const more = rest.filter((entry) => !taken.has(entry));
  const sections: AppSection[] = [
    { id: "yours", entries: yours.toSorted((a, b) => rank(a) - rank(b)) },
    { id: "recommended", entries: recommended },
    { id: "featured", entries: featured },
    { id: "more", entries: more.toSorted((a, b) => Number(a.state === "unavailable") - Number(b.state === "unavailable")) },
  ];
  return sections.filter((section) => section.entries.length > 0);
}

export interface AppQuery {
  readonly text: string;
  readonly topic: ConnectorTopic | null;
  readonly connectedOnly: boolean;
}

/** In-memory filter over what the person reads: the name, the shown line and the id. */
export function filterApps(entries: readonly AppEntry[], query: AppQuery, describe: (entry: AppEntry) => string): AppEntry[] {
  const needle = query.text.trim().toLowerCase();
  return entries.filter((entry) =>
    (query.topic === null || entry.topic === query.topic) &&
    (!query.connectedOnly || entry.state === "connected") &&
    (needle === "" || [entry.name, entry.id, describe(entry)].some((text) => text.toLowerCase().includes(needle))));
}

/** Google's client IDs all end this way, so a paste of the wrong value is caught before it is saved. */
export function isGoogleClientId(value: string): boolean {
  return /^[a-z0-9-]+\.apps\.googleusercontent\.com$/i.test(value.trim());
}
