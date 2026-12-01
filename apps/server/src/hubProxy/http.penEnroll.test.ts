import { expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import { FetchHttpClient, HttpClient, HttpClientRequest } from "effect/http";

import { authLayer, NODE_TOKEN, phoneScopes, startHub } from "./testFixtures.ts";

it.effect(
  "forwards POST api/pen/clients/enroll for hub:proxy + orchestration:read sessions and caps body at 4 KiB",
  () =>
    Effect.gen(function* () {
      const hub = yield* startHub();
      const allowed = yield* hub.auth.issueSession({ scopes: phoneScopes });
      const noRead = yield* hub.auth.issueSession({ scopes: ["hub:proxy"] });
      const noProxy = yield* hub.auth.issueSession({ scopes: ["orchestration:read"] });
      const url = `${hub.baseUrl}hub/nodes/node-1/api/pen/clients/enroll`;

      const postJson = (body: string, token?: string) =>
        Effect.gen(function* () {
          const client = yield* HttpClient.HttpClient;
          const res = yield* client.execute(
            HttpClientRequest.post(url).pipe(
              HttpClientRequest.setHeaders({
                ...(token ? { authorization: `Bearer ${token}` } : {}),
                "content-type": "application/json",
              }),
              HttpClientRequest.bodyText(body, "application/json"),
            ),
          );
          return { status: res.status, headers: res.headers, text: yield* res.text };
        }).pipe(Effect.provide(FetchHttpClient.layer));

      const body = JSON.stringify({
        noisePub: "ddddddddddddddddddddddddddddddddddddddddddd",
        label: "iPhone",
      });
      expect((yield* postJson(body)).status).toBe(401);
      expect((yield* postJson(body, noProxy.token)).status).toBe(403);
      expect((yield* postJson(body, noRead.token)).status).toBe(403);

      const ok = yield* postJson(body, allowed.token);
      expect(ok.status).toBe(200);
      expect(ok.headers["cache-control"]).toBe("no-store");
      expect(ok.headers["set-cookie"]).toBeUndefined();
      expect(ok.headers["location"]).toBeUndefined();
      expect(JSON.parse(ok.text)).toEqual({
        deviceId: "aaaaaaaaaaaaaaaaaaaaaaaaaa",
        nodeId: "bbbbbbbbbbbbbbbbbbbbbbbbbb",
        serverNoisePub: "ccccccccccccccccccccccccccccccccccccccccccc",
        relays: ["wss://relay.example.com"],
        echoed: {
          noisePub: "ddddddddddddddddddddddddddddddddddddddddddd",
          label: "iPhone",
        },
      });
      expect(hub.node.requests.at(-1)).toEqual({
        url: "/api/pen/clients/enroll",
        authorization: `Bearer ${NODE_TOKEN}`,
      });

      const oversized = JSON.stringify({ noisePub: "a".repeat(4_100) });
      expect((yield* postJson(oversized, allowed.token)).status).toBe(413);
    }).pipe(Effect.scoped, Effect.provide(authLayer)),
);
