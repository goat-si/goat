const MAX_IMPORT_ENTRIES = 500;
const MAX_TOTAL_IMPORT_BYTES = 2 * 1024 * 1024;
const ISOLATED_WORLD_NAME = "goat2-localstorage-import";

export interface LocalStorageImportEntry {
  readonly key: string;
  readonly value: string;
}

export interface LocalStorageImportInput {
  readonly expectedOrigin: string;
  readonly entries: ReadonlyArray<LocalStorageImportEntry>;
  readonly clearExisting?: boolean;
}

export interface LocalStorageImportResult {
  readonly imported: number;
  readonly origin: string;
}

export function validateLocalStorageImportInput(input: LocalStorageImportInput): {
  readonly origin: string;
  readonly entries: ReadonlyArray<LocalStorageImportEntry>;
  readonly clearExisting: boolean;
} {
  let parsed: URL;
  try {
    parsed = new URL(input.expectedOrigin);
  } catch {
    throw new Error("localStorage import requires a valid http(s) origin");
  }
  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
    throw new Error(`localStorage import refused non-web origin protocol: ${parsed.protocol}`);
  }
  if (!Array.isArray(input.entries) || input.entries.length > MAX_IMPORT_ENTRIES) {
    throw new Error(`localStorage import supports at most ${MAX_IMPORT_ENTRIES} entries`);
  }
  let totalBytes = 0;
  const validated: LocalStorageImportEntry[] = [];
  for (const item of input.entries) {
    if (typeof item.key !== "string" || typeof item.value !== "string") {
      throw new Error("localStorage import entries must have string keys and values");
    }
    totalBytes += Buffer.byteLength(item.key, "utf8") + Buffer.byteLength(item.value, "utf8");
    if (totalBytes > MAX_TOTAL_IMPORT_BYTES) {
      throw new Error("localStorage import payload exceeds maximum byte budget");
    }
    validated.push({ key: item.key, value: item.value });
  }
  return { origin: parsed.origin, entries: validated, clearExisting: input.clearExisting === true };
}

export function buildIsolatedLocalStorageImportScript(
  expectedOrigin: string,
  entries: ReadonlyArray<LocalStorageImportEntry>,
  clearExisting: boolean,
): string {
  const payloadJson = JSON.stringify({ expectedOrigin, entries, clearExisting });
  return `(() => {
    const payload = ${payloadJson};
    const currentOrigin = typeof location !== "undefined" ? location.origin : "";
    if (currentOrigin !== payload.expectedOrigin) {
      return { ok: false, reason: "origin_mismatch", actualOrigin: currentOrigin };
    }
    if (payload.clearExisting) {
      window.localStorage.clear();
    }
    let imported = 0;
    for (const entry of payload.entries) {
      window.localStorage.setItem(entry.key, entry.value);
      imported += 1;
    }
    return { ok: true, imported, origin: currentOrigin };
  })()`;
}

export interface CdpLocalStorageImportClient {
  send(method: string, params?: Record<string, unknown>): Promise<unknown>;
}

/**
 * Imports `localStorage` key/value entries inside a dedicated Chromium isolated world
 * (`Page.createIsolatedWorld`), verifying exact origin match and keeping imported secrets
 * isolated from main-world page globals.
 */
export async function importLocalStorageInIsolatedWorld(
  client: CdpLocalStorageImportClient,
  input: LocalStorageImportInput,
): Promise<LocalStorageImportResult> {
  const { origin, entries, clearExisting } = validateLocalStorageImportInput(input);
  const frameTree = (await client.send("Page.getFrameTree")) as {
    readonly frameTree?: { readonly frame?: { readonly id?: string } };
  };
  const frameId = frameTree.frameTree?.frame?.id;
  if (typeof frameId !== "string" || frameId.length === 0) {
    throw new Error("localStorage import could not resolve main frame id");
  }
  const world = (await client.send("Page.createIsolatedWorld", {
    frameId,
    worldName: ISOLATED_WORLD_NAME,
    grantUniveralAccess: false,
  })) as { readonly executionContextId?: number };
  const contextId = world.executionContextId;
  if (typeof contextId !== "number") {
    throw new Error("localStorage import failed to create isolated world");
  }
  const expression = buildIsolatedLocalStorageImportScript(origin, entries, clearExisting);
  const evalResult = (await client.send("Runtime.evaluate", {
    expression,
    contextId,
    returnByValue: true,
    awaitPromise: false,
  })) as {
    readonly exceptionDetails?: { readonly text?: string };
    readonly result?: {
      readonly value?: {
        readonly ok?: boolean;
        readonly reason?: string;
        readonly imported?: number;
        readonly origin?: string;
      };
    };
  };
  if (evalResult.exceptionDetails !== undefined) {
    throw new Error(`localStorage import failed: ${evalResult.exceptionDetails.text ?? "script exception"}`);
  }
  const val = evalResult.result?.value;
  if (val?.ok !== true) {
    throw new Error(`localStorage import refused: ${val?.reason ?? "unknown_error"}`);
  }
  return { imported: val.imported ?? 0, origin: val.origin ?? origin };
}
