// Client for the host's local speech model endpoints (goat2-host-speech: GET /api/speech/catalog,
// POST /api/speech/models/{download,cancel,remove,select}). The host keeps the files and the selection in its data dir,
// so a downloaded model survives restarts (GOAT 1 keeps them in its state dir and server settings,
// apps/server/src/speech/SpeechModelStore.ts, SpeechManagement.ts @ 916b5ccc1b2).
import { hostAuthToken, hostHttpBase } from "../host/hostHttpBase.ts";

export interface SpeechCatalogModel {
  readonly id: string;
  readonly name: string;
  readonly description: string;
  readonly size: number;
  readonly languages: readonly string[];
  readonly recommended: boolean;
  readonly supportsStreaming: boolean;
  readonly installed: boolean;
  readonly selected: boolean;
}

export interface SpeechModelDownload {
  readonly modelId: string;
  readonly state: "downloading" | "verifying" | "failed";
  readonly downloadedBytes: number;
  readonly totalBytes: number;
  readonly error?: string;
}

export interface SpeechCatalog {
  readonly models: readonly SpeechCatalogModel[];
  readonly selectedModelId: string | null;
  readonly download: SpeechModelDownload | null;
}

export class SpeechModelsError extends Error {
  override readonly name = "SpeechModelsError";
}

const record = (value: unknown): Record<string, unknown> | null =>
  typeof value === "object" && value !== null && !Array.isArray(value) ? (value as Record<string, unknown>) : null;
const finite = (value: unknown) => (typeof value === "number" && Number.isFinite(value) && value >= 0 ? value : null);

function parseModel(raw: unknown): SpeechCatalogModel | null {
  const r = record(raw);
  if (!r || typeof r["id"] !== "string" || typeof r["name"] !== "string" || finite(r["size"]) === null) return null;
  return {
    id: r["id"],
    name: r["name"],
    description: typeof r["description"] === "string" ? r["description"] : "",
    size: finite(r["size"]) ?? 0,
    languages: Array.isArray(r["languages"]) ? r["languages"].filter((l): l is string => typeof l === "string") : [],
    recommended: r["recommended"] === true,
    supportsStreaming: r["supportsStreaming"] === true,
    installed: r["installed"] === true,
    selected: r["selected"] === true,
  };
}

export function parseSpeechDownload(raw: unknown): SpeechModelDownload | null {
  const r = record(raw);
  if (!r || typeof r["modelId"] !== "string") return null;
  const state = r["state"];
  if (state !== "downloading" && state !== "verifying" && state !== "failed") return null;
  return {
    modelId: r["modelId"],
    state,
    downloadedBytes: finite(r["downloadedBytes"]) ?? 0,
    totalBytes: finite(r["totalBytes"]) ?? 0,
    ...(typeof r["error"] === "string" ? { error: r["error"] } : {}),
  };
}

export function parseSpeechCatalog(raw: unknown): SpeechCatalog | null {
  const r = record(raw);
  if (!r || !Array.isArray(r["models"])) return null;
  return {
    models: r["models"].map(parseModel).filter((m): m is SpeechCatalogModel => m !== null),
    selectedModelId: typeof r["selectedModelId"] === "string" ? r["selectedModelId"] : null,
    download: parseSpeechDownload(r["download"]),
  };
}

function request(path: string, init: RequestInit = {}): Promise<Response> {
  const base = hostHttpBase();
  if (!base) return Promise.reject(new SpeechModelsError("No GOAT host connected."));
  const token = hostAuthToken();
  return fetch(base + path, {
    ...init,
    headers: {
      Accept: "application/json",
      ...(init.body ? { "Content-Type": "application/json" } : {}),
      ...(token ? { Authorization: "Bearer " + token } : {}),
    },
  });
}

async function failure(response: Response, fallback: string): Promise<SpeechModelsError> {
  const payload = record(await response.json().catch(() => null));
  return new SpeechModelsError(typeof payload?.["message"] === "string" ? payload["message"] : fallback);
}

export async function fetchSpeechCatalog(fallback: string, signal?: AbortSignal): Promise<SpeechCatalog> {
  const response = await request("/api/speech/catalog", signal ? { signal } : {});
  if (!response.ok) throw await failure(response, fallback);
  const catalog = parseSpeechCatalog(await response.json().catch(() => null));
  if (!catalog) throw new SpeechModelsError(fallback);
  return catalog;
}

export type SpeechModelAction = "download" | "cancel" | "remove" | "select";

export async function changeSpeechModel(action: SpeechModelAction, modelId: string, fallback: string): Promise<void> {
  const response = await request("/api/speech/models/" + action, { method: "POST", body: JSON.stringify({ modelId }) });
  if (!response.ok) throw await failure(response, fallback);
}

/** GOAT 1 VoiceModelDialog.tsx:240: sizes in GB with one decimal. */
export function formatModelSize(bytes: number): string {
  return (bytes / 1_000_000_000).toFixed(1);
}

export function formatMegabytes(bytes: number): string {
  return String(Math.round(bytes / 1_000_000));
}

/** GOAT 1 speechModelBrowser.ts:15-37 without benchmarks: selected, downloaded, recommended, then by name. */
export function sortSpeechModels(models: readonly SpeechCatalogModel[], search: string, installedOnly: boolean): SpeechCatalogModel[] {
  const query = search.trim().toLocaleLowerCase();
  return models
    .filter((model) => (!installedOnly || model.installed) && (!query || (model.name + " " + model.description).toLocaleLowerCase().includes(query)))
    .toSorted((a, b) =>
      Number(b.selected) - Number(a.selected) ||
      Number(b.installed) - Number(a.installed) ||
      Number(b.recommended) - Number(a.recommended) ||
      a.name.localeCompare(b.name));
}
