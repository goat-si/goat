import type { SDKModel, SDKUser } from "@cursor/sdk";
import type { ServerProviderModel, ProviderOptionDescriptor } from "@goat2/contracts-rs";

import { cursorVerificationUrl } from "./backend.ts";

export class CursorCatalogError extends Error {
  readonly authenticationFailure: boolean;
  readonly status: number | undefined;
  readonly code: string | undefined;

  constructor(options: { authenticationFailure: boolean; status?: number; code?: string }) {
    super(
      options.authenticationFailure
        ? "Cursor SDK authentication failed."
        : "Cursor SDK catalog request failed.",
    );
    this.name = "CursorCatalogError";
    this.authenticationFailure = options.authenticationFailure;
    this.status = options.status;
    this.code = options.code;
  }

  get planRequired(): boolean {
    return this.code === "plan_required";
  }

  get accountBlocked(): boolean {
    return this.status === 403 && !this.planRequired;
  }
}

function parseErrorCode(body: unknown): string | undefined {
  if (typeof body !== "object" || body === null) return undefined;
  const nested = Reflect.get(body, "error");
  if (typeof nested === "object" && nested !== null) {
    const code = Reflect.get(nested, "code");
    if (typeof code === "string") return code;
  }
  const code = Reflect.get(body, "code");
  return typeof code === "string" ? code : undefined;
}

// v1 status.ts:88-188: surface the SDK's parameters as GOAT model options.
export function cursorCatalog(models: ReadonlyArray<SDKModel>): ServerProviderModel[] {
  const seen = new Set<string>();
  return models.flatMap(model => {
    const slug = model.id.trim(), name = model.displayName.trim();
    if (!slug || !name || seen.has(slug)) return [];
    seen.add(slug);
    const ids = new Set<string>();
    const parameters = [...(model.parameters ?? [])].sort((a, b) => priority(a.id) - priority(b.id));
    const optionDescriptors: ProviderOptionDescriptor[] = [];
    for (const parameter of parameters) {
      const native = parameter.id.trim();
      const id = ({ context: "contextWindow", fast: "fastMode" } as Record<string, string>)[native] ?? native;
      if (!id || ids.has(id)) continue;
      const values = parameter.values.flatMap(v => v.value.trim() ? [{ id: v.value.trim(), label: v.displayName?.trim() || v.value.trim() }] : []);
      if (!values.length) continue;
      ids.add(id);
      const label = parameter.displayName?.trim() || id.split(/[\s_-]+/).map(w => w.charAt(0).toUpperCase() + w.slice(1).toLowerCase()).join(" ");
      const current = model.variants?.find(v => v.isDefault)?.params.find(p => p.id === native)?.value;
      const normalized = new Set(values.map(v => v.id.toLowerCase()));
      if (values.length === 2 && normalized.has("true") && normalized.has("false")) {
        optionDescriptors.push({ type: "boolean", id, label, ...(current === "true" || current === "false" ? { currentValue: current === "true" } : {}) });
      } else {
        optionDescriptors.push({ type: "select", id, label, options: values.map(v => ({ ...v, ...(v.id === current ? { isDefault: true } : {}) })) });
      }
    }
    const aliases = model.aliases?.map(a => a.trim()).filter(Boolean) ?? [];
    return [{ slug, name, ...(aliases.length ? { aliases } : {}), isCustom: false, capabilities: { optionDescriptors } }];
  });
}

// v1 CursorSdkCatalog.ts:111-212: read public catalog routes directly, without SDK key exchange.
export async function fetchCursorCatalog(
  key: string,
  backendUrl: string | undefined = process.env.CURSOR_BACKEND_URL,
): Promise<{ user: Partial<SDKUser> | undefined; models: ServerProviderModel[] }> {
  let base: string;
  try {
    base = cursorVerificationUrl(backendUrl);
  } catch {
    throw new CursorCatalogError({ authenticationFailure: false });
  }
  const get = async (path: string) => {
    let response: Response;
    try {
      response = await fetch(`${base}${path}`, {
        method: "GET",
        headers: { Authorization: `Bearer ${key}` },
        signal: AbortSignal.timeout(30_000),
        redirect: "error",
      });
    } catch {
      throw new CursorCatalogError({ authenticationFailure: false });
    }
    if (!response.ok) {
      let code: string | undefined;
      try {
        code = parseErrorCode(await response.json());
      } catch {
        code = undefined;
      }
      throw new CursorCatalogError({
        authenticationFailure: response.status === 401,
        status: response.status,
        ...(code === undefined ? {} : { code }),
      });
    }
    const length = Number(response.headers.get("content-length") ?? 0);
    if (length > 4 * 1024 * 1024) throw new CursorCatalogError({ authenticationFailure: false });
    const body = await response.text();
    if (Buffer.byteLength(body) > 4 * 1024 * 1024) throw new CursorCatalogError({ authenticationFailure: false });
    try {
      return JSON.parse(body) as unknown;
    } catch {
      throw new CursorCatalogError({ authenticationFailure: false });
    }
  };

  // Enterprise teams can block /v1/me (403) while /v1/models still works (v1 CursorSdkCatalog.ts:196-202).
  const userPromise = get("/v1/me").catch((error: unknown) => {
    if (error instanceof CursorCatalogError && error.accountBlocked) return undefined;
    throw error;
  });
  const [user, models] = await Promise.all([userPromise, get("/v1/models")]);
  if (
    (user !== undefined && (typeof user !== "object" || user === null)) ||
    typeof models !== "object" ||
    models === null ||
    !("items" in models) ||
    !Array.isArray(models.items)
  ) {
    throw new CursorCatalogError({ authenticationFailure: false });
  }
  return {
    user: user as Partial<SDKUser> | undefined,
    models: cursorCatalog(models.items as Parameters<typeof cursorCatalog>[0]),
  };
}

function priority(id: string): number {
  switch (id) { case "effort": case "reasoning": return 0; case "context": return 1; case "fast": return 2; case "thinking": return 3; default: return 4; }
}
