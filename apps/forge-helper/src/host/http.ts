import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Context from "effect/Context";
import { FetchHttpClient, HttpClient, HttpClientError, HttpClientRequest, HttpClientResponse } from "effect/http";
import { HostRequestContext } from "./settings.ts";

// The fetch layer alone follows redirects by default. Force manual mode on every hop,
// and never let a caller's RequestInit or Fetch reference override this boundary.
const safeRequest = HttpClientRequest.get("http://invalid.local/");
const refused = () => new HttpClientError.HttpClientError({ reason: new HttpClientError.TransportError({ request: safeRequest, description: "Forge HTTP request refused or failed." }) });
const redirectCodes = new Set([301, 302, 303, 307, 308]);
const replayable = (request: HttpClientRequest.HttpClientRequest) => request.body._tag === "Empty" || request.body._tag === "Uint8Array" ||
  (request.body._tag === "Raw" && (typeof request.body.body === "string" || request.body.body instanceof Uint8Array || request.body.body instanceof ArrayBuffer));

/** Shared transport for all HTTP-backed providers. Redirects are bounded and same-origin only. */
export function makeHttpClient(): HttpClient.HttpClient {
  const fetch = globalThis.fetch;
  const base = Effect.runSync(Effect.provide(HttpClient.HttpClient, FetchHttpClient.layer));
  return HttpClient.make((original, initialUrl) => {
    if (!/^https?:$/.test(initialUrl.protocol) || initialUrl.username || initialUrl.password) return Effect.fail(refused());
    const origin = initialUrl.origin;
    const loop = (request: HttpClientRequest.HttpClientRequest, current: URL, hops: number): Effect.Effect<HttpClientResponse.HttpClientResponse, HttpClientError.HttpClientError> =>
      base.execute(request).pipe(
        Effect.provideService(FetchHttpClient.RequestInit, { redirect: "manual" }),
        Effect.provideService(FetchHttpClient.Fetch, fetch),
        Effect.mapError(() => refused()),
        Effect.flatMap((response) => {
          if (!redirectCodes.has(response.status)) return Effect.succeed(response);
          const web = HttpClientResponse.toWeb(response);
          const body = Option.isSome(web) ? web.value.body : undefined;
          const discard = body ? Effect.promise(() => body.cancel().catch(() => {})) : Effect.void;
          const location = response.headers.location;
          let next: URL;
          try { next = new URL(location ?? "", current); } catch { return Effect.andThen(discard, Effect.fail(refused())); }
          const safeMethod = request.method === "GET" || request.method === "HEAD";
          const mayReplay = (response.status === 307 || response.status === 308) && replayable(request) && ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE"].includes(request.method);
          if (!location || hops >= 5 || next.origin !== origin || next.username || next.password || (!safeMethod && !mayReplay)) return Effect.andThen(discard, Effect.fail(refused()));
          // Release the preceding response before opening another connection.
          return Effect.andThen(discard, loop(HttpClientRequest.setUrl(request, next), next, hops + 1));
        }),
      );
    return Effect.withFiber((fiber) => {
      const noWriteReplay = Context.getOrUndefined(fiber.context, HostRequestContext)?.noWriteReplay === true;
      if (!noWriteReplay) return loop(HttpClientRequest.setUrl(original, initialUrl), initialUrl, 0);
      return base.execute(HttpClientRequest.setUrl(original, initialUrl)).pipe(
        Effect.provideService(FetchHttpClient.RequestInit, { redirect: "manual" }),
        Effect.provideService(FetchHttpClient.Fetch, fetch),
        Effect.mapError(() => refused()),
        Effect.flatMap((response) => redirectCodes.has(response.status) ? Effect.fail(refused()) : Effect.succeed(response)),
      );
    });
  });
}
export const httpLayer = () => Layer.succeed(HttpClient.HttpClient, makeHttpClient());
