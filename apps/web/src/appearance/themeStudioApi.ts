// The host's Theme Studio routes (host_status.themeStudio): background images, and theme conversion and search. The host
// converts only. A result is saved like any other custom theme.
import type { EnvironmentThemeRecord } from "@goat2/contracts-rs";
import { hostAuthToken, hostHttpBase } from "../host/hostHttpBase.ts";
import { hostedHttp } from "../hosted/hostedHttp.ts";
import type { ThemeExtraValue } from "./themeExtras.ts";

const ROOT = "/api/appearance/themes";
export const BACKGROUND_MAX_BYTES = 16 * 1024 * 1024;
export const BACKGROUND_TYPES: readonly string[] = ["image/jpeg", "image/png", "image/webp"];

export class ThemeStudioApiError extends Error {
  readonly code: string;
  readonly status: number;
  constructor(code: string, message: string, status: number) {
    super(message);
    this.name = "ThemeStudioApiError";
    this.code = code;
    this.status = status;
  }
}

async function call<T>(path: string, init: RequestInit = {}): Promise<T> {
  const hosted = hostedHttp();
  const base = hosted?.base ?? hostHttpBase();
  const token = hosted ? null : hostAuthToken();
  const headers = new Headers(init.headers);
  headers.set("Accept", "application/json");
  if (token) headers.set("Authorization", `Bearer ${token}`);
  const response = await (hosted?.fetch ?? fetch)(base + ROOT + path, { ...init, headers });
  const body = (await response.json().catch(() => null)) as { error?: { code?: string; message?: string } } | null;
  if (!response.ok || body === null) {
    throw new ThemeStudioApiError(body?.error?.code ?? "request_failed", body?.error?.message ?? `HTTP ${response.status}`, response.status);
  }
  return body as T;
}

const json = (body: unknown): RequestInit => ({
  method: "POST",
  headers: { "Content-Type": "application/json" },
  body: JSON.stringify(body),
});

export async function putThemeBackground(themeId: string, image: Blob): Promise<ThemeExtraValue> {
  const answer = await call<{ backgroundImage: ThemeExtraValue }>(`/${encodeURIComponent(themeId)}/background`, {
    method: "PUT",
    headers: { "Content-Type": image.type },
    body: image,
  });
  return answer.backgroundImage;
}

export async function deleteThemeBackground(themeId: string): Promise<void> {
  try {
    await call(`/${encodeURIComponent(themeId)}/background`, { method: "DELETE" });
  } catch (error) {
    // Nothing there to remove is what the person asked for.
    if (!(error instanceof ThemeStudioApiError && error.status === 404)) throw error;
  }
}

export async function convertVsCodeTheme(source: string, name?: string): Promise<EnvironmentThemeRecord> {
  return (await call<{ theme: EnvironmentThemeRecord }>("/import/vscode", json({ json: source, ...(name ? { name } : {}) }))).theme;
}
