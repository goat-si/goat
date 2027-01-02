import type { ArtifactRenderShell } from "@goat2/contracts-rs";
import { isAbsolutePath, isNetworkPath } from "@goat2/client/path";
import { authHeaders } from "../host/authHeaders.ts";
import { hostAuthToken, hostHttpBase } from "../host/hostHttpBase.ts";
import { hostedHttp, isHostedWeb } from "../hosted/hostedHttp.ts";
import { readUpdateDiff, type AppUpdateDiff } from "./appUpdateDiff.ts";
import {
  isLevel2Runtime,
  isValidCommitSha,
  type AppOpenRender,
  type AppToolResultPayload,
  type GitHubImportPreview,
  type GoatAppManifest,
  type GoatAppPermissions,
  type InstalledGoatApp,
  type LocalRemixResult,
  type PublishPrepareResult,
} from "./types.ts";

export interface LocalImportPreview {
  readonly path: string;
  readonly manifest: GoatAppManifest;
  readonly bundleId: string;
  readonly bundleBytes?: number | undefined;
  readonly updateDiff?: AppUpdateDiff | undefined;
  /** It is not installed from there. An older host does not say so, and refuses to hear it. */
  readonly isNew?: boolean | undefined;
  /** The host compared it with the installed app. An older one does not say enough for `updateDiff`. */
  readonly isInstalled?: boolean | undefined;
}

export interface AppsHttpTransport {
  readonly base: string;
  readonly token: string | null;
  readonly fetcher: typeof fetch;
}

export type AppsApiResult<T> =
  | { readonly ok: true; readonly value: T }
  | { readonly ok: false; readonly code: string; readonly message: string };

let testTransportOverride: AppsHttpTransport | null = null;

/** Test seam: injects a mock HTTP transport for unit/browser tests; null restores live host HTTP. */
export function setAppsHttpTransportForTest(transport: AppsHttpTransport | null): void {
  testTransportOverride = transport;
}

export function resolveAppsHttpTransport(override?: AppsHttpTransport | null): AppsHttpTransport | null {
  if (override) return override;
  if (testTransportOverride) return testTransportOverride;
  if (isHostedWeb()) {
    const hosted = hostedHttp();
    if (!hosted) return null;
    return { base: hosted.base, token: null, fetcher: hosted.fetch };
  }
  const base = hostHttpBase();
  if (!base) return null;
  return {
    base,
    token: hostAuthToken(),
    fetcher: fetch.bind(globalThis),
  };
}

type RequestOptions = {
  transport?: AppsHttpTransport | null | undefined;
  signal?: AbortSignal | undefined;
  /** The request goes on when its window ends. */
  keepalive?: boolean | undefined;
};
type AppsRpcMethod =
  | "list" | "get" | "update_sha" | "uninstall"
  | "preview_github" | "install_github"
  | "preview_local" | "install_local"
  | "check_updates" | "preview_release" | "install_release" | "update_release"
  | "pin_rail" | "set_permissions" | "set_bridge"
  | "remix_local" | "publish_prepare"
  | "open" | "close" | "finish" | "call_tool" | "tool_result" | "answer_page";

export async function callAppsRpc<T>(
  method: AppsRpcMethod,
  body: Record<string, unknown>,
  pick: (json: Record<string, unknown>) => T | undefined,
  options?: RequestOptions,
): Promise<AppsApiResult<T>> {
  const transport = resolveAppsHttpTransport(options?.transport);
  if (!transport) return { ok: false, code: "host_unavailable", message: "GOAT host HTTP endpoint is unavailable." };
  try {
    const response = await transport.fetcher(`${transport.base}/api/apps/rpc/${method}`, {
      method: "POST",
      headers: authHeaders(transport.token ?? "", true),
      body: JSON.stringify(body),
      credentials: "omit",
      cache: "no-store",
      ...(options?.signal ? { signal: options.signal } : {}),
      ...(options?.keepalive ? { keepalive: true } : {}),
    });
    const json = (await response.json().catch(() => null)) as Record<string, unknown> | null;
    if (!response.ok) {
      const code = typeof json?.code === "string" && json.code.length > 0 ? json.code : `http_${response.status}`;
      const message =
        typeof json?.message === "string" && json.message.length > 0
          ? json.message
          : `Host refused apps/${method} (${response.status}).`;
      return { ok: false, code, message };
    }
    const value = pick(json ?? {});
    return value === undefined
      ? { ok: false, code: "invalid_response", message: `Unexpected host response for apps/${method}.` }
      : { ok: true, value };
  } catch (err) {
    if (err instanceof Error && err.name === "AbortError") {
      return { ok: false, code: "aborted", message: "Request aborted." };
    }
    return {
      ok: false,
      code: "network_error",
      message: err instanceof Error ? err.message : "Failed to reach GOAT host.",
    };
  }
}

/** `https://github.com/<owner>/<repo>`, however it was typed. Null: it is no such address. */
export function githubRepoUrl(repoUrl: string): string | null {
  const trimmed = repoUrl.trim().replace(/\.git$/i, "").replace(/\/+$/, "");
  const match = /^https:\/\/github\.com\/([A-Za-z0-9_.-]+)\/([A-Za-z0-9_.-]+)$/i.exec(trimmed);
  if (!match || !match[1] || !match[2]) return null;
  return `https://github.com/${match[1]}/${match[2]}`;
}

export const invalidRepoUrl = {
  ok: false, code: "invalid_github_url", message: "Enter a valid https://github.com/<owner>/<repo> URL.",
} as const;
const invalidSha = {
  ok: false, code: "invalid_commit_sha", message: "Pin an exact 40-character hexadecimal Git commit SHA (INV-03).",
} as const;

function validateGitHubCoordinates(repoUrl: string, commitSha: string) {
  const address = githubRepoUrl(repoUrl);
  if (!address) return invalidRepoUrl;
  if (!isValidCommitSha(commitSha)) return invalidSha;
  return { ok: true, value: { repoUrl: address, commitSha: commitSha.trim().toLowerCase() } } as const;
}

export function previewDetails(json: Record<string, unknown>) {
  const candidate = (json.preview ?? json) as Record<string, unknown>;
  const manifest = candidate.manifest as GoatAppManifest | undefined;
  if (!manifest || typeof manifest.id !== "string" || !manifest.id.trim() ||
      typeof manifest.name !== "string" || typeof manifest.description !== "string" ||
      (manifest.level !== 1 && manifest.level !== 2) || !manifest.permissions ||
      !manifest.runtime || typeof manifest.runtime !== "object" ||
      (manifest.ui && !Array.isArray(manifest.ui.slots)) ||
      typeof manifest.mcp?.namespace !== "string" || !Array.isArray(manifest.mcp.tools) ||
      !manifest.mcp.tools.every(tool => typeof tool?.name === "string") ||
      (manifest.remixOf && typeof manifest.remixOf.commitSha !== "string")) return undefined;
  const bundleId = candidate.bundleId ?? json.bundleId;
  const bundleBytes = candidate.bundleBytes ?? json.bundleBytes;
  const bundle = typeof bundleId === "string" && bundleId.trim() ? bundleId : undefined;
  if (isLevel2Runtime(manifest.runtime)) {
    const { sidecar } = manifest.runtime;
    if (!bundle || manifest.level !== 2 || typeof sidecar.command !== "string" ||
        !Array.isArray(sidecar.args) || !sidecar.args.every(arg => typeof arg === "string")) return undefined;
  } else if (manifest.level === 2 && !manifest.runtime.remoteMcp) {
    return undefined;
  }
  return {
    candidate,
    details: { manifest, bundleId: bundle, bundleBytes: typeof bundleBytes === "number" ? bundleBytes : undefined, updateDiff: readUpdateDiff(candidate), isInstalled: Boolean(candidate.updateDiff) },
  };
}

export async function previewGitHubApp(
  input: { readonly repoUrl: string; readonly commitSha: string },
  options?: RequestOptions,
): Promise<AppsApiResult<GitHubImportPreview>> {
  const coords = validateGitHubCoordinates(input.repoUrl, input.commitSha);
  if (!coords.ok) return coords;
  return callAppsRpc(
    "preview_github",
    coords.value,
    (json) => {
      const preview = previewDetails(json);
      if (!preview) return undefined;
      const { candidate, details } = preview;
      const repoUrl = candidate.repoUrl ?? coords.value.repoUrl;
      const commitSha = candidate.commitSha ?? coords.value.commitSha;
      if (typeof repoUrl !== "string" || typeof commitSha !== "string") return undefined;
      const resolved = validateGitHubCoordinates(repoUrl, commitSha);
      if (!resolved.ok || resolved.value.repoUrl.toLowerCase() !== coords.value.repoUrl.toLowerCase() ||
          resolved.value.commitSha !== coords.value.commitSha) return undefined;
      const shaVerified = candidate.shaVerified ?? json.shaVerified;
      if (shaVerified !== undefined && shaVerified !== true) return undefined;
      return { ...coords.value, ...details, shaVerified: shaVerified === true };
    },
    options,
  );
}

function isLocalFolder(path: string): boolean {
  return isAbsolutePath(path) && !isNetworkPath(path) && !/^[a-z]:$/i.test(path) && !path.includes("\0");
}

const invalidLocalPath = {
  ok: false, code: "invalid_local_path", message: "Enter an absolute folder path on the GOAT host.",
} as const;

export async function previewLocalApp(
  input: { readonly path: string },
  options?: RequestOptions,
): Promise<AppsApiResult<LocalImportPreview>> {
  const path = input.path.trim();
  if (!isLocalFolder(path)) return invalidLocalPath;
  return callAppsRpc(
    "preview_local",
    { path },
    (json) => {
      const preview = previewDetails(json);
      if (!preview?.details.bundleId) return undefined;
      if (preview.candidate.path !== undefined && preview.candidate.path !== path) return undefined;
      return { ...preview.details, path, bundleId: preview.details.bundleId, ...(preview.candidate.isNew === true && { isNew: true }) };
    },
    options,
  );
}

export function readApp(json: Record<string, unknown>, appId?: string) {
  const app = json.app as InstalledGoatApp | undefined;
  return app?.manifest?.id && (!appId || appId === app.manifest.id) && app.permissions && app.source ? app : undefined;
}

const readRevision = ({ revision }: Record<string, unknown>) => typeof revision === "number" ? revision : undefined;

export function getGoatApp(appId: string, transport?: AppsHttpTransport | null) {
  return callAppsRpc("get", { appId }, json => readApp(json, appId), { transport });
}

/** The apps, the revision of the last change of any app, and whether the host knows the threads of pages. */
export function listGoatApps(transport?: AppsHttpTransport | null, signal?: AbortSignal) {
  return callAppsRpc("list", {}, json =>
    Array.isArray(json.apps) && json.apps.every(app => readApp({ app }))
      ? { apps: json.apps as InstalledGoatApp[], revision: readRevision(json), threads: json.threads === true } : undefined,
    { transport, signal });
}

export async function installGitHubApp(
  input: { readonly repoUrl: string; readonly commitSha: string }, transport?: AppsHttpTransport | null,
): Promise<AppsApiResult<InstalledGoatApp>> {
  const coords = validateGitHubCoordinates(input.repoUrl, input.commitSha);
  if (!coords.ok) return coords;
  return callAppsRpc("install_github", coords.value, json => readApp(json), { transport });
}

export async function installLocalApp(
  input: { readonly path: string; readonly bundleId?: string | undefined; readonly updateDiffId?: string | undefined; readonly isNew?: boolean | undefined },
  transport?: AppsHttpTransport | null,
): Promise<AppsApiResult<InstalledGoatApp>> {
  const path = input.path.trim();
  if (!isLocalFolder(path)) return invalidLocalPath;
  const { bundleId, updateDiffId, isNew } = input;
  if (!bundleId?.trim()) return { ok: false, code: "preview_required", message: "Preview the local app before installing." };
  return requestChange(
    "install_local",
    { path, bundleId, ...(updateDiffId && { updateDiffId }), ...(isNew && { isNew }) },
    (json) => {
      const app = json.app as InstalledGoatApp | undefined;
      return app?.manifest?.id && app.permissions && app.source?.kind === "local_dir" &&
        app.bundleId === bundleId ? app : undefined;
    },
    transport,
  );
}

/** Longer than the host itself waits for GitHub: with the account of this machine 10 seconds for each call of gh, 92 for the address and 120 for the archive. */
const UPDATE_MS = 300_000;

/** Nobody can work in the open pages until a change of their app is over, so a host that hangs must not hold it for good. */
export async function requestChange(method: "update_sha" | "update_release" | "install_local" | "set_permissions", body: Record<string, unknown>,
  pick: (json: Record<string, unknown>) => InstalledGoatApp | undefined, transport?: AppsHttpTransport | null): Promise<AppsApiResult<InstalledGoatApp>> {
  const limit = new AbortController(), timer = setTimeout(() => limit.abort(), UPDATE_MS);
  const res = await callAppsRpc(method, body, pick, { transport, signal: limit.signal });
  clearTimeout(timer);
  return res.ok || !limit.signal.aborted ? res : { ok: false, code: "no_answer", message: "GOAT host did not answer in time. The update may still finish." };
}

export async function updateAppSha(
  input: { readonly appId: string; readonly commitSha: string },
  transport?: AppsHttpTransport | null,
): Promise<AppsApiResult<InstalledGoatApp>> {
  if (!isValidCommitSha(input.commitSha)) return invalidSha;
  const body = { appId: input.appId, commitSha: input.commitSha.trim().toLowerCase() };
  return requestChange("update_sha", body, json => readApp(json, input.appId), transport);
}

export function uninstallGoatApp(appId: string, transport?: AppsHttpTransport | null) {
  return callAppsRpc("uninstall", { appId }, json => ({ appId, revision: readRevision(json) }), { transport });
}

export interface SetAppPermissionsOptions {
  readonly permissions?: Partial<Pick<GoatAppPermissions, "localAgent" | "bots" | "externalAcp" | "network">> | undefined;
  readonly sidecarConsent?: boolean | undefined;
  readonly bundleId?: string | undefined;
}

export async function setAppPermissions(
  appId: string,
  update: SetAppPermissionsOptions,
  transport?: AppsHttpTransport | null,
): Promise<AppsApiResult<InstalledGoatApp>> {
  const body: Record<string, unknown> = { appId };
  if (update.permissions !== undefined) body.permissions = update.permissions;
  if (typeof update.sidecarConsent === "boolean") body.sidecarConsent = update.sidecarConsent;
  if (typeof update.bundleId === "string" && update.bundleId.length > 0) body.bundleId = update.bundleId;
  return requestChange("set_permissions", body, json => readApp(json, appId), transport);
}

export async function remixLocalApp(
  appId: string,
  action: "enable" | "reset" = "enable",
  transport?: AppsHttpTransport | null,
): Promise<AppsApiResult<{ readonly remix: LocalRemixResult; readonly app?: InstalledGoatApp | undefined }>> {
  return callAppsRpc(
    "remix_local",
    { appId, action },
    (json) => {
      if (!json.remix || typeof json.remix !== "object") return undefined;
      return {
        remix: json.remix as LocalRemixResult,
        ...(json.app && typeof json.app === "object" ? { app: json.app as InstalledGoatApp } : {}),
      };
    },
    { transport },
  );
}

export async function publishPrepareApp(
  input: {
    readonly appId: string;
    readonly visibility: "private" | "public";
    readonly repoName?: string | undefined;
    readonly confirmCodeOnly: boolean;
  },
  transport?: AppsHttpTransport | null,
): Promise<AppsApiResult<PublishPrepareResult>> {
  if (!input.confirmCodeOnly) {
    return {
      ok: false,
      code: "code_only_confirmation_required",
      message: "Confirm that only code and manifest files are published (zero user data, INV-02).",
    };
  }
  return callAppsRpc(
    "publish_prepare",
    {
      appId: input.appId,
      visibility: input.visibility,
      ...(input.repoName ? { repoName: input.repoName } : {}),
      confirmCodeOnly: true,
    },
    (json) =>
      json.publish && typeof json.publish === "object" ? (json.publish as PublishPrepareResult) : undefined,
    { transport },
  );
}

/** POST /api/apps/rpc/open — opens an app frame render handle + /api/artifacts/render URL + capabilities. */
export async function openGoatAppRender(
  appId: string,
  shell: ArtifactRenderShell,
  options?: RequestOptions & { readonly place?: { readonly slot: "right_dock" | "tab"; readonly threadId: string | null } | undefined },
): Promise<AppsApiResult<AppOpenRender>> {
  const { slot, threadId } = options?.place ?? {};
  return callAppsRpc(
    "open",
    { appId, shell, ...(slot && { slot }), ...(threadId && { threadId }) },
    (json) => {
      const candidate = (json.render ?? json.artifactRender ?? json) as Record<string, unknown>;
      if (typeof candidate.renderUrl !== "string" || typeof candidate.frameGeneration !== "number") {
        return undefined;
      }
      const rawCaps =
        candidate.capabilities && typeof candidate.capabilities === "object"
          ? (candidate.capabilities as Record<string, unknown>)
          : {};
      const composerChip = typeof candidate.composerChip === "boolean" ? candidate.composerChip : rawCaps.composerChip === true;
      const tools = typeof candidate.tools === "boolean" ? candidate.tools : rawCaps.tools === true;
      return {
        renderUrl: candidate.renderUrl,
        expiresAt: typeof candidate.expiresAt === "number" ? candidate.expiresAt : 0,
        artifactId: typeof candidate.artifactId === "string" ? candidate.artifactId : appId,
        version: typeof candidate.version === "number" ? candidate.version : 1,
        versionId: typeof candidate.versionId === "string" ? candidate.versionId : "live",
        contentSha256: typeof candidate.contentSha256 === "string" ? candidate.contentSha256 : "",
        frameGeneration: candidate.frameGeneration,
        app: readApp(candidate, appId),
        ...(typeof candidate.bridgeHandle === "string" ? { bridgeHandle: candidate.bridgeHandle } : {}),
        capabilities: {
          storage: rawCaps.storage === true,
          ...(rawCaps.ai === true ? { ai: true } : {}),
          composerChip,
          tools,
        },
        composerChip,
        tools,
      };
    },
    options,
  );
}

/** POST /api/apps/rpc/close — closes an opened app frame generation on unmount. */
export async function closeGoatAppRender(
  appId: string,
  frameGeneration: number,
  transport?: AppsHttpTransport | null,
): Promise<AppsApiResult<{ readonly appId: string }>> {
  return callAppsRpc("close", { appId, frameGeneration }, () => ({ appId }), { transport, keepalive: true });
}

/**
 * Says that a page only finishes what it stores, so that it gets no more calls, or that it goes on after all. False: the host
 * has no such page any more. Null: it did not answer, and may not know it. An older host does not know this call and needs none.
 */
export async function finishGoatAppRender(appId: string, frameGeneration: number, finishing: boolean, transport?: AppsHttpTransport | null): Promise<boolean | null> {
  const answer = await callAppsRpc("finish", { appId, frameGeneration, finishing }, (json) => json.isThere !== false, { transport });
  if (answer.ok) return answer.value;
  return answer.code === "unknown_op" ? true : null;
}

/**
 * Takes a request of an agent for this window, or says why its page stays open. The host counts only the first answer to
 * each request, and `false` says that another window was faster.
 */
export async function answerPageRequest(request: string, refused?: "unsaved_input" | "outdated_page" | "not_stored"): Promise<boolean> {
  const answer = await callAppsRpc("answer_page", { request, ...(refused && { refused }) }, (json) => json.taken === true);
  return answer.ok && answer.value;
}

/** POST /api/apps/rpc/tool_result — submits a Level 1 iframe `goat.tool.result` back to the host. */
export async function submitAppToolResult(
  payload: AppToolResultPayload,
  transport?: AppsHttpTransport | null,
): Promise<AppsApiResult<{ readonly callId: string }>> {
  return callAppsRpc(
    "tool_result",
    {
      callId: payload.callId,
      ok: payload.ok,
      ...(payload.value !== undefined ? { value: payload.value } : {}),
      ...(payload.code !== undefined ? { code: payload.code } : {}),
      ...(payload.message !== undefined ? { message: payload.message } : {}),
    },
    () => ({ callId: payload.callId }),
    { transport },
  );
}
