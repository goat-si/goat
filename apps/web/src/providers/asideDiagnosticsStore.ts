// External store for Settings > Providers > Aside diagnostics, read-only CLI discovery, and
// Remote Control folder grants (`/api/providers/aside/*`).
// Zero useEffect hooks: subscribe-driven fetch with AbortController cleanup and scope isolation.
import { writeClipboardText } from "../bot-home/useCopyFeedback.ts";
import { visibleInterval } from "../lib/visibleInterval.ts";
import { useSyncExternalStore } from "react";
import { subscribeDesktopHostEndpoint } from "../host/desktopHostEndpoint.ts";
import { hostAuthToken, hostHttpBase } from "../host/hostHttpBase.ts";
import { hostedHttp } from "../hosted/hostedHttp.ts";
import { webT } from "../i18n/index.ts";
import { createScopedStore } from "../lib/scopedStore.ts";

export interface AsideConfigDiagnostics {
  readonly apiUrl: string;
  readonly customApiUrl: boolean;
  readonly hasApiToken: boolean;
  readonly account?: string;
  readonly accountSelectorActive: boolean;
  readonly profile?: string;
  readonly host?: string;
  readonly onThisMachine: boolean;
  readonly preferredTransport: "remote_control" | "cli_fallback" | (string & {});
}

export interface AsideDiscoveredAccount {
  readonly selector: string;
  readonly label: string;
  readonly active: boolean;
  readonly subscriptionPlan?: string;
  readonly hasSession: boolean;
  readonly profileIds?: readonly string[];
}

export interface AsideDiscoveredHost {
  readonly id: string;
  readonly label: string;
  readonly online: boolean;
  readonly remoteControlEnabled: boolean;
  readonly isDefault: boolean;
  readonly isLocal: boolean;
}

export interface AsideDiscoveredProfile {
  readonly profileId: string;
  readonly label: string;
  readonly connected: boolean;
}

export interface AsideFolderGrant {
  readonly path: string;
  readonly grantId?: string;
  readonly label?: string;
  readonly scope?: string;
  readonly grantedAt?: string;
}

export interface AsideDiscoveryError {
  readonly scope: string;
  readonly kind: string;
  readonly message: string;
}

export interface AsideDiagnosticsReport {
  readonly config: AsideConfigDiagnostics;
  readonly accounts: readonly AsideDiscoveredAccount[];
  readonly hosts: readonly AsideDiscoveredHost[];
  readonly profiles: readonly AsideDiscoveredProfile[];
  readonly folderGrants: readonly AsideFolderGrant[];
  readonly folderGrantsOmitted?: number;
  readonly remoteHostId?: string;
  readonly grantsAvailable: boolean;
  readonly grantsError?: string;
  readonly discoveryErrors?: readonly AsideDiscoveryError[];
}

export interface AsideDiagnosticsSnapshot {
  readonly status: "idle" | "loading" | "ready" | "error";
  readonly data: AsideDiagnosticsReport | null;
  readonly revokingPath: string | null;
  readonly errorMessage: string | null;
  readonly revokeError: string | null;
}

const INITIAL_SNAPSHOT: AsideDiagnosticsSnapshot = {
  status: "idle",
  data: null,
  revokingPath: null,
  errorMessage: null,
  revokeError: null,
};

interface AsideScopeMeta {
  readonly instanceId: string;
  readonly remoteMachineId: string | null;
}

const store = createScopedStore<AsideDiagnosticsSnapshot, AsideScopeMeta>({
  initialSnapshot: INITIAL_SNAPSHOT,
});
const { entries, emit, getOrCreateEntry, noopSnapshot, noopSubscribe } = store;
const demoRevokedPaths = new Map<string, Set<string>>();

interface ResolvedEndpoint {
  readonly base: string;
  readonly fetchFn: typeof fetch;
  readonly token: string | null;
}

function resolveEndpoint(): ResolvedEndpoint | null {
  const hosted = hostedHttp();
  if (hosted) {
    return { base: hosted.base.replace(/\/$/, ""), fetchFn: hosted.fetch, token: null };
  }
  const base = hostHttpBase();
  if (!base) return null;
  return { base: base.replace(/\/$/, ""), fetchFn: fetch.bind(globalThis), token: hostAuthToken() };
}

function isDemoAsideScene(): boolean {
  if (typeof window === "undefined") return false;
  const params = new URLSearchParams(window.location.search);
  return params.get("fake") === "aside-picker";
}

function demoDiagnosticsFor(instanceId: string): AsideDiagnosticsReport {
  const revoked = demoRevokedPaths.get(instanceId) ?? new Set<string>();
  const allGrants: readonly AsideFolderGrant[] = [
    { path: "~/Developer/goat2", grantId: "grant-goat2", scope: "read-write" },
    { path: "~/Documents/design-specs", grantId: "grant-specs", scope: "read-only" },
  ];
  return {
    config: {
      apiUrl: "https://api.aside.com",
      customApiUrl: false,
      hasApiToken: true,
      account: "u0",
      accountSelectorActive: false,
      profile: "default",
      host: "mac-studio",
      onThisMachine: false,
      preferredTransport: "remote_control",
    },
    accounts: [
      { selector: "u0", label: "Work Space", active: true, subscriptionPlan: "Pro", hasSession: true, profileIds: ["default", "qa"] },
      { selector: "u1", label: "Personal", active: false, subscriptionPlan: "Free", hasSession: false, profileIds: ["default"] },
    ],
    hosts: [
      { id: "mac-studio", label: "Mac Studio", online: true, remoteControlEnabled: true, isDefault: true, isLocal: false },
      { id: "local", label: "This Mac", online: true, remoteControlEnabled: true, isDefault: false, isLocal: true },
    ],
    profiles: [
      { profileId: "default", label: "Default", connected: true },
      { profileId: "qa", label: "QA Browser", connected: false },
    ],
    folderGrants: allGrants.filter((g) => !revoked.has(g.path)),
    remoteHostId: "mac-studio",
    grantsAvailable: true,
  };
}

function buildAsideUrl(base: string, path: "diagnostics" | "goat-tools" | "goat-tools/key" | "goat-tools/show-aside", instanceId: string, remoteMachineId: string | null): string {
  const params = new URLSearchParams({ instanceId });
  if (remoteMachineId) params.set("machine", remoteMachineId);
  return `${base}/api/providers/aside/${path}?${params.toString()}`;
}

function buildRevokeUrl(base: string, remoteMachineId: string | null): string {
  if (!remoteMachineId) return `${base}/api/providers/aside/folder-grants/revoke`;
  return `${base}/api/providers/aside/folder-grants/revoke?machine=${encodeURIComponent(remoteMachineId)}`;
}

function buildAuthHeaders(token: string | null, jsonBody: boolean): Record<string, string> {
  const headers: Record<string, string> = {};
  if (token) headers.Authorization = `Bearer ${token}`;
  if (jsonBody) headers["Content-Type"] = "application/json";
  return headers;
}

async function readErrorMessage(res: Response, fallback: string): Promise<string> {
  try {
    const body = (await res.json()) as { error?: { message?: unknown }; message?: unknown };
    if (typeof body?.error?.message === "string" && body.error.message.trim()) {
      return body.error.message.trim();
    }
    if (typeof body?.message === "string" && body.message.trim()) {
      return body.message.trim();
    }
  } catch {
    // Non-JSON error body; keep fallback.
  }
  return fallback;
}

function asideDiagnosticsKey(
  instanceId: string,
  remoteMachineId: string | null,
  configSignature: string,
): string {
  return `${instanceId}::${remoteMachineId ?? "local"}::${configSignature}`;
}

/** Drop stale cached entries for `instanceId` and refresh any open panel after a config write. */
export function invalidateAsideDiagnostics(instanceId: string): void {
  for (const entry of goatToolsStore.entries.values()) {
    if (entry.meta.instanceId === instanceId) void loadGoatTools(entry);
  }
  for (const [key, entry] of [...entries]) {
    if (entry.meta.instanceId !== instanceId) continue;
    if (entry.listeners.size === 0) {
      entry.controller?.abort();
      entries.delete(key);
    } else {
      void refreshAsideDiagnostics(key, entry.meta.instanceId, entry.meta.remoteMachineId);
    }
  }
}

export async function refreshAsideDiagnostics(
  key: string,
  instanceId: string,
  remoteMachineId: string | null,
): Promise<void> {
  const entry = getOrCreateEntry(key, { instanceId, remoteMachineId });
  entry.controller?.abort();

  if (isDemoAsideScene()) {
    emit(entry, {
      status: "ready",
      data: demoDiagnosticsFor(instanceId),
      revokingPath: null,
      errorMessage: null,
      revokeError: null,
    });
    return;
  }

  const endpoint = resolveEndpoint();
  if (!endpoint) {
    emit(entry, {
      ...entry.snapshot,
      status: "error",
      revokingPath: null,
      errorMessage: webT("providers.aside.diagnostics.unavailable"),
      revokeError: null,
    });
    return;
  }

  const controller = new AbortController();
  entry.controller = controller;
  const reqGen = ++entry.generation;
  emit(entry, {
    ...entry.snapshot,
    status: "loading",
    revokingPath: null,
    errorMessage: null,
    revokeError: null,
  });

  try {
    const res = await endpoint.fetchFn(
      buildAsideUrl(endpoint.base, "diagnostics", instanceId, remoteMachineId),
      {
        method: "GET",
        headers: buildAuthHeaders(endpoint.token, false),
        signal: controller.signal,
      },
    );
    if (entry.generation !== reqGen || entries.get(key) !== entry) return;
    if (!res.ok) {
      const msg = await readErrorMessage(res, webT("providers.aside.diagnostics.unavailable"));
      if (entry.generation !== reqGen || entries.get(key) !== entry) return;
      emit(entry, {
        ...entry.snapshot,
        status: "error",
        revokingPath: null,
        errorMessage: msg,
      });
      return;
    }
    const payload = (await res.json()) as { diagnostics?: AsideDiagnosticsReport };
    if (entry.generation !== reqGen || entries.get(key) !== entry) return;
    emit(entry, {
      status: "ready",
      data: payload.diagnostics ?? null,
      revokingPath: null,
      errorMessage: null,
      revokeError: null,
    });
  } catch (err) {
    if (controller.signal.aborted || entry.generation !== reqGen || entries.get(key) !== entry) return;
    emit(entry, {
      ...entry.snapshot,
      status: "error",
      revokingPath: null,
      errorMessage: err instanceof Error && err.message ? err.message : webT("providers.aside.diagnostics.unavailable"),
    });
  }
}

export async function revokeAsideFolderGrant(
  key: string,
  instanceId: string,
  remoteMachineId: string | null,
  grant: AsideFolderGrant,
  hostId?: string,
): Promise<boolean> {
  const entry = getOrCreateEntry(key, { instanceId, remoteMachineId });
  if (isDemoAsideScene()) {
    let set = demoRevokedPaths.get(instanceId);
    if (!set) {
      set = new Set<string>();
      demoRevokedPaths.set(instanceId, set);
    }
    set.add(grant.path);
    emit(entry, {
      status: "ready",
      data: demoDiagnosticsFor(instanceId),
      revokingPath: null,
      errorMessage: null,
      revokeError: null,
    });
    return true;
  }

  const endpoint = resolveEndpoint();
  if (!endpoint) {
    emit(entry, {
      ...entry.snapshot,
      revokingPath: null,
      revokeError: webT("providers.aside.diagnostics.unavailable"),
    });
    return false;
  }

  emit(entry, {
    ...entry.snapshot,
    revokingPath: grant.path,
    revokeError: null,
  });

  try {
    const res = await endpoint.fetchFn(buildRevokeUrl(endpoint.base, remoteMachineId), {
      method: "POST",
      headers: buildAuthHeaders(endpoint.token, true),
      body: JSON.stringify({
        instanceId,
        path: grant.path,
        ...(grant.grantId ? { grantId: grant.grantId } : {}),
        ...(hostId ? { hostId } : {}),
      }),
    });
    if (!res.ok) {
      const msg = await readErrorMessage(res, webT("providers.aside.folderGrants.revokeFailed"));
      emit(entry, {
        ...entry.snapshot,
        revokingPath: null,
        revokeError: msg,
      });
      return false;
    }
    // Clear busy lock and reflect the confirmed revocation immediately so a failed follow-up
    // refresh never leaves buttons locked or displays the revoked grant as active.
    const nextData = entry.snapshot.data
      ? {
          ...entry.snapshot.data,
          folderGrants: entry.snapshot.data.folderGrants.filter((g) => g.path !== grant.path),
        }
      : null;
    emit(entry, {
      ...entry.snapshot,
      data: nextData,
      revokingPath: null,
      revokeError: null,
    });
    await refreshAsideDiagnostics(key, instanceId, remoteMachineId);
    return true;
  } catch (err) {
    emit(entry, {
      ...entry.snapshot,
      revokingPath: null,
      revokeError: err instanceof Error && err.message ? err.message : webT("providers.aside.folderGrants.revokeFailed"),
    });
    return false;
  }
}

export function useAsideDiagnostics(
  instanceId: string,
  remoteMachineId: string | null,
  configSignature: string,
  enabled: boolean,
): { readonly key: string; readonly snapshot: AsideDiagnosticsSnapshot } {
  const key = asideDiagnosticsKey(instanceId, remoteMachineId, configSignature);
  const subscribe = enabled
    ? store.getStableSubscribe(key, { instanceId, remoteMachineId }, (entry) => {
        if (entry.snapshot.status === "idle") {
          void refreshAsideDiagnostics(key, instanceId, remoteMachineId);
        }
        return subscribeDesktopHostEndpoint(() => {
          if (entry.listeners.size > 0 && resolveEndpoint() !== null) {
            void refreshAsideDiagnostics(key, instanceId, remoteMachineId);
          }
        });
      })
    : noopSubscribe;
  const getSnapshot = enabled ? store.getStableSnapshot(key) : noopSnapshot;
  const snapshot = useSyncExternalStore(subscribe, getSnapshot, noopSnapshot);
  return { key, snapshot };
}

/** A key Aside can sign in to GOAT with. The times are ISO dates. */
export interface AsideKey {
  readonly id: string;
  /** The Aside account it was made for, such as u1. */
  readonly account: string | null;
  readonly isOwn: boolean;
  readonly createdAt: string;
  readonly expiresAt: string | null;
  readonly lastUsedAt: string | null;
}

/** Whether Aside has this GOAT's MCP server. "state" is null while GOAT does not know. */
export interface AsideGoatTools {
  readonly state: "connected" | "missing" | "off" | "no_tools" | "other_goat" | "wrong_address" | "key_refused" | "key_ends_soon" | "key_used" | null;
  readonly address: string | null;
  readonly canShow: boolean;
  /** The name of the Aside account this is about. */
  readonly account: string | null;
  readonly keys: readonly AsideKey[];
  /** The key made by the last press, until Aside has the entry or the person cancels. */
  readonly made: { readonly id: string; readonly header: string; readonly at: number; readonly account: string | null } | null;
  readonly step: "making" | "closed" | "failed" | "done" | "used" | null;
}

const GOAT_TOOLS_UNKNOWN: AsideGoatTools = { state: null, address: null, canShow: false, account: null, keys: [], made: null, step: null };
const goatToolsStore = createScopedStore<AsideGoatTools, { readonly instanceId: string; readonly remoteMachineId: string | null }>({ initialSnapshot: GOAT_TOOLS_UNKNOWN });
type GoatToolsEntry = ReturnType<typeof goatToolsStore.getOrCreateEntry>;
const goatToolsLookers = new WeakMap<GoatToolsEntry, object>();
/** While a key waits for its first use. */
const LOOK_EVERY_MS = 3_000;
/** The host ends an unused key then. */
const KEY_MS = 600_000;
const CLIPBOARD_MS = 120_000;

/** Empties the clipboard when it still holds the key and the page may read it. */
async function forgetCopied(header: string): Promise<void> {
  // The person is in Aside. A page without the focus cannot read the clipboard.
  if (!document.hasFocus()) return window.addEventListener("focus", () => void forgetCopied(header), { once: true });
  try {
    if ((await navigator.clipboard.readText()) === header) await navigator.clipboard.writeText("");
  } catch {
    // The page may not read it.
  }
}

/** When the unused key of this account ends that the page cannot show any more, as the person left the page meanwhile. */
export function waitingAsideKey({ state, made, keys }: AsideGoatTools): { readonly id: string; readonly endsAt: Date } | null {
  const key = made || state === "connected" ? undefined : keys.find(({ isOwn, lastUsedAt }) => isOwn && !lastUsedAt);
  return key ? { id: key.id, endsAt: new Date(Date.parse(key.createdAt) + KEY_MS) } : null;
}

async function askGoatTools(entry: GoatToolsEntry, path: "goat-tools" | "goat-tools/key" | "goat-tools/show-aside", method: string, id?: string, evenUsed = false): Promise<Response | null> {
  const endpoint = resolveEndpoint();
  if (!endpoint || isDemoAsideScene()) return null;
  const url = buildAsideUrl(endpoint.base, path, entry.meta.instanceId, entry.meta.remoteMachineId) + (id ? `&id=${encodeURIComponent(id)}` : "") + (evenUsed ? "&evenUsed=true" : "");
  try {
    return await endpoint.fetchFn(url, { method, headers: buildAuthHeaders(endpoint.token, false), signal: entry.controller?.signal ?? null });
  } catch {
    return null;
  }
}

async function loadGoatTools(entry: GoatToolsEntry): Promise<void> {
  const generation = ++entry.generation;
  const res = await askGoatTools(entry, "goat-tools", "GET");
  // Not known shows nothing. A host without the route answers so too.
  const found = res?.ok ? ((await res.json().catch(() => ({}))) as Partial<AsideGoatTools>) : {};
  if (entry.generation !== generation || entry.listeners.size === 0) return;
  const { step, made } = entry.snapshot;
  const { state = null, account = null } = found;
  const keys = found.keys ?? entry.snapshot.keys;
  const isUsed = (id: string | undefined) => keys.some((key) => key.id === id && key.lastUsedAt !== null);
  const isDone = state === "connected" && (made !== null || isUsed(waitingAsideKey(entry.snapshot)?.id));
  // The key was used, or the page is about another account now, where this key does not belong.
  const isOver = isDone || (state === "key_used" && isUsed(made?.id)) || (account !== null && made?.account != null && account !== made.account);
  if (made && isOver) void forgetCopied(made.header);
  goatToolsStore.emit(entry, {
    state, address: found.address ?? null, canShow: found.canShow ?? false, account, keys,
    made: made && !isOver && Date.now() - made.at < KEY_MS ? made : null, step: isDone ? "done" : step,
  });
}

export function useAsideGoatTools(instanceId: string, remoteMachineId: string | null, configSignature: string) {
  const key = asideDiagnosticsKey(instanceId, remoteMachineId, configSignature);
  const subscribe = goatToolsStore.getStableSubscribe(key, { instanceId, remoteMachineId }, (entry) => {
    if (!entry.controller) entry.controller = new AbortController();
    // One part of the page looks for all of them.
    const me = {};
    if (entry.listeners.size === 1) void loadGoatTools(entry);
    const stopLooking = visibleInterval(() => {
      if (!goatToolsLookers.has(entry)) goatToolsLookers.set(entry, me);
      if ((entry.snapshot.made || entry.snapshot.keys.some((listed) => !listed.lastUsedAt)) && goatToolsLookers.get(entry) === me) void loadGoatTools(entry);
    }, LOOK_EVERY_MS);
    const stop = subscribeDesktopHostEndpoint(() => void loadGoatTools(entry));
    return () => {
      stopLooking();
      if (goatToolsLookers.get(entry) === me) goatToolsLookers.delete(entry);
      stop();
    };
  });
  const snapshot = useSyncExternalStore(subscribe, goatToolsStore.getStableSnapshot(key), goatToolsStore.noopSnapshot);
  return { ...snapshot, key };
}

function goatToolsEntry(key: string): GoatToolsEntry | undefined {
  return goatToolsStore.entries.get(key);
}

/** Makes a key for Aside. The host revokes one that an earlier press made and nobody used. */
export async function connectAsideGoatTools(key: string): Promise<void> {
  const entry = goatToolsEntry(key);
  if (!entry || entry.snapshot.step === "making") return;
  goatToolsStore.emit(entry, { ...entry.snapshot, made: null, step: "making" });
  const res = await askGoatTools(entry, "goat-tools/key", "POST");
  const made = res?.ok ? ((await res.json().catch(() => null)) as { id: string; key: string; address: string; account: string | null } | null) : null;
  if (made) {
    const header = `Authorization=Bearer ${made.key}`;
    goatToolsStore.emit(entry, { ...entry.snapshot, address: made.address, made: { id: made.id, header, at: Date.now(), account: made.account }, account: made.account ?? entry.snapshot.account, step: null });
  } else {
    goatToolsStore.emit(entry, { ...entry.snapshot, step: res?.status === 503 ? "closed" : "failed" });
  }
}

export async function cancelAsideGoatTools(key: string): Promise<void> {
  const entry = goatToolsEntry(key);
  const made = entry?.snapshot.made;
  if (!entry || !made) return;
  // A look that is under way still lists the key.
  entry.generation++;
  goatToolsStore.emit(entry, { ...entry.snapshot, keys: entry.snapshot.keys.filter((listed) => listed.id !== made.id), made: null, step: null });
  void forgetCopied(made.header);
  const res = await askGoatTools(entry, "goat-tools/key", "DELETE", made.id);
  const { used } = res?.ok ? ((await res.json().catch(() => ({}))) as { used?: boolean }) : {};
  if (entry.snapshot.made) return;
  if (used) goatToolsStore.emit(entry, { ...entry.snapshot, state: "key_used", step: "used" });
  await loadGoatTools(entry);
}

/** Whether the key is gone. */
export async function revokeAsideKey(key: string, id: string): Promise<boolean> {
  const entry = goatToolsEntry(key);
  if (!entry) return false;
  const res = await askGoatTools(entry, "goat-tools/key", "DELETE", id, true);
  // What the page said about the key before is over.
  if (res?.ok) {
    const { made } = entry.snapshot;
    if (made?.id === id) void forgetCopied(made.header);
    goatToolsStore.emit(entry, { ...entry.snapshot, made: made?.id === id ? null : made, step: null });
  }
  await loadGoatTools(entry);
  return res?.ok === true;
}

export async function showAside(key: string): Promise<void> {
  const entry = goatToolsEntry(key);
  const res = entry && (await askGoatTools(entry, "goat-tools/show-aside", "POST"));
  if (entry && res?.status === 503) goatToolsStore.emit(entry, { ...entry.snapshot, step: "closed" });
}

/** Copies the line with the key, and takes it out of the clipboard later. */
export async function copyAsideKey(header: string): Promise<void> {
  await writeClipboardText(header);
  setTimeout(() => void forgetCopied(header), CLIPBOARD_MS);
}
