import { expect, it } from "@effect/vitest";
import {
  EnvironmentId,
  HUB_PROXY_NODE_SCOPE_CEILING,
  HubNodeId,
  HubNodesError,
  type AuthEnvironmentScope,
  type HubNode,
} from "@goat/contracts";
import * as Context from "effect/Context";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Exit from "effect/Exit";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Scope from "effect/Scope";
import * as Stream from "effect/Stream";
import * as TestClock from "effect/testing/TestClock";
import { HttpRouter, HttpServerRequest, HttpServerResponse } from "effect/http";

import { HubNodes } from "../hubNodes/HubNodes.ts";
import * as HubProxyNodes from "./HubProxyNodes.ts";
import { enrollmentSecretName } from "./HubProxySessions.ts";
import {
  makeNodes,
  makeSecrets,
  makeSessions,
  makeSsh,
  readScopes,
  serve,
  sshNode,
  startNode,
} from "./testFixtures.ts";

const fixture = Effect.fnUntraced(function* (options?: Parameters<typeof makeSsh>[1]) {
  const nodes = yield* makeNodes();
  const ssh = makeSsh("http://127.0.0.1:1/", { uniqueTokens: true, ...options });
  const secrets = makeSecrets();
  const sessions = yield* makeSessions(nodes.service, ssh.service, secrets.service);
  yield* nodes.subscribed;
  return { nodes, ssh, secrets, sessions };
});

it.effect("caches sessions by the exact scope set, independent of scope order", () =>
  Effect.gen(function* () {
    const { sessions, ssh } = yield* fixture();
    const read = yield* sessions.open("node-1", readScopes);
    const both = yield* sessions.open("node-1", ["orchestration:read", "orchestration:operate"]);
    expect(
      (yield* sessions.open("node-1", ["orchestration:operate", "orchestration:read"])).token,
    ).toBe(both.token);
    expect((yield* sessions.open("node-1", readScopes)).token).toBe(read.token);
    expect(read.token).not.toBe(both.token);
    expect(ssh.issues).toEqual([readScopes, ["orchestration:read", "orchestration:operate"]]);
    expect(ssh.endpoints[0]).toEqual({
      alias: "alias",
      hostname: "actual.host",
      username: "remote-user",
      port: 2201,
    });
  }).pipe(Effect.scoped),
);

it.effect("a Pen node is dialled only under the Pen binding the hub read with its route", () =>
  Effect.gen(function* () {
    const pen = { meshId: "m".repeat(26), nodeId: "a".repeat(26), noisePub: "a".repeat(43) };
    const route = sshNode.routes[0]!;
    const nodes = yield* makeNodes({ ...sshNode, routes: [{ ...route, pen }] });
    const ssh = makeSsh("http://127.0.0.1:1/");
    const sessions = yield* makeSessions(nodes.service, ssh.service, makeSecrets().service);
    yield* nodes.subscribed;
    yield* sessions.open("node-1", readScopes);
    expect(ssh.pens).toEqual([pen, pen]);
  }).pipe(Effect.scoped),
);

it.effect("a cached session follows the node's forward to its new port after a relaunch", () =>
  Effect.gen(function* () {
    const { sessions, ssh } = yield* fixture();
    const before = yield* sessions.open("node-1", readScopes);
    ssh.moveForward("http://127.0.0.1:2/");
    const after = yield* sessions.open("node-1", readScopes);
    expect(after.token).toBe(before.token);
    expect(ssh.issues).toHaveLength(1);
    expect(after.httpBaseUrl).toBe("http://127.0.0.1:2/");
    expect(after.wsBaseUrl).toBe("ws://127.0.0.1:2/");
  }),
);

it.effect("refreshes a node session exactly ten minutes before expiry using TestClock", () =>
  Effect.gen(function* () {
    const { sessions, ssh } = yield* fixture();
    const first = yield* sessions.open("node-1", readScopes);
    yield* TestClock.adjust("709 minutes");
    expect((yield* sessions.open("node-1", readScopes)).token).toBe(first.token);
    expect(ssh.issues).toHaveLength(1);
    yield* TestClock.adjust("1 minute");
    expect((yield* sessions.open("node-1", readScopes)).token).not.toBe(first.token);
    expect(ssh.issues).toHaveLength(2);
  }).pipe(Effect.scoped),
);

it.effect("invalidate drops only the rejected token and preserves another scope-set session", () =>
  Effect.gen(function* () {
    const { sessions, ssh } = yield* fixture();
    const read = yield* sessions.open("node-1", readScopes);
    const both = yield* sessions.open("node-1", ["orchestration:read", "orchestration:operate"]);
    yield* sessions.invalidate("node-1", "unrelated-token");
    expect((yield* sessions.open("node-1", readScopes)).token).toBe(read.token);
    yield* sessions.invalidate("node-1", read.token);
    expect(
      (yield* sessions.open("node-1", ["orchestration:operate", "orchestration:read"])).token,
    ).toBe(both.token);
    expect((yield* sessions.open("node-1", readScopes)).token).not.toBe(read.token);
    expect(ssh.issues).toHaveLength(3);
  }).pipe(Effect.scoped),
);

it.effect.each([
  { grants: ["orchestration:read", "orchestration:operate"] },
  { grants: [] },
] satisfies Array<{ grants: Array<AuthEnvironmentScope> }>)(
  "refuses issued scopes that differ from requested scopes ($grants)",
  ({ grants }) =>
    Effect.gen(function* () {
      const { sessions, ssh } = yield* fixture({ grants });
      expect(yield* Effect.flip(sessions.open("node-1", readScopes))).toMatchObject({
        reason: "refused",
      });
      expect(yield* Effect.flip(sessions.open("node-1", readScopes))).toMatchObject({
        reason: "refused",
      });
      expect(ssh.issues).toHaveLength(2);
    }).pipe(Effect.scoped),
);

it.effect(
  "refreshes snapshots every 60 seconds while relays exist and stops after the last release",
  () =>
    Effect.gen(function* () {
      const node = yield* startNode();
      const nodes = yield* makeNodes();
      const sessions = yield* makeSessions(
        nodes.service,
        makeSsh(node.baseUrl).service,
        makeSecrets().service,
      );
      yield* nodes.subscribed;
      const firstScope = yield* Scope.make();
      const secondScope = yield* Scope.make();
      yield* sessions.trackRelay("node-1").pipe(Effect.provideService(Scope.Scope, firstScope));
      expect(yield* Queue.take(node.shellRequests)).toBe(1);
      yield* sessions.trackRelay("node-1").pipe(Effect.provideService(Scope.Scope, secondScope));
      yield* TestClock.adjust("59 seconds");
      expect(yield* Queue.size(node.shellRequests)).toBe(0);
      const before = Option.getOrThrow(yield* sessions.snapshot("node-1"));
      expect(JSON.parse(before.body).snapshotSequence).toBe(1);
      yield* TestClock.adjust("1 second");
      expect(yield* Queue.take(node.shellRequests)).toBe(2);
      yield* Scope.close(firstScope, Exit.void);
      yield* TestClock.adjust("60 seconds");
      expect(yield* Queue.take(node.shellRequests)).toBe(3);
      yield* Scope.close(secondScope, Exit.void);
      expect(yield* Queue.take(node.shellRequests)).toBe(4);
      yield* TestClock.adjust("5 minutes");
      expect(yield* Queue.size(node.shellRequests)).toBe(0);
      const last = Option.getOrThrow(yield* sessions.snapshot("node-1"));
      expect(JSON.parse(last.body).snapshotSequence).toBe(4);
      expect(last.capturedAt).not.toBe(before.capturedAt);
    }).pipe(Effect.scoped),
);

it.effect("requires enrollment before opening a linked route", () =>
  Effect.gen(function* () {
    const nodes = yield* makeNodes({
      ...sshNode,
      routes: [{ kind: "linked", baseUrl: "https://node.invalid" }],
    });
    const ssh = makeSsh("http://127.0.0.1:1/");
    const sessions = yield* makeSessions(nodes.service, ssh.service, makeSecrets().service);
    expect(yield* Effect.flip(sessions.open("node-1", readScopes))).toMatchObject({
      reason: "enrollment_required",
    });
    expect(ssh.endpoints).toEqual([]);
    expect(ssh.issues).toEqual([]);
  }).pipe(Effect.scoped),
);

it.effect(
  "enrolls with the exact ceiling and client label, persists the secret, and unenroll revokes access",
  () =>
    Effect.gen(function* () {
      const forms: Array<URLSearchParams> = [];
      const baseUrl = yield* serve(
        HttpRouter.add(
          "*",
          "/*",
          Effect.gen(function* () {
            const request = yield* HttpServerRequest.HttpServerRequest;
            if (request.url === "/.well-known/goat/environment")
              return HttpServerResponse.jsonUnsafe({ environmentId: sshNode.environmentId });
            expect(request.url).toBe("/oauth/token");
            expect(request.method).toBe("POST");
            expect(request.headers["content-type"]).toContain("application/x-www-form-urlencoded");
            forms.push(new URLSearchParams(yield* request.text));
            return HttpServerResponse.jsonUnsafe({
              access_token: "ENROLLED_NODE_TOKEN",
              token_type: "Bearer",
              expires_in: 3600,
              scope: HUB_PROXY_NODE_SCOPE_CEILING.join(" "),
            });
          }),
        ),
      );
      const nodes = yield* makeNodes({
        ...sshNode,
        routes: [{ kind: "linked", baseUrl: baseUrl.replace(/\/$/u, "") }],
      });
      const secrets = makeSecrets();
      const sessions = yield* makeSessions(
        nodes.service,
        makeSsh(baseUrl).service,
        secrets.service,
      );
      yield* nodes.subscribed;
      expect(
        yield* sessions.enroll({
          nodeId: "node-1",
          pairingUrl: `${baseUrl}pair#token=pairing-secret`,
        }),
      ).toEqual({ scopes: HUB_PROXY_NODE_SCOPE_CEILING });
      expect(forms).toHaveLength(1);
      expect(forms[0]?.get("scope")).toBe(HUB_PROXY_NODE_SCOPE_CEILING.join(" "));
      expect(forms[0]?.get("client_label")).toBe("GOAT hub proxy");
      expect(forms[0]?.get("subject_token")).toBe("pairing-secret");
      expect(forms[0]?.get("grant_type")).toBe("urn:ietf:params:oauth:grant-type:token-exchange");
      expect([...secrets.values.keys()]).toEqual([enrollmentSecretName("node-1")]);
      const stored = JSON.parse(
        new TextDecoder().decode(secrets.values.get(enrollmentSecretName("node-1"))),
      );
      expect(stored).toMatchObject({
        nodeId: "node-1",
        token: "ENROLLED_NODE_TOKEN",
        scopes: HUB_PROXY_NODE_SCOPE_CEILING,
      });
      const opened = yield* sessions.open("node-1", readScopes);
      expect(opened.token).toBe(stored.token);
      const revoked = yield* sessions.revoked("node-1", opened.generation).pipe(Effect.forkScoped);
      expect(yield* sessions.unenroll("node-1")).toBe(true);
      yield* Fiber.join(revoked);
      expect(secrets.values.has(enrollmentSecretName("node-1"))).toBe(false);
      expect(yield* sessions.isCurrent("node-1", opened.generation)).toBe(false);
      expect(yield* Effect.flip(sessions.open("node-1", readScopes))).toMatchObject({
        reason: "enrollment_required",
      });
    }).pipe(Effect.scoped),
);

it.effect("S2: limit reports SSH rights without acquiring an endpoint or issuing a session", () =>
  Effect.gen(function* () {
    const { sessions, ssh } = yield* fixture();
    const scopes = ["orchestration:read", "orchestration:operate"] as const;
    expect(yield* sessions.limit("node-1", scopes)).toEqual(scopes);
    expect(yield* sessions.limit("missing", scopes)).toEqual([]);
    expect(ssh.endpoints).toEqual([]);
    expect(ssh.issues).toEqual([]);
  }).pipe(Effect.scoped),
);

it.effect("a read-only refresh keeps a linked node's operate session for uploads", () =>
  Effect.gen(function* () {
    const baseUrl = "https://node.invalid";
    const nodes = yield* makeNodes({ ...sshNode, routes: [{ kind: "linked", baseUrl }] });
    const secrets = makeSecrets();
    const sessions = yield* makeSessions(nodes.service, makeSsh(baseUrl).service, secrets.service);
    yield* nodes.subscribed;
    const operate = ["orchestration:read", "orchestration:operate"] as const;
    yield* secrets.service.set(
      enrollmentSecretName("node-1"),
      new TextEncoder().encode(
        JSON.stringify({
          version: 1,
          nodeId: "node-1",
          baseUrl,
          token: "linked-token",
          scopes: operate,
          expiresAt: null,
        }),
      ),
    );
    yield* sessions.open("node-1", operate);
    // What the snapshot refresher does while a relay is open.
    yield* sessions.open("node-1", readScopes);
    const forUpload = yield* sessions.peek("node-1", "orchestration:operate");
    expect(Option.getOrNull(forUpload)?.scopes).toEqual(operate);
  }).pipe(Effect.scoped),
);

it.effect("S2: limit stops advertising a linked enrollment once it expires", () =>
  Effect.gen(function* () {
    const baseUrl = "https://node.invalid";
    const nodes = yield* makeNodes({ ...sshNode, routes: [{ kind: "linked", baseUrl }] });
    const secrets = makeSecrets();
    const ssh = makeSsh(baseUrl);
    const sessions = yield* makeSessions(nodes.service, ssh.service, secrets.service);
    yield* nodes.subscribed;
    const scopes = ["orchestration:read", "orchestration:operate"] as const;
    yield* secrets.service.set(
      enrollmentSecretName("node-1"),
      new TextEncoder().encode(
        JSON.stringify({
          version: 1,
          nodeId: "node-1",
          baseUrl,
          token: "linked-token",
          scopes,
          // TestClock starts at the epoch.
          expiresAt: "1970-01-01T01:00:00.000Z",
        }),
      ),
    );
    expect(yield* sessions.limit("node-1", scopes)).toEqual(scopes);
    yield* TestClock.adjust("1 hour");
    expect(yield* sessions.limit("node-1", scopes)).toEqual([]);
    expect(ssh.endpoints).toEqual([]);
  }).pipe(Effect.scoped),
);

it.effect(
  "S2: limit follows linked enrollment scopes, replacement and rejection without dialing",
  () =>
    Effect.gen(function* () {
      const baseUrl = "https://node.invalid";
      const nodes = yield* makeNodes({ ...sshNode, routes: [{ kind: "linked", baseUrl }] });
      const secrets = makeSecrets();
      const ssh = makeSsh(baseUrl);
      const sessions = yield* makeSessions(nodes.service, ssh.service, secrets.service);
      yield* nodes.subscribed;
      const scopes = ["orchestration:read", "orchestration:operate"] as const;
      const save = (granted: ReadonlyArray<AuthEnvironmentScope>) =>
        secrets.service.set(
          enrollmentSecretName("node-1"),
          new TextEncoder().encode(
            JSON.stringify({
              version: 1,
              nodeId: "node-1",
              baseUrl,
              token: "linked-token",
              scopes: granted,
              expiresAt: null,
            }),
          ),
        );
      expect(yield* sessions.limit("node-1", scopes)).toEqual([]);
      yield* save(readScopes);
      expect(yield* sessions.limit("node-1", scopes)).toEqual(["orchestration:read"]);
      yield* save(scopes);
      expect(yield* sessions.limit("node-1", scopes)).toEqual([
        "orchestration:read",
        "orchestration:operate",
      ]);
      const opened = yield* sessions.open("node-1", scopes);
      expect(opened.scopes).toEqual(["orchestration:read", "orchestration:operate"]);
      yield* sessions.invalidate("node-1", opened.token);
      expect(yield* sessions.limit("node-1", scopes)).toEqual([]);
      expect(ssh.endpoints).toEqual([]);
      expect(ssh.issues).toEqual([]);
    }).pipe(Effect.scoped),
);

it.effect(
  "trackRelay reuses an open broader session instead of issuing a narrower SSH session",
  () =>
    Effect.gen(function* () {
      const node = yield* startNode();
      const nodes = yield* makeNodes();
      const ssh = makeSsh(node.baseUrl, { uniqueTokens: true });
      const sessions = yield* makeSessions(nodes.service, ssh.service, makeSecrets().service);
      yield* nodes.subscribed;
      const broader = ["orchestration:read", "orchestration:operate"] as const;
      yield* sessions.open("node-1", broader);
      expect(ssh.issues).toHaveLength(1);
      const scope = yield* Scope.make();
      yield* sessions.trackRelay("node-1").pipe(Effect.provideService(Scope.Scope, scope));
      expect(yield* Queue.take(node.shellRequests)).toBe(1);
      expect(ssh.issues).toHaveLength(1);
      yield* Scope.close(scope, Exit.void);
    }).pipe(Effect.scoped),
);

it.effect("trackRelay defers the initial refresh when a fresh snapshot is already cached", () =>
  Effect.gen(function* () {
    const node = yield* startNode();
    const nodes = yield* makeNodes();
    const ssh = makeSsh(node.baseUrl, { uniqueTokens: true });
    const sessions = yield* makeSessions(nodes.service, ssh.service, makeSecrets().service);
    yield* nodes.subscribed;
    const opened = yield* sessions.open("node-1", readScopes);
    yield* sessions.recordSnapshot(
      "node-1",
      JSON.stringify({ snapshotSequence: 9 }),
      opened.generation,
    );
    const scope = yield* Scope.make();
    yield* sessions.trackRelay("node-1").pipe(Effect.provideService(Scope.Scope, scope));
    yield* TestClock.adjust("59 seconds");
    expect(yield* Queue.size(node.shellRequests)).toBe(0);
    yield* TestClock.adjust("1 second");
    expect(yield* Queue.take(node.shellRequests)).toBe(1);
    yield* Scope.close(scope, Exit.void);
  }).pipe(Effect.scoped),
);

it.effect(
  "peekForScopes returns SSH session only while activeProxyEndpoint matches cached httpBaseUrl",
  () =>
    Effect.gen(function* () {
      const nodes = yield* makeNodes();
      const ssh = makeSsh("http://127.0.0.1:41001/");
      const sessions = yield* makeSessions(nodes.service, ssh.service, makeSecrets().service);
      yield* nodes.subscribed;

      const opened = yield* sessions.open("node-1", readScopes);
      expect(opened.httpBaseUrl).toBe("http://127.0.0.1:41001/");

      // Matching live forward hits the lock-free fast path without calling proxyEndpoint again.
      const hit = yield* sessions.peekForScopes("node-1", readScopes);
      expect(Option.isSome(hit)).toBe(true);
      expect(ssh.endpoints).toHaveLength(1);

      // Moving the forward port invalidates the fast path immediately so tokens never hit a reassigned port.
      ssh.moveForward("http://127.0.0.1:41002/");
      expect(Option.isNone(yield* sessions.peekForScopes("node-1", readScopes))).toBe(true);

      // Closing the tunnel also disables the fast path.
      ssh.moveForward("http://127.0.0.1:41001/");
      expect(Option.isSome(yield* sessions.peekForScopes("node-1", readScopes))).toBe(true);
      ssh.closeForward();
      expect(Option.isNone(yield* sessions.peekForScopes("node-1", readScopes))).toBe(true);
    }).pipe(Effect.scoped),
);

it.effect(
  "recordSnapshot marks validJson true only for JSON objects with a numeric snapshotSequence",
  () =>
    Effect.gen(function* () {
      const nodes = yield* makeNodes();
      const ssh = makeSsh("http://127.0.0.1:41001/");
      const sessions = yield* makeSessions(nodes.service, ssh.service, makeSecrets().service);
      yield* nodes.subscribed;

      const opened = yield* sessions.open("node-1", readScopes);
      for (const bad of ["123", "null", "[]", "{}", '{"snapshotSequence":"1"}', "not-json"]) {
        yield* sessions.recordSnapshot("node-1", bad, opened.generation);
        const snap = Option.getOrThrow(yield* sessions.snapshot("node-1"));
        expect(snap.validJson).toBe(false);
      }

      yield* sessions.recordSnapshot(
        "node-1",
        JSON.stringify({ snapshotSequence: 42, projects: [] }),
        opened.generation,
      );
      const good = Option.getOrThrow(yield* sessions.snapshot("node-1"));
      expect(good.validJson).toBe(true);
    }).pipe(Effect.scoped),
);

it.effect(
  "peek returns SSH session only while activeProxyEndpoint matches cached httpBaseUrl",
  () =>
    Effect.gen(function* () {
      const nodes = yield* makeNodes();
      const ssh = makeSsh("http://127.0.0.1:41001/");
      const sessions = yield* makeSessions(nodes.service, ssh.service, makeSecrets().service);
      yield* nodes.subscribed;

      const opened = yield* sessions.open("node-1", readScopes);
      expect(opened.httpBaseUrl).toBe("http://127.0.0.1:41001/");

      // Matching live forward returns the cached session.
      const hit = yield* sessions.peek("node-1", "orchestration:read");
      expect(Option.getOrNull(hit)?.token).toBe(opened.token);

      // Moving the forward port invalidates peek immediately.
      ssh.moveForward("http://127.0.0.1:41002/");
      expect(Option.isNone(yield* sessions.peek("node-1", "orchestration:read"))).toBe(true);

      // Restoring the matching port re-enables peek; closing the tunnel invalidates it again.
      ssh.moveForward("http://127.0.0.1:41001/");
      expect(Option.isSome(yield* sessions.peek("node-1", "orchestration:read"))).toBe(true);
      ssh.closeForward();
      expect(Option.isNone(yield* sessions.peek("node-1", "orchestration:read"))).toBe(true);
    }).pipe(Effect.scoped),
);

it.effect(
  "HubProxyNodes steady-state cache stays hot without expiring and clears immediately on readFailures or changes stream failure",
  () =>
    Effect.gen(function* () {
      const hubEnvironmentId = EnvironmentId.make("hub-env");
      const nodeRecord: HubNode = {
        nodeId: HubNodeId.make("node-1"),
        environmentId: EnvironmentId.make("env-1"),
        label: "Node 1",
        kind: "ssh",
        status: "online",
        lastSeenAt: null,
        addedBy: null,
        routes: [],
      };
      let liveNode: HubNode | undefined = nodeRecord;
      let getCalls = 0;
      const firstSnapshotDelivered = yield* Deferred.make<void>();
      const readFailureProcessed = yield* Deferred.make<void>();
      const snapshotQueue = yield* Queue.unbounded<ReadonlyArray<HubNode>>();
      const readFailureQueue = yield* Queue.unbounded<void>();
      yield* Queue.offer(snapshotQueue, [nodeRecord]);

      let readFailurePulls = 0;
      const mockHubNodes = HubNodes.of({
        snapshot: Effect.succeed({
          hubEnvironmentId,
          nodes: liveNode ? [liveNode] : [],
          notices: [],
        }),
        changes: Stream.fromQueue(snapshotQueue).pipe(
          Stream.map((nodes) => ({ hubEnvironmentId, nodes, notices: [] })),
          Stream.tap(() => Deferred.succeed(firstSnapshotDelivered, undefined).pipe(Effect.asVoid)),
        ),
        readFailures: Stream.fromEffect(
          Queue.take(readFailureQueue).pipe(
            Effect.tap(() => {
              readFailurePulls += 1;
              return readFailurePulls === 2
                ? Deferred.succeed(readFailureProcessed, undefined).pipe(Effect.asVoid)
                : Effect.void;
            }),
          ),
        ).pipe(Stream.forever),
        get: (id) =>
          Effect.sync(() => {
            getCalls += 1;
            return liveNode && liveNode.nodeId === id ? Option.some(liveNode) : Option.none();
          }),
        add: () => Effect.die("unused"),
        remove: () => Effect.die("unused"),
        check: () => Effect.die("unused"),
        importProfiles: () => Effect.die("unused"),
        dismissNotice: () => Effect.die("unused"),
        disposableRoute: () => Effect.die("unused"),
        reconcilePen: () => Effect.die("unused"),
      });

      const built = yield* Layer.build(
        HubProxyNodes.layerFromHubNodes.pipe(Layer.provide(Layer.succeed(HubNodes, mockHubNodes))),
      );
      const proxyNodes = Context.get(built, HubProxyNodes.HubProxyNodes);
      yield* Deferred.await(firstSnapshotDelivered);

      // Warm cache stays hot indefinitely while HubNodes.changes is healthy.
      expect(Option.isSome(yield* proxyNodes.get("node-1"))).toBe(true);
      yield* TestClock.adjust("10 minutes");
      expect(Option.isSome(yield* proxyNodes.get("node-1"))).toBe(true);
      expect(getCalls).toBe(0);

      // A cache miss falls back to HubNodes.get so a newly added node never gets a false 404.
      const addedNode: HubNode = {
        ...nodeRecord,
        nodeId: HubNodeId.make("node-2"),
        label: "Node 2",
      };
      liveNode = addedNode;
      expect(Option.isSome(yield* proxyNodes.get("node-2"))).toBe(true);
      expect(getCalls).toBe(1);
      liveNode = nodeRecord;

      // A silent refresh failure published on readFailures clears the cache immediately.
      // Offering a second sentinel ensures the consumer finished running clearCache for the first.
      liveNode = undefined;
      yield* Queue.offer(readFailureQueue, undefined);
      yield* Queue.offer(readFailureQueue, undefined);
      yield* Deferred.await(readFailureProcessed);
      expect(Option.isNone(yield* proxyNodes.get("node-1"))).toBe(true);
      expect(getCalls).toBe(2);

      // Ending or failing changes stream clears cache immediately.
      const streamFailed = yield* Deferred.make<void>();
      const failingHubNodes = HubNodes.of({
        ...mockHubNodes,
        changes: Stream.concat(
          Stream.make({ hubEnvironmentId, nodes: [nodeRecord], notices: [] }),
          Stream.fromEffect(Deferred.succeed(streamFailed, undefined)).pipe(
            Stream.flatMap(() =>
              Stream.fail(new HubNodesError({ reason: "storage_failed", detail: "stream failed" })),
            ),
          ),
        ),
      });
      const failingBuilt = yield* Layer.build(
        HubProxyNodes.layerFromHubNodes.pipe(
          Layer.provide(Layer.succeed(HubNodes, failingHubNodes)),
        ),
      );
      const failingProxyNodes = Context.get(failingBuilt, HubProxyNodes.HubProxyNodes);
      yield* Deferred.await(streamFailed);
      expect(Option.isNone(yield* failingProxyNodes.get("node-1"))).toBe(true);
      expect(getCalls).toBe(3);
    }).pipe(Effect.scoped),
);
