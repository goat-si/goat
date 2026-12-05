import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import type { ServerSettings } from "../../../web/src/v1/packages/contracts/src/settings.ts";

// Adapted from v1 apps/server/src/sourceControl/sourceControlHostSecrets.ts:1-135 at 25cd07b7.
// Values come exclusively from the admitted snapshot, never from settings or the environment.
export interface RequestCredential {
  readonly provider: string;
  readonly origin: string;
  readonly value: string;
  /** Bitbucket has two scalar slots; omitted means accessToken. */
  readonly field?: "accessToken" | "apiToken";
}
export interface RequestContext { readonly credential?: RequestCredential; readonly noWriteReplay?: boolean }
export class HostRequestContext extends Context.Service<HostRequestContext, RequestContext>()("goat2/forge/HostRequestContext") {}
export interface SettingsProvider {
  readonly get: () => Promise<ServerSettings> | ServerSettings;
  /** Explicitly configured scalar-token destinations, e.g. a Bitbucket API base host. */
  readonly trustedHosts?: (kind: string) => readonly string[];
}

// Same tag and shape as the v1 ServerSettingsError, without a cause or value in diagnostics.
export class HostSettingsError extends Schema.TaggedError<HostSettingsError>()("ServerSettingsError", {
  settingsPath: Schema.String, operation: Schema.Literals(["read-file", "read-secret", "normalize"]), reason: Schema.optional(Schema.String),
}) {}
const failure = () => new HostSettingsError({ settingsPath: "", operation: "read-secret", reason: "Could not resolve source control credential." });

export function normalizeDestination(value: string): string | null {
  try {
    const url = new URL(value.includes("://") ? value : `https://${value}`);
    if ((url.protocol !== "http:" && url.protocol !== "https:") || url.username || url.password || url.pathname !== "/" || url.search || url.hash) return null;
    return url.host.toLowerCase();
  } catch { return null; }
}
const secretFields: Readonly<Record<string, readonly string[]>> = {
  github: ["tokens"], bitbucket: ["accessToken", "apiToken"], gitcafe: ["token"],
};
function removeSecrets(settings: ServerSettings): ServerSettings {
  const hosts: Record<string, Record<string, unknown>> = {};
  for (const [kind, fields] of Object.entries(settings.sourceControlHosts)) {
    const clean = { ...fields };
    for (const key of secretFields[kind] ?? []) {
      if (key in clean) clean[key] = key === "tokens" ? {} : "";
    }
    hosts[kind] = clean;
  }
  return { ...settings, sourceControlHosts: hosts } as ServerSettings;
}

export function makeSettings(provider: SettingsProvider) {
  const get = Effect.tryPromise({ try: async () => removeSecrets(await provider.get()), catch: failure });
  const getWithSecrets = (kind: string, host?: string) => Effect.gen(function* () {
    const settings = yield* get;
    const context = yield* Effect.withFiber((fiber) => {
      const current = Context.getOrUndefined(fiber.context, HostRequestContext);
      return current === undefined ? Effect.fail(failure()) : Effect.succeed(current);
    });
    const credential = context.credential;
    if (!credential) return settings;
    const requested = host === undefined ? null : normalizeDestination(host);
    const admitted = normalizeDestination(credential.origin);
    if (credential.provider !== kind || !requested || !admitted || requested !== admitted || !credential.value.trim()) return yield* Effect.fail(failure());
    if (kind === "bitbucket" || kind === "gitcafe") {
      const builtIn = kind === "bitbucket" ? ["bitbucket.org", "api.bitbucket.org"] : ["git.cafe"];
      const trusted = [...builtIn, ...(provider.trustedHosts?.(kind) ?? [])].map(normalizeDestination);
      if (!trusted.includes(requested)) return yield* Effect.fail(failure());
    }
    const fields = { ...(settings.sourceControlHosts[kind] ?? {}) } as Record<string, unknown>;
    if (kind === "github") fields.tokens = { [requested]: credential.value };
    else if (kind === "bitbucket") fields[credential.field ?? "accessToken"] = credential.value;
    else if (kind === "gitcafe") fields.token = credential.value;
    // Providers without a settings secret consume the snapshot through their own bound adapter.
    return { ...settings, sourceControlHosts: { ...settings.sourceControlHosts, [kind]: fields } } as ServerSettings;
  });
  return { get, getWithSecrets };
}
