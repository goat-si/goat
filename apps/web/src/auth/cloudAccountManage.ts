// Sibling account-management & deletion client for GOAT 2 Cloud Auth (`/api/account/{unbind,delete}`).
// Kept separate from `cloudAccountClient.ts` to keep every file well under the 1000-line ratchet.
import { type SnapshotSource, useSelectedSnapshot } from "../lib/selectedSnapshot.ts";
import {
  applyCloudAccountStatusUpdate,
  getCloudAccountHttpBridge,
  refreshCloudAccountStatus,
} from "./cloudAccountClient.ts";
import { asNonEmptyString as asString, asRecord } from "~/lib/records.ts";
import { parseCloudAccountStatus, type CloudAccountStatusPayload } from "./cloudAccountCodec.ts";
import { webT } from "../i18n/index.ts";

export const DELETE_ACCOUNT_CONFIRM_PHRASE = "DELETE ACCOUNT";

export interface DeleteAccountStep {
  readonly step: string;
  readonly status: "ok" | "skipped" | "failed" | string;
  readonly detail?: string | null;
}

export interface CloudAccountUnbindResult {
  readonly unbound: boolean;
  readonly status: CloudAccountStatusPayload;
}

export interface CloudAccountDeleteResult {
  readonly deleted: boolean;
  readonly completed: boolean;
  readonly deletionPending: boolean;
  readonly inFlight?: boolean;
  readonly errorCode?: string | null;
  readonly message?: string | null;
  readonly steps: ReadonlyArray<DeleteAccountStep>;
  readonly partialWarnings: ReadonlyArray<DeleteAccountStep>;
  readonly status: CloudAccountStatusPayload | null;
}

export interface CloudAccountManageSnapshot {
  readonly busyAction: "unbind" | "delete" | null;
  readonly inFlightDeletion: boolean;
  readonly deletedNotice: {
    readonly message: string | null;
    readonly partialWarnings: ReadonlyArray<DeleteAccountStep>;
    readonly meshStillBound: boolean;
  } | null;
  readonly lastDeleteSteps: ReadonlyArray<DeleteAccountStep>;
  readonly lastDeleteError: string | null;
  readonly lastUnbindError: string | null;
}

function makeInitialManageSnapshot(): CloudAccountManageSnapshot {
  return {
    busyAction: null,
    inFlightDeletion: false,
    deletedNotice: null,
    lastDeleteSteps: [],
    lastDeleteError: null,
    lastUnbindError: null,
  };
}

let manageState: CloudAccountManageSnapshot = makeInitialManageSnapshot();
const manageListeners = new Set<() => void>();
let inFlightPollTimer: ReturnType<typeof setTimeout> | null = null;
let inFlightPollGeneration = 0;

function emitManage(next: CloudAccountManageSnapshot): void {
  manageState = next;
  for (const listener of manageListeners) listener();
}

function stopInFlightPoll(): void {
  inFlightPollGeneration += 1;
  if (inFlightPollTimer !== null) {
    clearTimeout(inFlightPollTimer);
    inFlightPollTimer = null;
  }
}

function parseSteps(raw: unknown): DeleteAccountStep[] {
  if (!Array.isArray(raw)) return [];
  const out: DeleteAccountStep[] = [];
  for (const entry of raw) {
    const rec = asRecord(entry);
    if (!rec) continue;
    const step = asString(rec.step);
    const status = asString(rec.status);
    if (!step || !status) continue;
    out.push({ step, status, detail: asString(rec.detail) });
  }
  return out;
}

function authJsonHeaders(token: string): Record<string, string> {
  const headers: Record<string, string> = { "Content-Type": "application/json" };
  if (token.length > 0) headers.Authorization = `Bearer ${token}`;
  return headers;
}

function startInFlightStatusPolling(): void {
  stopInFlightPoll();
  const gen = inFlightPollGeneration;
  let attempts = 0;
  const maxAttempts = 15;
  const schedule = (): void => {
    inFlightPollTimer = setTimeout(() => {
      inFlightPollTimer = null;
      if (gen !== inFlightPollGeneration) return;
      attempts += 1;
      void refreshCloudAccountStatus({ silent: true }).then((latest) => {
        if (gen !== inFlightPollGeneration) return;
        if (latest && !latest.deletionPending && !latest.authenticated) {
          emitManage({
            ...manageState,
            inFlightDeletion: false,
            deletedNotice: {
              message: null,
              partialWarnings: manageState.deletedNotice?.partialWarnings ?? [],
              meshStillBound: latest.meshBound === true,
            },
            lastDeleteError: null,
          });
          return;
        }
        if (latest?.deletionPending) {
          emitManage({ ...manageState, inFlightDeletion: false });
          return;
        }
        if (attempts < maxAttempts) {
          schedule();
        } else {
          emitManage({ ...manageState, inFlightDeletion: false });
        }
      });
    }, 2000);
  };
  schedule();
}

export function clearCloudAccountDeletedNotice(): void {
  if (manageState.deletedNotice !== null) {
    emitManage({ ...manageState, deletedNotice: null });
  }
}

export async function unbindCloudAccountMesh(): Promise<CloudAccountUnbindResult> {
  const { config, fetchImpl, snapshot } = getCloudAccountHttpBridge();
  if (snapshot.fakeMode !== null) {
    const next: CloudAccountStatusPayload = {
      authenticated: false,
      authGateRequired: true,
      status: "anonymous",
      loginUrl: snapshot.data?.loginUrl ?? "https://auth.trygoat.ai",
      providers: snapshot.data?.providers ?? { google: "enabled", github: "disabled" },
      account: null,
      earlyAccess: null,
      meshBound: false,
      deletionPending: false,
      deletionHold: snapshot.data?.deletionHold === true,
      activeRunsCount: 0,
      pushDevicesCount: 0,
    };
    applyCloudAccountStatusUpdate(next);
    emitManage({
      ...manageState,
      busyAction: null,
      lastUnbindError: null,
      deletedNotice: manageState.deletedNotice
        ? { ...manageState.deletedNotice, meshStillBound: false }
        : null,
    });
    return { unbound: true, status: next };
  }
  if (!config) throw new Error(webT("appError.localHostDisconnected"));
  emitManage({ ...manageState, busyAction: "unbind", lastUnbindError: null });
  try {
    const res = await fetchImpl(`${config.baseUrl}/api/account/unbind`, {
      method: "POST",
      cache: "no-store",
      headers: authJsonHeaders(config.token),
      body: JSON.stringify({ confirm: true }),
    });
    const raw: unknown = await res.json().catch(() => null);
    const rec = asRecord(raw);
    if (!res.ok) {
      const msg = asString(rec?.message) ?? asString(rec?.error) ?? webT("appError.unbindFailedStatus", { status: res.status });
      emitManage({ ...manageState, busyAction: null, lastUnbindError: msg });
      throw new Error(msg);
    }
    const status = parseCloudAccountStatus(rec?.status);
    if (!status) throw new Error("Malformed unbind response from host.");
    applyCloudAccountStatusUpdate(status);
    emitManage({
      ...manageState,
      busyAction: null,
      lastUnbindError: null,
      deletedNotice: manageState.deletedNotice
        ? { ...manageState.deletedNotice, meshStillBound: status.meshBound === true }
        : null,
    });
    return { unbound: true, status };
  } catch (err) {
    const msg = err instanceof Error ? err.message : webT("appError.unbindFailed");
    emitManage({ ...manageState, busyAction: null, lastUnbindError: msg });
    throw err;
  }
}

export async function deleteCloudAccount(input: {
  readonly confirmPhrase: string;
  readonly confirmEmail?: string | null;
}): Promise<CloudAccountDeleteResult> {
  const { config, fetchImpl, snapshot } = getCloudAccountHttpBridge();
  if (input.confirmPhrase !== DELETE_ACCOUNT_CONFIRM_PHRASE) {
    throw new Error("Type DELETE ACCOUNT to confirm permanent account deletion.");
  }
  if (snapshot.fakeMode !== null) {
    const next: CloudAccountStatusPayload = {
      authenticated: false,
      authGateRequired: true,
      status: "anonymous",
      loginUrl: snapshot.data?.loginUrl ?? "https://auth.trygoat.ai",
      providers: snapshot.data?.providers ?? { google: "enabled", github: "disabled" },
      account: null,
      earlyAccess: null,
      meshBound: false,
      deletionPending: false,
      deletionHold: true,
      activeRunsCount: 0,
      pushDevicesCount: 0,
    };
    applyCloudAccountStatusUpdate(next);
    const steps: DeleteAccountStep[] = [
      { step: "freeze_admissions", status: "ok" },
      { step: "delete_remote_account", status: "ok" },
      { step: "revoke_devices_and_push", status: "ok" },
      { step: "unbind_mesh_account", status: "ok" },
      { step: "clear_local_state", status: "ok" },
      { step: "disconnect_account_uplinks", status: "ok" },
    ];
    emitManage({
      busyAction: null,
      inFlightDeletion: false,
      deletedNotice: { message: null, partialWarnings: [], meshStillBound: false },
      lastDeleteSteps: steps,
      lastDeleteError: null,
      lastUnbindError: null,
    });
    return {
      deleted: true,
      completed: true,
      deletionPending: false,
      steps,
      partialWarnings: [],
      status: next,
    };
  }
  if (!config) throw new Error(webT("appError.localHostDisconnected"));

  stopInFlightPoll();
  emitManage({
    ...manageState,
    busyAction: "delete",
    inFlightDeletion: false,
    lastDeleteError: null,
  });

  try {
    const res = await fetchImpl(`${config.baseUrl}/api/account/delete`, {
      method: "POST",
      cache: "no-store",
      headers: authJsonHeaders(config.token),
      body: JSON.stringify({
        confirm: true,
        confirmPhrase: input.confirmPhrase,
        ...(input.confirmEmail ? { confirmEmail: input.confirmEmail.trim() } : {}),
        disconnectRelay: true,
      }),
    });
    const raw: unknown = await res.json().catch(() => null);
    const rec = asRecord(raw);
    const steps = parseSteps(rec?.steps);
    const partialWarnings = parseSteps(rec?.partialWarnings);
    const parsedStatus = parseCloudAccountStatus(rec?.status);
    const errorCode = asString(rec?.error);
    const message = asString(rec?.message);
    const inFlight = rec?.inFlight === true;

    if (res.ok && rec?.deleted === true) {
      if (parsedStatus) {
        applyCloudAccountStatusUpdate(parsedStatus);
      } else {
        void refreshCloudAccountStatus({ silent: true });
      }
      emitManage({
        busyAction: null,
        inFlightDeletion: false,
        deletedNotice: {
          message,
          partialWarnings,
          meshStillBound: parsedStatus?.meshBound === true,
        },
        lastDeleteSteps: steps,
        lastDeleteError: null,
        lastUnbindError: null,
      });
      return {
        deleted: true,
        completed: rec?.completed === true,
        deletionPending: false,
        message,
        steps,
        partialWarnings,
        status: parsedStatus,
      };
    }

    if (inFlight || res.status === 504 || errorCode === "account_deletion_in_progress") {
      emitManage({
        ...manageState,
        busyAction: null,
        inFlightDeletion: true,
        lastDeleteSteps: steps,
        lastDeleteError: message,
      });
      startInFlightStatusPolling();
      return {
        deleted: false,
        completed: false,
        deletionPending: parsedStatus?.deletionPending === true,
        inFlight: true,
        errorCode,
        message,
        steps,
        partialWarnings,
        status: parsedStatus,
      };
    }

    if (parsedStatus) {
      applyCloudAccountStatusUpdate(parsedStatus);
    }
    const deletionPending = rec?.deletionPending === true || parsedStatus?.deletionPending === true;
    const errText = message ?? errorCode ?? webT("appError.accountDeleteFailed", { status: res.status });
    emitManage({
      ...manageState,
      busyAction: null,
      inFlightDeletion: false,
      lastDeleteSteps: steps,
      lastDeleteError: errText,
    });
    return {
      deleted: false,
      completed: false,
      deletionPending,
      errorCode,
      message: errText,
      steps,
      partialWarnings,
      status: parsedStatus,
    };
  } catch (err) {
    const msg = err instanceof Error ? err.message : webT("appError.accountDeleteUnreachable");
    emitManage({
      ...manageState,
      busyAction: null,
      inFlightDeletion: false,
      lastDeleteError: msg,
    });
    throw err;
  }
}

function subscribeManage(listener: () => void): () => void {
  manageListeners.add(listener);
  return () => {
    manageListeners.delete(listener);
    if (manageListeners.size === 0) {
      stopInFlightPoll();
    }
  };
}

function getManageSnapshot(): CloudAccountManageSnapshot {
  return manageState;
}

const CLOUD_ACCOUNT_MANAGE_STORE: SnapshotSource<CloudAccountManageSnapshot> = { subscribe: subscribeManage, getSnapshot: getManageSnapshot };

/** The part of the account-manage snapshot a component reads (lib/selectedSnapshot.ts). */
export function useCloudAccountManageStore<T>(selector: (snapshot: CloudAccountManageSnapshot) => T): T {
  return useSelectedSnapshot(CLOUD_ACCOUNT_MANAGE_STORE, selector);
}

/** Reset transient account-manage state (invoked on store reset / logout). */
export function resetCloudAccountManageStore(): void {
  stopInFlightPoll();
  emitManage(makeInitialManageSnapshot());
}
