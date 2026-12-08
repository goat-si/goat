import { vi } from "@effect/vitest";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as ConfigProvider from "effect/ConfigProvider";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as ChildProcessSpawner from "effect/process/ChildProcessSpawner";
import { HttpClient, HttpClientError, HttpClientRequest, HttpClientResponse } from "effect/http";
import * as SourceControlRateLimit from "@goat/source-control-core/server/SourceControlRateLimit";
import type * as SourceControlHost from "@goat/source-control-core/server/SourceControlHost";
import * as TestSourceControlHost from "@goat/source-control-testing/TestSourceControlHost";
import type { ServerSettings } from "@goat/contracts";
import {
  HostRequestContext,
  type RequestCredential,
} from "../../../source-control-core/src/server/HostRequestContext.ts";
import * as BitbucketApi from "./BitbucketApi.ts";

type HostGit = SourceControlHost.SourceControlHost["Service"]["git"];

export type AdmittedBitbucketCredential = RequestCredential & { readonly account?: string | null };

const DEFAULT_ENV = {
  GOAT_BITBUCKET_API_BASE_URL: "https://api.test.local/2.0",
  GOAT_BITBUCKET_EMAIL: "user@example.com",
  GOAT_BITBUCKET_API_TOKEN: "token",
};

/**
 * GOAT 2 (forge helper adaptation, scripts/v1-lift.d/forge_helper.txt): BitbucketApi sends only the credential the helper
 * admitted for the request fiber, to the configured API origin; it never reads GOAT_BITBUCKET_* tokens or saved
 * settings. Tests written for GOAT 1 name their account through those variables; this is the credential the helper
 * admits for it.
 */
export function admittedFromEnv(env: Record<string, string>): AdmittedBitbucketCredential | undefined {
  const base = URL.parse(env["GOAT_BITBUCKET_API_BASE_URL"] ?? "https://api.bitbucket.org/2.0");
  if (!base) return undefined;
  const accessToken = env["GOAT_BITBUCKET_ACCESS_TOKEN"];
  if (accessToken) return { provider: "bitbucket", origin: base.origin, value: accessToken, field: "accessToken" };
  const apiToken = env["GOAT_BITBUCKET_API_TOKEN"];
  const email = env["GOAT_BITBUCKET_EMAIL"];
  if (apiToken && email) {
    return { provider: "bitbucket", origin: base.origin, value: apiToken, field: "apiToken", account: email };
  }
  return undefined;
}

/**
 * The helper's settings port (apps/forge-helper/src/host/settings.ts makeSettings) drops saved Bitbucket secrets and
 * answers a secret read with the admitted value only.
 */
export const admittedSettings =
  (credential: AdmittedBitbucketCredential | undefined) =>
  (settings: ServerSettings, kind: string): Effect.Effect<ServerSettings> => {
    if (kind !== "bitbucket") return Effect.succeed(settings);
    const fields: Record<string, unknown> = {
      ...(settings.sourceControlHosts as Record<string, Record<string, unknown> | undefined>)["bitbucket"],
      accessToken: "",
      apiToken: "",
    };
    if (credential) fields[credential.field ?? "accessToken"] = credential.value;
    return Effect.succeed({
      ...settings,
      sourceControlHosts: { ...settings.sourceControlHosts, bitbucket: fields },
    } as ServerSettings);
  };

/** Binds the admitted credential to every test fiber that provides the layer. */
export const admittedLayer = (credential: AdmittedBitbucketCredential | undefined) =>
  Layer.succeed(HostRequestContext, credential ? { credential } : {});

const gitOutput = (stdout: string) => ({
  exitCode: ChildProcessSpawner.ExitCode(0),
  stdout,
  stderr: "",
  stdoutTruncated: false,
  stderrTruncated: false,
});

export function makeLayer(input: {
  readonly response: (request: HttpClientRequest.HttpClientRequest) => Response;
  /** Holds the answer until it resolves, in place of answering at once. */
  readonly answer?: (response: Response) => Effect.Effect<Response>;
  readonly requestFailure?: (
    request: HttpClientRequest.HttpClientRequest,
  ) => HttpClientError.HttpClientError;
  readonly stall?: boolean;
  readonly git?: Partial<HostGit>;
  readonly env?: Record<string, string>;
  readonly remoteUrl?: string;
  /** The admitted credential; defaults to the account env names (admittedFromEnv), null for none. */
  readonly credential?: AdmittedBitbucketCredential | null;
}) {
  const env = input.env ?? DEFAULT_ENV;
  const credential =
    input.credential === null ? undefined : (input.credential ?? admittedFromEnv(env));
  const execute = vi.fn((request: HttpClientRequest.HttpClientRequest) =>
    input.stall
      ? Effect.never
      : input.requestFailure
        ? Effect.fail(input.requestFailure(request))
        : (input.answer ?? Effect.succeed)(input.response(request)).pipe(
            Effect.map((response) => HttpClientResponse.fromWeb(request, response)),
          ),
  );
  const gitMock = {
    execute: vi.fn<HostGit["execute"]>(() =>
      Effect.succeed(gitOutput("git@bitbucket.org:goat-si/goat.git\n")),
    ),
    readConfigValue: vi.fn<HostGit["readConfigValue"]>(() =>
      Effect.succeed<string | null>("git@bitbucket.org:goat-si/goat.git"),
    ),
    resolvePrimaryRemoteName: vi.fn<HostGit["resolvePrimaryRemoteName"]>(() =>
      Effect.succeed("origin"),
    ),
    ensureRemote: vi.fn<HostGit["ensureRemote"]>(() => Effect.succeed("octocat")),
    fetchRemoteBranch: vi.fn<HostGit["fetchRemoteBranch"]>(() => Effect.void),
    fetchRemoteTrackingBranch: vi.fn<HostGit["fetchRemoteTrackingBranch"]>(() => Effect.void),
    setBranchUpstream: vi.fn<HostGit["setBranchUpstream"]>(() => Effect.void),
    switchRef: vi.fn<HostGit["switchRef"]>((request) =>
      Effect.succeed({ refName: request.refName }),
    ),
    listLocalBranchNames: vi.fn<HostGit["listLocalBranchNames"]>(() => Effect.succeed([])),
  };
  const git = {
    ...gitMock,
    ...input.git,
  } satisfies Partial<HostGit>;

  const listRemotes = vi.fn(() =>
    Effect.succeed({
      remotes: [
        {
          name: "origin",
          url: input.remoteUrl ?? "git@bitbucket.org:goat-si/goat.git",
          pushUrl: Option.none(),
          isPrimary: true,
        },
      ],
      freshness: {
        source: "live-local" as const,
        observedAt: DateTime.makeUnsafe("1970-01-01T00:00:00.000Z"),
        expiresAt: Option.none(),
      },
    }),
  );
  // The outer effect resolves the repository; the inner one lists its remotes.
  const resolve = vi.fn((_cwd: string) => Effect.succeed(Effect.suspend(listRemotes)));

  // GOAT 2 (forge helper adaptation): BitbucketApi.request sends through its own fetch with manual redirects, captured
  // when the service is made. The test routes that fetch through the same execute mock, and restores it at once.
  const routedFetch = (async (url: string | URL | Request, init?: RequestInit) => {
    const headers = Object.fromEntries(new Headers(init?.headers).entries());
    const method = (init?.method ?? "GET") as "GET" | "POST" | "PUT" | "DELETE";
    const base = HttpClientRequest.make(method)(String(url)).pipe(HttpClientRequest.setHeaders(headers));
    const request =
      typeof init?.body === "string" ? base.pipe(HttpClientRequest.bodyText(init.body)) : base;
    const response = await Effect.runPromise(execute(request));
    return Option.getOrThrow(HttpClientResponse.toWeb(response));
  }) as typeof globalThis.fetch;
  const serviceLayer = Layer.effect(
    BitbucketApi.BitbucketApi,
    Effect.acquireUseRelease(
      Effect.sync(() => {
        const original = globalThis.fetch;
        globalThis.fetch = routedFetch;
        return original;
      }),
      () => BitbucketApi.make,
      (original) => Effect.sync(() => void (globalThis.fetch = original)),
    ),
  );
  const layer = serviceLayer.pipe(
    Layer.provide(SourceControlRateLimit.layer),
    Layer.provide(
      Layer.succeed(
        HttpClient.HttpClient,
        HttpClient.make((request) => execute(request)),
      ),
    ),
    Layer.provide(
      ConfigProvider.layer(
        ConfigProvider.fromEnv({
          env,
        }),
      ),
    ),
    Layer.provideMerge(
      TestSourceControlHost.layer({
        git: { ...git, remotes: resolve },
        resolveSettings: admittedSettings(credential),
      }),
    ),
    Layer.provideMerge(NodeServices.layer),
    Layer.merge(admittedLayer(credential)),
  );

  return { execute, git: gitMock, resolve, listRemotes, layer };
}
