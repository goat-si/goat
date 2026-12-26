// App Connections' actions and shared state: which app is open, the connects this window started, and the link between
// the sign-in status (settings/mcp/mcpOAuthClient.ts) and the connector list (settings/connectors/connectorsStore.ts).
// Tokens and saved clients stay on the host; this module only sends what the person typed.
import { useSyncExternalStore } from "react";
import {
  installCatalogConnector,
  refreshConnectors,
  saveConnectorVaultSecret,
  saveGoogleAiConsent,
  updateConnector,
  useConnectorsSnapshot,
  type ConnectorsScopeSnapshot,
} from "../settings/connectors/connectorsStore.ts";
import { isGoogleAiFailure, sharedMcpOAuthStore, useMcpOAuth, type McpOAuthSnapshot, type McpOAuthStore } from "../settings/mcp/mcpOAuthClient.ts";
import { agreedFingerprint, asksBeforeSignIn, recordAgreement, type AiTransfer } from "./aiTransfer.ts";
import { googleAppId, usesSignIn, type AppEntry, type AppFlow, type AppProblem } from "./appConnectionsModel.ts";
import {
  closeAppConnections,
  getAppConnectionsState,
  openAppConnections,
  registerAppConnectionsOpenHook,
  setAppConnectionsState,
  showApp,
  useAppConnectionsState,
  type AppConnectionsState,
} from "./appConnectionsOpen.ts";

export { closeAppConnections, openAppConnections, showApp, useAppConnectionsState, type AppConnectionsState };

function setFlow(id: string, flow: AppFlow | null): void {
  const { [id]: _previous, ...rest } = getAppConnectionsState().flows;
  setAppConnectionsState({ flows: flow === null ? rest : { ...rest, [id]: flow } });
}

/** How long a cancelled sign-in is mentioned before the app reads as it did. */
export const CANCEL_NOTICE_MS = 5_000;
let notice: { readonly id: string; readonly timer: ReturnType<typeof setTimeout> } | null = null;

function settleCancelled(): void {
  if (notice !== null) clearTimeout(notice.timer);
  notice = null;
  const flows = Object.fromEntries(
    Object.entries(getAppConnectionsState().flows).map(([id, flow]) => [id, flow.kind === "cancelled" ? { kind: "dismissed" as const } : flow]),
  );
  setAppConnectionsState({ flows });
}

function noteCancelled(id: string): void {
  settleCancelled();
  setFlow(id, { kind: "cancelled" });
  notice = { id, timer: setTimeout(settleCancelled, CANCEL_NOTICE_MS) };
}

registerAppConnectionsOpenHook(() => {
  settleCancelled();
  void refreshConnectors(null);
});
if (getAppConnectionsState().open) {
  void refreshConnectors(null);
}

/** A sign-in that started, ended or expired changes what the connector list says: read it again. */
function subscribeSignIns(oauth: McpOAuthStore): (listener: () => void) => () => void {
  return () => {
    let seen = oauth.getSnapshot();
    return oauth.subscribe(() => {
      const next = oauth.getSnapshot();
      const changed = seen.phase === "ready" && next.phase === "ready" &&
        Object.keys({ ...seen.connections, ...next.connections }).some((id) => {
          const before = seen.connections[id], after = next.connections[id];
          return before?.state !== after?.state || before?.updatedAtMs !== after?.updatedAtMs || before?.error !== after?.error;
        });
      if (next.phase === "ready") {
        for (const [id, after] of Object.entries(next.connections)) {
          const flow = getAppConnectionsState().flows[id]?.kind;
          if (seen.connections[id]?.state !== "pending" || after.state === "pending") continue;
          if (after.error === "access_denied" && flow === undefined) noteCancelled(id);
          // The sign-in this window stopped waiting for is over, so the next one is watched again.
          else if (flow === "dismissed" || flow === "cancelled" || flow === "failed") setFlow(id, null);
        }
        seen = next;
      }
      if (changed) void refreshConnectors(null);
    });
  };
}

const links = new WeakMap<McpOAuthStore, (listener: () => void) => () => void>();
function signInLink(oauth: McpOAuthStore): (listener: () => void) => () => void {
  const link = links.get(oauth) ?? subscribeSignIns(oauth);
  links.set(oauth, link);
  return link;
}

/** This computer's connectors and sign-ins, kept in step while something shows them. */
export function useAppConnectionsData(live: boolean): { readonly connectors: ConnectorsScopeSnapshot; readonly oauth: McpOAuthSnapshot } {
  const oauth = sharedMcpOAuthStore();
  useSyncExternalStore(signInLink(oauth), () => 0, () => 0);
  return { connectors: useConnectorsSnapshot(null, live), oauth: useMcpOAuth(oauth) };
}

export interface OwnClient {
  readonly clientId: string;
  readonly clientSecret: string;
  /** Every catalog app the same client signs in to, this one included. */
  readonly appIds: readonly string[];
}

/** Records the agreement where it counts. A host that decides has to accept it first: otherwise nothing is connected. */
async function rememberAgreement(entry: AppEntry, ai: AiTransfer): Promise<AppProblem | null> {
  if (ai.blocked !== null) return "google_ai_transfer_blocked";
  if (ai.hostDecides && ai.rule !== "local") {
    // Without a fingerprint the host cannot say what was agreed to, so it would refuse the data anyway.
    if (ai.fingerprint === null) return "google_ai_transfer_unavailable";
    const saved = await saveGoogleAiConsent(googleAppId(entry), ai.fingerprint, true);
    if (!saved.ok) {
      // The AI, account or plan is not the one on screen any more: read the current one, so the next question is right.
      void refreshConnectors(null);
      return isGoogleAiFailure(saved.code) ? saved.code : saved.code === "network_error" || saved.code === "host_offline" ? "network" : "google_ai_transfer_unavailable";
    }
  }
  recordAgreement(entry.id, ai.fingerprint);
  return null;
}

/** Agreeing again for an app that is already connected, after the AI changed. */
export async function confirmAi(entry: AppEntry, ai: AiTransfer): Promise<void> {
  const problem = await rememberAgreement(entry, ai);
  setFlow(entry.id, problem === null ? null : { kind: "failed", code: problem });
}

const agreementGone = (problem: AppProblem | null): boolean => problem === "google_ai_transfer_consent_required" || problem === "google_ai_transfer_fingerprint_stale";

/** Why the host did not add an app or switch it on. Without an agreement it does neither for a Google app. */
function saveProblem(code: string | undefined): AppProblem {
  return isGoogleAiFailure(code) ? code : code === "network_error" || code === "host_offline" ? "network" : "install_failed";
}

/** What has to be in place on the host before the sign-in page opens. */
async function prepareApp(entry: AppEntry, client: OwnClient | null, agreedTo: AiTransfer | null): Promise<AppProblem | null> {
  const refused = agreedTo === null ? null : await rememberAgreement(entry, agreedTo);
  if (refused !== null) return refused;
  if (client) {
    for (const appId of client.appIds) {
      const id = await saveConnectorVaultSecret(null, appId, "oauth_client_id", client.clientId);
      const secret = id.ok ? await saveConnectorVaultSecret(null, appId, "oauth_client_secret", client.clientSecret) : id;
      if (!secret.ok) return secret.code === "vault_write_failed" ? "store_locked" : "store";
    }
  }
  if (entry.record === null) {
    const installed = await installCatalogConnector(null, entry.presetId);
    if (!installed.ok) return saveProblem(installed.code);
  } else if (!entry.record.enabled) {
    const enabled = await updateConnector(null, { connectorId: entry.record.id, enabled: true });
    if (!enabled.ok) return saveProblem(enabled.code);
  }
  return null;
}

/**
 * Connects an app in one click: saves the person's client when given, adds the app to this computer when it is new, then
 * opens the app's own sign-in page. Must run inside the click, since a plain browser opens a page only then.
 *
 * A Google app opens nothing until the question about its content is settled: `agreedTo` is the AI the person just agreed
 * to, `ai` the one that answers now, which they may have agreed to before. Without either, their page asks.
 */
export async function connectApp(entry: AppEntry, { client = null, agreedTo = null, ai = agreedTo }: { readonly client?: OwnClient | null; readonly agreedTo?: AiTransfer | null; readonly ai?: AiTransfer | null } = {}): Promise<boolean> {
  if (entry.isGoogle && (ai === null || ai.blocked !== null || (agreedTo === null && asksBeforeSignIn(ai, agreedFingerprint(entry.id))))) {
    setAppConnectionsState({ appId: entry.id });
    setFlow(entry.id, { kind: "failed", code: ai !== null && ai.blocked !== null ? "google_ai_transfer_blocked" : "google_ai_transfer_consent_required" });
    return false;
  }
  const oauth = sharedMcpOAuthStore();
  if (oauth.getSnapshot().busy !== null) {
    setFlow(entry.id, { kind: "failed", code: "busy" });
    return false;
  }
  const starting: AppFlow = { kind: "starting" };
  setFlow(entry.id, starting);
  // Cancelled meanwhile: nothing may open any more.
  const wanted = () => getAppConnectionsState().flows[entry.id] === starting;
  let problem: AppProblem | null = null;
  const started = await oauth.signIn(entry.id, undefined, undefined, { wanted, prepare: async () => {
    problem = await prepareApp(entry, client, agreedTo);
    // The sign-in store only knows its own reasons. This window shows the exact one from `problem`.
    if (problem === null && !wanted()) return "access_denied";
    return problem === null ? null : problem === "store_locked" || problem === "store" || problem === "network" || isGoogleAiFailure(problem) ? problem : "invalid_request";
  } });
  if (!wanted()) return false;
  const refused = started ? null : problem ?? oauth.getSnapshot().failure?.code ?? "network";
  // The host has no agreement for this app: what this device remembers no longer counts, so the page asks again.
  if (agreementGone(refused)) recordAgreement(entry.id, null);
  if (!started && isGoogleAiFailure(oauth.getSnapshot().failure?.code)) void refreshConnectors(null);
  setFlow(entry.id, refused === null ? null : { kind: "failed", code: refused });
  return started;
}

/** Stops waiting for a sign-in here. The page in the browser may still be finished, and then the app connects. */
export function cancelConnect(id: string): void {
  noteCancelled(id);
}

/** The person allows exactly what the host last read from the app; a list that changed since is refused. */
export async function allowApp(entry: AppEntry): Promise<boolean> {
  if (!entry.record) return false;
  const result = await updateConnector(null, { connectorId: entry.record.id, reconsent: true, expectedSurfaceHash: entry.record.surfaceHash });
  setFlow(entry.id, result.ok ? null : { kind: "failed", code: "install_failed" });
  return result.ok;
}

/** Switches an app back on. A Google app needs the agreement for the AI that answers now: `agreedTo` is the one just given. */
export async function turnOnApp(entry: AppEntry, agreedTo: AiTransfer | null = null): Promise<boolean> {
  if (!entry.record) return false;
  let problem = agreedTo === null ? null : await rememberAgreement(entry, agreedTo);
  if (problem === null) {
    const result = await updateConnector(null, { connectorId: entry.record.id, enabled: true });
    if (!result.ok) problem = saveProblem(result.code);
  }
  if (agreementGone(problem)) recordAgreement(entry.id, null);
  if (isGoogleAiFailure(problem)) {
    setAppConnectionsState({ appId: entry.id });
    void refreshConnectors(null);
  }
  setFlow(entry.id, problem === null ? null : { kind: "failed", code: problem });
  return problem === null;
}

/** Switches an app off: the host refuses every call to it until it is on again. */
export async function turnOffApp(entry: AppEntry): Promise<boolean> {
  if (!entry.record) return false;
  const result = await updateConnector(null, { connectorId: entry.record.id, enabled: false });
  setFlow(entry.id, result.ok ? null : { kind: "failed", code: saveProblem(result.code) });
  return result.ok;
}

/** Signs the app out on this computer and, when the app supports it, at the app. Its settings stay for next time. */
export async function disconnectApp(entry: AppEntry, ai: AiTransfer | null = null): Promise<boolean> {
  // The host reports no sign-in for a server with its own header, even when an older account is still listed. That header
  // outlives a sign-out, so the app goes off first.
  const live = entry.connection !== null && entry.connection.state !== "signed_out";
  if (!live && !(await turnOffApp(entry))) return false;
  if (!usesSignIn(entry)) return true;
  const done = await sharedMcpOAuthStore().signOut(entry.id);
  // The next connection asks again. The sign-out already happened, so a host that cannot record this changes nothing.
  if (done && entry.isGoogle) recordAgreement(entry.id, null);
  if (done && entry.isGoogle && ai?.hostDecides === true && ai.fingerprint !== null) await saveGoogleAiConsent(googleAppId(entry), ai.fingerprint, false);
  if (done) {
    setFlow(entry.id, null);
    await refreshConnectors(null);
  } else {
    setFlow(entry.id, { kind: "failed", code: sharedMcpOAuthStore().getSnapshot().failure?.code ?? "network" });
  }
  return done;
}
