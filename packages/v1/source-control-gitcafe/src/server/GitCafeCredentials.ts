import { HostRequestContext, normalizeDestination } from "../../../source-control-core/src/server/HostRequestContext.ts";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Redacted from "effect/Redacted";
import * as Schema from "effect/Schema";



export interface GitCafeCredential {
  readonly host: string;
  readonly token: Redacted.Redacted<string>;
  readonly source: "settings" | "env" | "cafe";
}

export class GitCafeCliMissingError extends Schema.TaggedError<GitCafeCliMissingError>()(
  "GitCafeCliMissingError",
  { host: Schema.String },
) {
  override get message(): string {
    return `No GitCafe credential for ${this.host}: set CAFE_TOKEN, or install the GitCafe CLI and run \`cafe auth login\`.`;
  }
}

export class GitCafeNotSignedInError extends Schema.TaggedError<GitCafeNotSignedInError>()(
  "GitCafeNotSignedInError",
  { host: Schema.String },
) {
  override get message(): string {
    return `No GitCafe credential for ${this.host}: run \`cafe auth login --host https://${this.host}/api\`.`;
  }
}

export class GitCafeCliFailedError extends Schema.TaggedError<GitCafeCliFailedError>()(
  "GitCafeCliFailedError",
  { host: Schema.String, cause: Schema.Defect() },
) {
  override get message(): string {
    return `The GitCafe CLI could not hand over a credential for ${this.host}. Check \`cafe auth status\` on the server.`;
  }
}

export class GitCafeCliTimeoutError extends Schema.TaggedError<GitCafeCliTimeoutError>()(
  "GitCafeCliTimeoutError",
  { host: Schema.String, timeoutMs: Schema.Number, cause: Schema.Defect() },
) {
  override get message(): string {
    return `The GitCafe CLI did not hand over a credential for ${this.host} within ${this.timeoutMs / 1000} seconds. The server may be overloaded; try again.`;
  }
}

export type GitCafeCredentialUnavailableError =
  | GitCafeCliMissingError
  | GitCafeNotSignedInError
  | GitCafeCliFailedError
  | GitCafeCliTimeoutError;

export class GitCafeCredentials extends Context.Service<
  GitCafeCredentials,
  {
    readonly get: (
      host: string,
    ) => Effect.Effect<GitCafeCredential, GitCafeCredentialUnavailableError>;
    readonly invalidate: (host: string) => Effect.Effect<void>;
    readonly cliEnv: (
      host: string,
    ) => Effect.Effect<Readonly<Record<string, string>>, GitCafeCredentialUnavailableError>;
  }
>()("@goat/source-control-gitcafe/server/GitCafeCredentials") {}

const normalizeHost = (host: string) => host.trim().toLowerCase();
const DEFAULT_HOST = "git.cafe";

/** Restrict CAFE_TOKEN to CAFE_HOST (default git.cafe), including for staging remotes. */
export function environmentToken(
  host: string,
  env: Readonly<Record<string, string | undefined>>,
): string | null {
  const configured = env.CAFE_HOST?.trim();
  const configuredHost = configured
    ? URL.parse(configured.includes("://") ? configured : `https://${configured}`)?.host
    : DEFAULT_HOST;
  if (configuredHost?.toLowerCase() !== normalizeHost(host)) return null;
  return env.CAFE_TOKEN?.trim() || null;
}

// GOAT 2: the admitted fiber is the only credential source. No provider-local cache,
// environment, or CLI account is allowed to replace its snapshot.
export const make = Effect.gen(function* () {
  const current = (host: string) => Effect.withFiber((fiber) => {
    const credential = Context.getOrUndefined(fiber.context, HostRequestContext)?.credential;
    const requested = normalizeDestination(host);
    if (!credential || credential.provider !== "gitcafe" || !credential.origin.startsWith("https://") || !requested ||
        requested !== normalizeDestination(credential.origin) || !credential.value.trim()) {
      return Effect.fail(new GitCafeNotSignedInError({ host: normalizeHost(host) }));
    }
    return Effect.succeed({ host: requested, token: Redacted.make(credential.value), source: "settings" as const });
  });
  return GitCafeCredentials.of({
    get: current,
    invalidate: () => Effect.void,
    cliEnv: (host) => current(host).pipe(Effect.map((credential) => ({ CAFE_TOKEN: Redacted.value(credential.token) }))),
  });
});

export const layer = Layer.effect(GitCafeCredentials, make);
