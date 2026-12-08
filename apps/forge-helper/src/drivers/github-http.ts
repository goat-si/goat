import * as NodeHttpClient from "@effect/platform-node/NodeHttpClient";
import * as SourceControlHost from "@goat/source-control-core/server/SourceControlHost";
import * as HostProcess from "@goat/shared/HostProcess";
import * as Effect from "effect/Effect";
import * as Context from "effect/Context";
import * as Layer from "effect/Layer";
import * as Stream from "effect/Stream";
import { HttpClient, HttpClientError, HttpClientRequest } from "effect/http";

import { GH_PROCESS_CONCURRENCY } from "../../../../packages/v1/source-control-github/src/server/GitHubCredentials.ts";
import { HostRequestContext } from "../host/settings.ts";

// Adapted from v1 source-control-github/src/server/GitHubHttpClient.ts @ 25cd07b7ba5;
// mutation-scoped calls refuse every redirect so no write body is replayed.

// Match the helper's shared transport: never dispatch outside the initial origin and
// replay bodies only when the redirect preserves the method and the body is replayable.
const safeRequest = HttpClientRequest.get("http://invalid.local/");
const refused = () => new HttpClientError.HttpClientError({ reason: new HttpClientError.TransportError({ request: safeRequest, description: "Forge HTTP request refused or failed." }) });
const replayable = (request: HttpClientRequest.HttpClientRequest) => request.body._tag === "Empty" || request.body._tag === "Uint8Array" ||
  (request.body._tag === "Raw" && (typeof request.body.body === "string" || request.body.body instanceof Uint8Array || request.body.body instanceof ArrayBuffer));

/** Per-fiber capture for the status probe; no other response metadata leaves the transport. */
export const GitHubScopeCapture = Context.Reference<{ readonly url: string; readonly capture: (scopes: string | null) => void } | null>(
  "@goat2/forge-helper/GitHubScopeCapture", { defaultValue: () => null },
);

function captureScopes(client: HttpClient.HttpClient): HttpClient.HttpClient {
  return HttpClient.make((request, url) => Effect.withFiber((fiber) => {
    const capture = Context.get(fiber.context, GitHubScopeCapture);
    return client.execute(request).pipe(Effect.map((response) => {
      if (capture && request.method === "GET" && url.href === capture.url && response.status >= 200 && response.status < 300) {
        const scope = response.headers["x-oauth-scopes"];
        capture.capture(scope !== undefined && scope.length <= 4096 ? scope : null);
      }
      return response;
    }));
  }));
}

export const noReplayGitHubHttpLayer = Layer.effect(
  HttpClient.HttpClient,
  Effect.gen(function* () {
    const fallback = yield* HttpClient.HttpClient;
    const host = yield* SourceControlHost.SourceControlHost;
    const cwd = yield* HostProcess.WorkingDirectory;
    const socketPath = yield* host.process
      .run({
        operation: "GitHubHttpClient.config",
        command: "gh",
        args: ["config", "get", "http_unix_socket"],
        cwd,
        env: { GH_DEBUG: "", GH_PROMPT_DISABLED: "1" },
        timeoutMs: 10_000,
        concurrency: GH_PROCESS_CONCURRENCY,
      })
      .pipe(
        Effect.map((output) => output.stdout.trim()),
        Effect.orElseSucceed(() => ""),
      );
    if (socketPath === "") return captureScopes(fallback);

    const agent = yield* NodeHttpClient.makeAgent({ socketPath, keepAlive: false });
    const client = yield* NodeHttpClient.makeNodeHttp.pipe(
      Effect.provideService(NodeHttpClient.HttpAgent, agent),
    );
    return captureScopes(HttpClient.make((initialRequest, initialUrl) =>
      Effect.withFiber((fiber) => Effect.gen(function* () {
        const noWriteReplay = Context.getOrUndefined(fiber.context, HostRequestContext)?.noWriteReplay === true;
        if (!/^https?:$/.test(initialUrl.protocol) || initialUrl.username || initialUrl.password) return yield* refused();
        let request = initialRequest;
        let originalUrl = initialUrl;
        for (let redirects = 0; ; redirects++) {
          const url = new URL(originalUrl);
          // gh sends plain HTTP over the socket while preserving the API authority.
          url.protocol = "http:";
          const response = yield* client.execute(
            request.pipe(
              HttpClientRequest.setUrl(url),
              HttpClientRequest.setHeader("host", originalUrl.host),
            ),
          );
          const location = response.headers.location;
          if (![301, 302, 303, 307, 308].includes(response.status)) {
            return response;
          }
          if (noWriteReplay) {
            yield* Effect.scoped(Effect.asVoid(Stream.toPull(response.stream)));
            return yield* refused();
          }
          let destination: URL | undefined;
          try { if (location) destination = new URL(location, originalUrl); } catch { /* refused below */ }
          const safeMethod = request.method === "GET" || request.method === "HEAD";
          const mayReplay = (response.status === 307 || response.status === 308) && replayable(request) &&
            ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE"].includes(request.method);
          yield* Effect.scoped(Effect.asVoid(Stream.toPull(response.stream)));
          if (!destination || redirects >= 5 || destination.origin !== initialUrl.origin || destination.username || destination.password || (!safeMethod && !mayReplay)) {
            return yield* refused();
          }
          request = HttpClientRequest.setUrl(request, destination);
          originalUrl = destination;
        }
      })),
    ));
  }),
);
