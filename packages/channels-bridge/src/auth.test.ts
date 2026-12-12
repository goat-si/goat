import { describe, expect, it } from "vitest";
import { handleFetch, handleScheduled } from "./index.ts";
import { syncRevocationFeed } from "./revocation.ts";
import { WS_CLOSE_REVOKED, WS_CLOSE_STALE_REVOCATION } from "./types.ts";
import { createBridgeTestContext, signEntitlementJws } from "./testing/harness.ts";

async function waitForCondition(predicate: () => boolean, maxTicks = 200): Promise<void> {
  const globalTimers = globalThis as { readonly setImmediate?: (cb: () => void) => unknown };
  for (let i = 0; i < maxTicks; i += 1) {
    if (predicate()) return;
    await new Promise<void>((resolve) => {
      if (typeof globalTimers.setImmediate === "function") {
        globalTimers.setImmediate(resolve);
      } else {
        queueMicrotask(resolve);
      }
    });
  }
}

describe("Pen Ed25519 JWS auth & mandatory fail-closed revocation gate", () => {
  it("accepts valid Ed25519 host/uplink JWS across uplink scopes and refreshes unknown kid", async () => {
    const ctx = await createBridgeTestContext();
    let jwksCalls = 0;
    let publishSecondary = false;
    ctx.setFetchMock(async (input) => {
      const url = typeof input === "string" ? input : input.toString();
      if (url === "https://auth.trygoat.ai/.well-known/jwks.json") {
        jwksCalls += 1;
        const keys = publishSecondary
          ? [ctx.primaryKey.jwk, ctx.secondaryKey.jwk]
          : [ctx.primaryKey.jwk];
        return new Response(JSON.stringify({ keys }), { status: 200 });
      }
      return new Response("", { status: 418 });
    });

    for (const scope of ["uplink", "relay:uplink", "channels:bridge", "*"]) {
      const tok = await ctx.mintHostToken({ scopes: [scope] });
      const res = await handleFetch(
        new Request("https://channels.trygoat.ai/v1/channels/telegram/deeplink/start", {
          method: "POST",
          headers: {
            authorization: `Bearer ${tok}`,
            "x-goat-node-id": "node_alpha_1",
            "content-type": "application/json",
          },
          body: JSON.stringify({ connectionId: "tg-main" }),
        }),
        ctx.env,
        ctx.runtime,
      );
      expect(res.status).toBe(200);
    }
    expect(jwksCalls).toBe(1);

    // Key rotation: unknown kid triggers JWKS refresh after refresh interval
    publishSecondary = true;
    ctx.nowSec += 5;
    const rotatedTok = await ctx.mintHostToken({}, ctx.secondaryKey);
    const rotatedRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/telegram/deeplink/start", {
        method: "POST",
        headers: {
          authorization: `Bearer ${rotatedTok}`,
          "content-type": "application/json",
        },
        body: JSON.stringify({ connectionId: "tg-rotated" }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(rotatedRes.status).toBe(200);
    expect(jwksCalls).toBe(2);
  });

  it("rejects conflicting accountId/sub, invalid accountId, missing nodeId, spoofed X-Goat-Node-Id, and bad claims", async () => {
    const ctx = await createBridgeTestContext();
    const callStart = async (token: string, extraHeaders?: Record<string, string>) =>
      handleFetch(
        new Request("https://channels.trygoat.ai/v1/channels/telegram/deeplink/start", {
          method: "POST",
          headers: {
            authorization: `Bearer ${token}`,
            "content-type": "application/json",
            ...extraHeaders,
          },
          body: JSON.stringify({ connectionId: "tg-1" }),
        }),
        ctx.env,
        ctx.runtime,
      );

    // Conflicting accountId vs sub
    const conflictTok = await ctx.mintHostToken({ accountId: "acct_a", sub: "acct_b" });
    expect((await callStart(conflictTok)).status).toBe(401);

    // Invalid accountId containing ".."
    const badAcctTok = await ctx.mintHostToken({ accountId: "acct..evil", sub: "acct..evil" });
    expect((await callStart(badAcctTok)).status).toBe(401);

    // Missing nodeId
    const noNodeTok = await ctx.mintHostToken({ nodeId: "" });
    expect((await callStart(noNodeTok)).status).toBe(401);

    // Spoofed X-Goat-Node-Id header -> 403 node_id_mismatch
    const validTok = await ctx.mintHostToken({ nodeId: "node_real" });
    const spoofRes = await callStart(validTok, { "x-goat-node-id": "node_spoofed" });
    expect(spoofRes.status).toBe(403);
    expect((await spoofRes.json() as { error: string }).error).toBe("node_id_mismatch");

    // Wrong issuer & audience & expired & future nbf & duplicate scopes
    expect((await callStart(await ctx.mintHostToken({ iss: "https://evil.example" }))).status).toBe(401);
    expect((await callStart(await ctx.mintHostToken({ aud: "other-aud" }))).status).toBe(401);
    expect((await callStart(await ctx.mintHostToken({ exp: ctx.nowSec }))).status).toBe(401);
    expect((await callStart(await ctx.mintHostToken({ nbf: ctx.nowSec + 60 }))).status).toBe(401);
    expect((await callStart(await ctx.mintHostToken({ scopes: ["uplink", "uplink"] }))).status).toBe(401);

    // Bad alg header
    const badAlgTok = await signEntitlementJws(
      ctx.primaryKey,
      {
        accountId: "acct_alpha",
        nodeId: "node_alpha_1",
        iss: "https://auth.trygoat.ai",
        aud: "goat2-pen-relay",
        relayAllowed: true,
        scopes: ["uplink"],
        exp: ctx.nowSec + 600,
      },
      { alg: "HS256", typ: "JWT", kid: ctx.primaryKey.kid },
    );
    expect((await callStart(badAlgTok)).status).toBe(401);
  });

  it("strictly rejects client/phone-only, empty scopes, onboarding-only, and anonymous tokens with 403", async () => {
    const ctx = await createBridgeTestContext();
    const cases = [
      { label: "phone client/control", overrides: { scopes: ["client", "control"], relayAllowed: true, tier: "pro" } },
      { label: "empty scopes", overrides: { scopes: [], relayAllowed: true, tier: "pro" } },
      { label: "onboarding-only", overrides: { scopes: ["onboarding", "uplink"], relayAllowed: false, tier: "pro" } },
      { label: "anonymous tier", overrides: { scopes: ["uplink"], relayAllowed: true, tier: "anonymous" } },
    ];

    for (const c of cases) {
      const tok = await ctx.mintHostToken(c.overrides);
      const res = await handleFetch(
        new Request("https://channels.trygoat.ai/v1/channels/telegram/deeplink/start", {
          method: "POST",
          headers: { authorization: `Bearer ${tok}`, "content-type": "application/json" },
          body: JSON.stringify({ connectionId: "tg-1" }),
        }),
        ctx.env,
        ctx.runtime,
      );
      expect(res.status, c.label).toBe(403);
      expect((await res.json() as { error: string }).error).toBe("insufficient_host_scope");
    }
  });

  it("fails closed 503 when revocation config is missing, before initial sync, on DB error, or when feed goes stale (and closes active WS with 4503)", async () => {
    // 1. Missing revocation config -> 503 revocation_unconfigured
    const uncfg = await createBridgeTestContext({ REVOCATION_FEED_URL: "" });
    const uncfgTok = await uncfg.mintHostToken();
    const uncfgRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/telegram/deeplink/start", {
        method: "POST",
        headers: { authorization: `Bearer ${uncfgTok}`, "content-type": "application/json" },
        body: JSON.stringify({ connectionId: "tg-1" }),
      }),
      uncfg.env,
      uncfg.runtime,
    );
    expect(uncfgRes.status).toBe(503);
    expect((await uncfgRes.json() as { error: string }).error).toBe("revocation_unconfigured");

    // 2. Startup before initial sync (last_synced_at IS NULL) -> 503 revocation_sync_stale
    const ctx = await createBridgeTestContext();
    ctx.db.syncMeta = null;
    const tok = await ctx.mintHostToken();
    const startupRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/telegram/deeplink/start", {
        method: "POST",
        headers: { authorization: `Bearer ${tok}`, "content-type": "application/json" },
        body: JSON.stringify({ connectionId: "tg-1" }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(startupRes.status).toBe(503);
    expect((await startupRes.json() as { error: string }).error).toBe("revocation_sync_stale");

    // Complete initial sync via cron -> now succeeds
    await handleScheduled(ctx.env, ctx.runtime);
    const connectRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/host/connect", {
        method: "GET",
        headers: { authorization: `Bearer ${tok}` },
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(connectRes.status).toBe(200);
    const clientWs = ctx.hubs.clientSockets.get("node_alpha_1")?.[0];
    expect(clientWs).toBeDefined();

    // 3. DB error -> fail closed 503
    ctx.db.failNextQuery = true;
    const dbErrRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/telegram/deeplink/start", {
        method: "POST",
        headers: { authorization: `Bearer ${tok}`, "content-type": "application/json" },
        body: JSON.stringify({ connectionId: "tg-1" }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(dbErrRes.status).toBe(503);

    // 4. Advance past 300s staleness window (push + feed outage) -> HTTP 503 + active WS closes 4503 on alarm
    ctx.nowSec += 305;
    const staleRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/telegram/deeplink/start", {
        method: "POST",
        headers: { authorization: `Bearer ${tok}`, "content-type": "application/json" },
        body: JSON.stringify({ connectionId: "tg-1" }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(staleRes.status).toBe(503);
    expect((await staleRes.json() as { error: string }).error).toBe("revocation_sync_stale");

    const hub = ctx.hubs.hubs.get("node_alpha_1");
    await hub?.alarm();
    expect(clientWs?.closeCode).toBe(WS_CLOSE_STALE_REVOCATION);
  });

  it("fans out 4401 terminations across multiple nodes for sub, jti, and nodeId revocations, retries transient DO failures, and catches up on epoch reset", async () => {
    const ctx = await createBridgeTestContext();
    const tokA1 = await ctx.mintHostToken({ accountId: "acct_a", sub: "acct_a", nodeId: "node_a1", jti: "jti_a1" });
    const tokA2 = await ctx.mintHostToken({ accountId: "acct_a", sub: "acct_a", nodeId: "node_a2", jti: "jti_a2" });
    const tokB1 = await ctx.mintHostToken({ accountId: "acct_b", sub: "acct_b", nodeId: "node_b1", jti: "jti_b1" });

    for (const tok of [tokA1, tokA2, tokB1]) {
      const r = await handleFetch(
        new Request("https://channels.trygoat.ai/v1/host/connect", {
          method: "GET",
          headers: { authorization: `Bearer ${tok}` },
        }),
        ctx.env,
        ctx.runtime,
      );
      expect(r.status).toBe(200);
    }

    const wsA1 = ctx.hubs.clientSockets.get("node_a1")?.[0];
    const wsA2 = ctx.hubs.clientSockets.get("node_a2")?.[0];
    const wsB1 = ctx.hubs.clientSockets.get("node_b1")?.[0];

    // Simulate transient DO failure on node_a2 when sub=acct_a revocation pushes!
    ctx.hubs.failingTerminateNodes.add("node_a2");
    const pushRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/internal/revocations/push", {
        method: "POST",
        headers: {
          "x-goat-revocation-authorization": `Bearer ${ctx.env.REVOCATION_PUSH_SECRET}`,
          "content-type": "application/json",
        },
        body: JSON.stringify({
          epoch: "ep-1",
          eventId: 1,
          sub: "acct_a",
          revokedAt: new Date(ctx.nowSec * 1000).toISOString(),
          expiresAt: new Date((ctx.nowSec + 3600) * 1000).toISOString(),
          reason: "account_suspended",
        }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(pushRes.status).toBe(200);
    // node_a1 terminated immediately with 4401; node_a2 still has pending_terminations; node_b1 untouched!
    expect(wsA1?.closeCode).toBe(WS_CLOSE_REVOKED);
    expect(wsA2?.closeCode).toBeNull();
    expect(wsB1?.closeCode).toBeNull();
    expect(ctx.db.pendingTerminations.size).toBe(1);

    // Recover node_a2 DO and run scheduled retry -> clears pending_terminations and closes node_a2 with 4401
    // Also advance pull-sync cursor to eventId 1 from the ordered feed (push alone never advances the pull cursor).
    ctx.hubs.failingTerminateNodes.delete("node_a2");
    ctx.setFetchMock(async (input) => {
      const u = new URL(typeof input === "string" ? input : input.toString());
      if (u.pathname === "/v1/revocations/feed") {
        return new Response(
          JSON.stringify({
            epoch: "ep-1",
            latestEventId: 1,
            events: [
              {
                epoch: "ep-1",
                eventId: 1,
                sub: "acct_a",
                revokedAt: ctx.nowSec,
                expiresAt: ctx.nowSec + 3600,
                reason: "account_suspended",
              },
            ],
          }),
          { status: 200 },
        );
      }
      return new Response("", { status: 418 });
    });
    await handleScheduled(ctx.env, ctx.runtime);
    expect(wsA2?.closeCode).toBe(WS_CLOSE_REVOKED);
    expect(ctx.db.pendingTerminations.size).toBe(0);
    expect(wsB1?.closeCode).toBeNull();
    expect(ctx.db.syncMeta?.last_event_id).toBe(1);

    // Fresh token minted AFTER revokedAt for acct_a is permitted again (Pen RevokedBefore semantics)
    const freshA1 = await ctx.mintHostToken({
      accountId: "acct_a",
      sub: "acct_a",
      nodeId: "node_a1",
      jti: "jti_a1_fresh",
      iat: ctx.nowSec + 5,
    });
    ctx.nowSec += 6;
    const reconnectRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/host/connect", {
        method: "GET",
        headers: { authorization: `Bearer ${freshA1}` },
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(reconnectRes.status).toBe(200);
    const wsA1Fresh = ctx.hubs.clientSockets.get("node_a1")?.[1];

    // Pull-sync cursor catch-up + epoch reset replays jti revocation for jti_b1 & nodeId revocation for node_a1
    const seenAfterIds: string[] = [];
    ctx.setFetchMock(async (input) => {
      const u = new URL(typeof input === "string" ? input : input.toString());
      if (u.pathname === "/v1/revocations/feed") {
        const after = u.searchParams.get("afterEventId") ?? "";
        seenAfterIds.push(after);
        if (after !== "0") {
          return new Response(
            JSON.stringify({ epoch: "ep-2", latestEventId: 2, events: [] }),
            { status: 200 },
          );
        }
        return new Response(
          JSON.stringify({
            epoch: "ep-2",
            latestEventId: 2,
            events: [
              {
                epoch: "ep-2",
                eventId: 1,
                jti: "jti_b1",
                revokedAt: ctx.nowSec,
                expiresAt: ctx.nowSec + 3600,
                reason: "jti_revoked",
              },
              {
                epoch: "ep-2",
                eventId: 2,
                nodeId: "node_a1",
                revokedAt: ctx.nowSec,
                expiresAt: ctx.nowSec + 3600,
                reason: "node_removed",
              },
            ],
          }),
          { status: 200 },
        );
      }
      return new Response("", { status: 418 });
    });

    await handleScheduled(ctx.env, ctx.runtime);
    expect(seenAfterIds).toEqual(["1", "0"]);
    expect(wsB1?.closeCode).toBe(WS_CLOSE_REVOKED);
    expect(wsA1Fresh?.closeCode).toBe(WS_CLOSE_REVOKED);
    expect(ctx.db.syncMeta?.epoch).toBe("ep-2");
    expect(ctx.db.syncMeta?.last_event_id).toBe(2);
  });

  it("closes connect/refresh race via write-then-recheck fence and enforces live WS hard exp + auth_refresh", async () => {
    const ctx = await createBridgeTestContext();
    const tok = await ctx.mintHostToken({ nodeId: "node_race", jti: "jti_race_1", exp: ctx.nowSec + 120 });

    // Inject revocation right after active_host_sessions upsert (simulating concurrent push vs connect race)
    ctx.db.onAfterSessionUpsert = async () => {
      ctx.db.revocations.set("race:1", {
        revocation_id: "race:1",
        event_id: 1,
        epoch: "ep-1",
        jti: "jti_race_1",
        sub: "",
        node_id: "",
        revoked_at: ctx.nowSec,
        expires_at: ctx.nowSec + 3600,
        reason: "concurrent_push",
      });
    };

    const racedConnect = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/host/connect", {
        method: "GET",
        headers: { authorization: `Bearer ${tok}` },
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(racedConnect.status).toBe(401);
    expect(
      [...ctx.db.activeSessions.values()].some((s) => s.node_id === "node_race"),
    ).toBe(false);

    // Clean connect, then in-band auth_refresh extends exp, then expiry closes socket 4401
    const tok2 = await ctx.mintHostToken({ nodeId: "node_live", jti: "jti_live_1", exp: ctx.nowSec + 60 });
    const okConnect = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/host/connect", {
        method: "GET",
        headers: { authorization: `Bearer ${tok2}` },
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(okConnect.status).toBe(200);
    const clientWs = ctx.hubs.clientSockets.get("node_live")?.[0];
    expect(clientWs?.receivedFrames[0]?.type).toBe("connected");

    const refreshedTok = await ctx.mintHostToken({
      nodeId: "node_live",
      jti: "jti_live_2",
      exp: ctx.nowSec + 180,
    });
    clientWs?.send(JSON.stringify({ type: "auth_refresh", token: refreshedTok }));
    await waitForCondition(() => Boolean(clientWs?.receivedFrames.some((f) => f.type === "auth_ok")));
    expect(clientWs?.receivedFrames.some((f) => f.type === "auth_ok")).toBe(true);

    // Ping succeeds while fresh
    clientWs?.send(JSON.stringify({ type: "ping" }));
    await waitForCondition(() => Boolean(clientWs?.receivedFrames.some((f) => f.type === "pong")));
    expect(clientWs?.receivedFrames.some((f) => f.type === "pong")).toBe(true);

    // In-band auth_refresh race: revocation inserted during fence closes WS 4401
    const racedRefreshTok = await ctx.mintHostToken({
      nodeId: "node_live",
      jti: "jti_live_raced",
      exp: ctx.nowSec + 300,
    });
    ctx.db.onAfterSessionUpsert = async () => {
      ctx.db.revocations.set("race:refresh", {
        revocation_id: "race:refresh",
        event_id: 2,
        epoch: "ep-1",
        jti: "jti_live_raced",
        sub: "",
        node_id: "",
        revoked_at: ctx.nowSec,
        expires_at: ctx.nowSec + 3600,
        reason: "refresh_race",
      });
    };
    clientWs?.send(JSON.stringify({ type: "auth_refresh", token: racedRefreshTok }));
    await waitForCondition(() => clientWs?.closeCode === WS_CLOSE_REVOKED);
    expect(clientWs?.closeCode).toBe(WS_CLOSE_REVOKED);

    // Connect a third socket to verify hard exp enforcement via alarm AND stale ping 4503
    const tok3 = await ctx.mintHostToken({ nodeId: "node_exp", jti: "jti_exp_1", exp: ctx.nowSec + 60 });
    expect(
      (
        await handleFetch(
          new Request("https://channels.trygoat.ai/v1/host/connect", {
            method: "GET",
            headers: { authorization: `Bearer ${tok3}` },
          }),
          ctx.env,
          ctx.runtime,
        )
      ).status,
    ).toBe(200);
    const wsExp = ctx.hubs.clientSockets.get("node_exp")?.[0];
    ctx.nowSec += 100;
    ctx.db.syncMeta = { id: 1, epoch: "ep-1", last_event_id: 0, last_synced_at: ctx.nowSec, updated_at: ctx.nowSec };
    await ctx.hubs.hubs.get("node_exp")?.alarm();
    expect(wsExp?.closeCode).toBe(WS_CLOSE_REVOKED);
    expect(wsExp?.closeReason).toBe("token_expired");

    // Stale revocation check on client WS ping -> closes 4503
    const tok4 = await ctx.mintHostToken({ nodeId: "node_ping_stale", jti: "jti_ps", exp: ctx.nowSec + 3600 });
    expect(
      (
        await handleFetch(
          new Request("https://channels.trygoat.ai/v1/host/connect", {
            method: "GET",
            headers: { authorization: `Bearer ${tok4}` },
          }),
          ctx.env,
          ctx.runtime,
        )
      ).status,
    ).toBe(200);
    const wsPingStale = ctx.hubs.clientSockets.get("node_ping_stale")?.[0];
    ctx.nowSec += 310;
    wsPingStale?.send(JSON.stringify({ type: "ping" }));
    await waitForCondition(() => wsPingStale?.closeCode === WS_CLOSE_STALE_REVOCATION);
    expect(wsPingStale?.closeCode).toBe(WS_CLOSE_STALE_REVOCATION);
  });

  it("keeps push ingestion separate from contiguous pull cursor so dropped push event N is caught up by syncRevocationFeed", async () => {
    const ctx = await createBridgeTestContext();
    // Seed contiguous pull-sync cursor at N-1 = 5.
    ctx.db.syncMeta = {
      id: 1,
      epoch: "ep-1",
      last_event_id: 5,
      last_synced_at: ctx.nowSec,
      updated_at: ctx.nowSec,
    };

    const tokMissed = await ctx.mintHostToken({
      accountId: "acct_missed",
      sub: "acct_missed",
      nodeId: "node_missed",
      jti: "jti_missed",
    });
    const tokLater = await ctx.mintHostToken({
      accountId: "acct_later",
      sub: "acct_later",
      nodeId: "node_later",
      jti: "jti_later",
    });

    for (const tok of [tokMissed, tokLater]) {
      const r = await handleFetch(
        new Request("https://channels.trygoat.ai/v1/host/connect", {
          method: "GET",
          headers: { authorization: `Bearer ${tok}` },
        }),
        ctx.env,
        ctx.runtime,
      );
      expect(r.status).toBe(200);
    }
    const wsMissed = ctx.hubs.clientSockets.get("node_missed")?.[0];
    const wsLater = ctx.hubs.clientSockets.get("node_later")?.[0];

    // Push event N=6 is dropped; push event N+1=7 arrives out of order.
    const pushNPlus1 = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/internal/revocations/push", {
        method: "POST",
        headers: {
          "x-goat-revocation-authorization": `Bearer ${ctx.env.REVOCATION_PUSH_SECRET}`,
          "content-type": "application/json",
        },
        body: JSON.stringify({
          epoch: "ep-1",
          eventId: 7,
          jti: "jti_later",
          revokedAt: ctx.nowSec,
          expiresAt: ctx.nowSec + 3600,
          reason: "jti_later_revoked",
        }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(pushNPlus1.status).toBe(200);
    // Event N+1 takes effect immediately on wsLater, while pull cursor stays at N-1 = 5!
    expect(wsLater?.closeCode).toBe(WS_CLOSE_REVOKED);
    expect(wsMissed?.closeCode).toBeNull();
    expect(ctx.db.syncMeta?.last_event_id).toBe(5);

    // Next pull sync starts from afterEventId = 5 (N-1), receives missed event N=6 and N+1=7,
    // ingests event 6, closes wsMissed with 4401, and advances pull cursor to 7.
    const queriedAfterIds: string[] = [];
    ctx.setFetchMock(async (input) => {
      const u = new URL(typeof input === "string" ? input : input.toString());
      if (u.pathname === "/v1/revocations/feed") {
        queriedAfterIds.push(u.searchParams.get("afterEventId") ?? "");
        return new Response(
          JSON.stringify({
            epoch: "ep-1",
            latestEventId: 7,
            events: [
              {
                epoch: "ep-1",
                eventId: 6,
                jti: "jti_missed",
                revokedAt: ctx.nowSec,
                expiresAt: ctx.nowSec + 3600,
                reason: "dropped_push_event",
              },
              {
                epoch: "ep-1",
                eventId: 7,
                jti: "jti_later",
                revokedAt: ctx.nowSec,
                expiresAt: ctx.nowSec + 3600,
                reason: "jti_later_revoked",
              },
            ],
          }),
          { status: 200 },
        );
      }
      return new Response("", { status: 418 });
    });

    const syncRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/internal/revocations/sync", {
        method: "POST",
        headers: {
          "x-goat-revocation-authorization": `Bearer ${ctx.env.REVOCATION_PUSH_SECRET}`,
        },
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(syncRes.status).toBe(200);
    expect(queriedAfterIds).toEqual(["5"]);
    expect(wsMissed?.closeCode).toBe(WS_CLOSE_REVOKED);
    expect(ctx.db.syncMeta?.last_event_id).toBe(7);
  });

  it("tracks multiple overlapping sockets per node by session_id so JTI-only revocation closes jti_old (4401) while keeping jti_new alive", async () => {
    const ctx = await createBridgeTestContext();
    const tokOld = await ctx.mintHostToken({
      accountId: "acct_multi",
      sub: "acct_multi",
      nodeId: "node_overlap",
      jti: "jti_old",
    });
    const tokNew = await ctx.mintHostToken({
      accountId: "acct_multi",
      sub: "acct_multi",
      nodeId: "node_overlap",
      jti: "jti_new",
    });

    const conn1 = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/host/connect", {
        method: "GET",
        headers: { authorization: `Bearer ${tokOld}` },
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(conn1.status).toBe(200);

    const conn2 = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/host/connect", {
        method: "GET",
        headers: { authorization: `Bearer ${tokNew}` },
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(conn2.status).toBe(200);

    // Both overlapping sessions exist simultaneously in active_host_sessions!
    const sessionsForNode = [...ctx.db.activeSessions.values()].filter(
      (s) => s.node_id === "node_overlap",
    );
    expect(sessionsForNode.length).toBe(2);
    expect(sessionsForNode.map((s) => s.jti).sort()).toEqual(["jti_new", "jti_old"]);

    const wsOld = ctx.hubs.clientSockets.get("node_overlap")?.[0];
    const wsNew = ctx.hubs.clientSockets.get("node_overlap")?.[1];
    expect(wsOld).toBeDefined();
    expect(wsNew).toBeDefined();

    // Push a JTI-only revocation for jti_old (no nodeId, no sub).
    const pushRes = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/internal/revocations/push", {
        method: "POST",
        headers: {
          "x-goat-revocation-authorization": `Bearer ${ctx.env.REVOCATION_PUSH_SECRET}`,
          "content-type": "application/json",
        },
        body: JSON.stringify({
          epoch: "ep-1",
          eventId: 10,
          jti: "jti_old",
          revokedAt: ctx.nowSec,
          expiresAt: ctx.nowSec + 3600,
          reason: "rotated_session_revoked",
        }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(pushRes.status).toBe(200);
    const pushJson = (await pushRes.json()) as { matchedNodes: number; ackedNodes: number };
    expect(pushJson.matchedNodes).toBe(1);
    expect(pushJson.ackedNodes).toBe(1);

    // jti_old is closed with 4401; jti_new stays alive and still responds to ping!
    expect(wsOld?.closeCode).toBe(WS_CLOSE_REVOKED);
    expect(wsNew?.closeCode).toBeNull();
    wsNew?.send(JSON.stringify({ type: "ping" }));
    await waitForCondition(() => Boolean(wsNew?.receivedFrames.some((f) => f.type === "pong")));
    expect(wsNew?.receivedFrames.some((f) => f.type === "pong")).toBe(true);

    // Only jti_new's session row remains in active_host_sessions.
    const remaining = [...ctx.db.activeSessions.values()].filter(
      (s) => s.node_id === "node_overlap",
    );
    expect(remaining.length).toBe(1);
    expect(remaining[0]?.jti).toBe("jti_new");

    // Closing wsNew cleans up its own session_id row cleanly.
    wsNew?.close(1000, "normal");
    await waitForCondition(
      () => ![...ctx.db.activeSessions.values()].some((s) => s.node_id === "node_overlap"),
    );
    expect([...ctx.db.activeSessions.values()].some((s) => s.node_id === "node_overlap")).toBe(
      false,
    );
  });
});

describe("revocation feed paging and goat-cloud audience", () => {
  function feedEvent(id: number, nowSec: number): Record<string, unknown> {
    return {
      epoch: "ep-1",
      eventId: id,
      sub: `acct_page_${id}`,
      revokedAt: nowSec,
      expiresAt: nowSec + 3600,
      reason: "paged",
    };
  }

  it("drains every feed page before refreshing last_synced_at", async () => {
    const ctx = await createBridgeTestContext();
    ctx.db.syncMeta = { id: 1, epoch: "ep-1", last_event_id: 0, last_synced_at: ctx.nowSec - 200, updated_at: ctx.nowSec - 200 };
    const queried: string[] = [];
    ctx.setFetchMock(async (input) => {
      const u = new URL(typeof input === "string" ? input : input.toString());
      const after = u.searchParams.get("afterEventId") ?? "";
      queried.push(after);
      const page =
        after === "0"
          ? { epoch: "ep-1", latestEventId: 3, hasMore: true, events: [feedEvent(1, ctx.nowSec), feedEvent(2, ctx.nowSec)] }
          : { epoch: "ep-1", latestEventId: 3, hasMore: false, events: [feedEvent(3, ctx.nowSec)] };
      return new Response(JSON.stringify(page), { status: 200 });
    });

    const result = await syncRevocationFeed(ctx.env, ctx.runtime);
    expect(queried).toEqual(["0", "2"]);
    expect(result).toMatchObject({ ingested: 3, cursor: 3, epoch: "ep-1" });
    expect(ctx.db.syncMeta?.last_event_id).toBe(3);
    expect(ctx.db.syncMeta?.last_synced_at).toBe(ctx.nowSec);
  });

  it("clears freshness as soon as a backlog is seen and keeps it cleared when the drain stops early", async () => {
    const ctx = await createBridgeTestContext();
    ctx.db.syncMeta = { id: 1, epoch: "ep-1", last_event_id: 0, last_synced_at: ctx.nowSec, updated_at: ctx.nowSec };
    ctx.setFetchMock(async (input) => {
      const u = new URL(typeof input === "string" ? input : input.toString());
      const after = Number(u.searchParams.get("afterEventId") ?? "0");
      return new Response(
        JSON.stringify({ epoch: "ep-1", latestEventId: 10_000, hasMore: true, events: [feedEvent(after + 1, ctx.nowSec)] }),
        { status: 200 },
      );
    });

    await expect(syncRevocationFeed(ctx.env, ctx.runtime)).rejects.toMatchObject({ code: "revocation_sync_incomplete" });
    expect(ctx.db.syncMeta?.last_event_id).toBe(20);
    expect(ctx.db.syncMeta?.last_synced_at).toBeNull();
  });

  it("leaves freshness cleared when a later page fails", async () => {
    const ctx = await createBridgeTestContext();
    ctx.db.syncMeta = { id: 1, epoch: "ep-1", last_event_id: 0, last_synced_at: ctx.nowSec, updated_at: ctx.nowSec };
    ctx.setFetchMock(async (input) => {
      const u = new URL(typeof input === "string" ? input : input.toString());
      if (u.searchParams.get("afterEventId") !== "0") {
        return new Response("upstream down", { status: 500 });
      }
      return new Response(
        JSON.stringify({ epoch: "ep-1", latestEventId: 3, hasMore: true, events: [feedEvent(1, ctx.nowSec), feedEvent(2, ctx.nowSec)] }),
        { status: 200 },
      );
    });

    await expect(syncRevocationFeed(ctx.env, ctx.runtime)).rejects.toMatchObject({ code: "revocation_feed_error" });
    expect(ctx.db.syncMeta?.last_event_id).toBe(2);
    expect(ctx.db.syncMeta?.last_synced_at).toBeNull();
  });

  it("restarts from zero when the feed generation changes between pages", async () => {
    const ctx = await createBridgeTestContext();
    ctx.db.syncMeta = { id: 1, epoch: "ep-A", last_event_id: 0, last_synced_at: ctx.nowSec, updated_at: ctx.nowSec };
    const queried: string[] = [];
    let call = 0;
    ctx.setFetchMock(async (input) => {
      const u = new URL(typeof input === "string" ? input : input.toString());
      queried.push(u.searchParams.get("afterEventId") ?? "");
      call += 1;
      const page =
        call === 1
          ? { epoch: "ep-A", latestEventId: 3, hasMore: true, events: [{ ...feedEvent(1, ctx.nowSec), epoch: "ep-A" }, { ...feedEvent(2, ctx.nowSec), epoch: "ep-A" }] }
          : call === 2
            ? { epoch: "ep-B", latestEventId: 1, hasMore: false, events: [] }
            : { epoch: "ep-B", latestEventId: 1, hasMore: false, events: [{ ...feedEvent(1, ctx.nowSec), epoch: "ep-B", sub: "acct_new_gen" }] };
      return new Response(JSON.stringify(page), { status: 200 });
    });

    const result = await syncRevocationFeed(ctx.env, ctx.runtime);
    expect(queried).toEqual(["0", "2", "0"]);
    expect(result).toMatchObject({ cursor: 1, epoch: "ep-B" });
    expect(ctx.db.revocations.has("ep-B:1")).toBe(true);
    expect(ctx.db.syncMeta?.last_synced_at).toBe(ctx.nowSec);
  });

  it("rejects host tokens minted for the old pen-relay audience", async () => {
    const ctx = await createBridgeTestContext();
    const tok = await ctx.mintHostToken({ aud: "pen-relay" });
    const res = await handleFetch(
      new Request("https://channels.trygoat.ai/v1/channels/telegram/deeplink/start", {
        method: "POST",
        headers: { authorization: `Bearer ${tok}`, "content-type": "application/json" },
        body: JSON.stringify({ connectionId: "tg-main" }),
      }),
      ctx.env,
      ctx.runtime,
    );
    expect(res.status).toBe(401);
    expect(((await res.json()) as { error: string }).error).toBe("audience_mismatch");
  });
});

