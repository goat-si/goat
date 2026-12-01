import type {
  DesktopSshEnvironmentTarget,
  EnvironmentId,
  HubNode,
  HubNodeRouteTarget,
} from "@goat/contracts";
import * as Clock from "effect/Clock";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as PubSub from "effect/PubSub";
import * as Schedule from "effect/Schedule";
import * as Stream from "effect/Stream";

import { HubNodes } from "../hubNodes/HubNodes.ts";
import type { PenRouteBinding } from "../hubNodes/PenManagedRoutes.ts";

/** A way the hub can reach a node's GOAT server. Cloud machines are SSH aliases here. */
export type HubProxyRoute =
  | {
      readonly kind: "ssh";
      readonly target: DesktopSshEnvironmentTarget;
      /** A Pen route's binding: SSH under it runs only while Pen still holds the alias for it. */
      readonly pen?: PenRouteBinding;
    }
  | { readonly kind: "linked"; readonly baseUrl: string };

export interface HubProxyNode {
  readonly nodeId: string;
  readonly environmentId: EnvironmentId | null;
  readonly label: string;
  /** Preferred first. */
  readonly routes: ReadonlyArray<HubProxyRoute>;
}

/** The hub's node list as the proxy needs it; backed by the hub node service. */
export class HubProxyNodes extends Context.Service<
  HubProxyNodes,
  {
    readonly get: (nodeId: string) => Effect.Effect<Option.Option<HubProxyNode>>;
    /** Emits after any change to the node list. */
    readonly changes: Stream.Stream<void>;
    /** Re-reads a node's identity after its runtime was prepared. */
    readonly refreshIdentity: (nodeId: string) => Effect.Effect<void>;
  }
>()("goat/hubProxy/HubProxyNodes") {}

export const routeKey = (route: HubProxyRoute): string =>
  route.kind === "ssh"
    ? `ssh:${route.target.alias}\u0000${route.target.hostname}\u0000${route.target.username ?? ""}\u0000${route.target.port ?? ""}\u0000${route.pen?.noisePub ?? ""}`
    : `linked:${route.baseUrl}`;

const proxyRoute = (target: HubNodeRouteTarget, pen?: PenRouteBinding): HubProxyRoute => {
  switch (target.kind) {
    case "ssh":
      return {
        kind: "ssh",
        target: {
          alias: target.alias,
          hostname: target.hostname ?? target.alias,
          username: target.username,
          port: target.port,
        },
        ...(pen === undefined ? {} : { pen }),
      };
    // A Boat machine is an SSH alias the hub manages; dialing it never wakes it.
    case "cloud":
      return {
        kind: "ssh",
        target: { alias: target.alias, hostname: target.alias, username: null, port: null },
      };
    case "linked":
      return { kind: "linked", baseUrl: target.baseUrl };
  }
};

const toProxyNode = (node: HubNode): HubProxyNode => ({
  nodeId: node.nodeId,
  environmentId: node.environmentId,
  label: node.label,
  routes: node.routes.map((route) => proxyRoute(route.target, route.pen)),
});

const CACHE_MAX_AGE_MS = 5_000;

export const layerFromHubNodes = Layer.effect(
  HubProxyNodes,
  Effect.gen(function* () {
    const hubNodes = yield* HubNodes;
    const changeSignals = yield* PubSub.sliding<void>(1);
    let cache:
      | {
          readonly byId: ReadonlyMap<string, HubProxyNode>;
          readonly byRouteId: ReadonlyMap<string, HubProxyNode>;
          readonly cachedAtMs: number;
        }
      | undefined;

    const indexSnapshot = (nodes: ReadonlyArray<HubNode>, cachedAtMs: number) => {
      const byId = new Map<string, HubProxyNode>();
      const byRouteId = new Map<string, HubProxyNode>();
      for (const node of nodes) {
        const mapped = toProxyNode(node);
        byId.set(node.nodeId, mapped);
        for (const route of node.routes) byRouteId.set(route.routeId, mapped);
      }
      return { byId, byRouteId, cachedAtMs };
    };

    const clearCache = Effect.sync(() => {
      cache = undefined;
    });

    // One shared watcher keeps the in-memory lookup table current with HubNodes without running
    // multiple SQLite + linked + cloud snapshot queries on every proxied request.
    yield* hubNodes.changes.pipe(
      Stream.tap((snapshot) =>
        Clock.currentTimeMillis.pipe(
          Effect.tap((cachedAtMs) =>
            Effect.sync(() => {
              cache = indexSnapshot(snapshot.nodes, cachedAtMs);
            }),
          ),
          Effect.andThen(PubSub.publish(changeSignals, undefined)),
          Effect.asVoid,
        ),
      ),
      Stream.onError(() => clearCache),
      Stream.ensuring(clearCache),
      Stream.runDrain,
      Effect.retry(Schedule.spaced("5 seconds")),
      Effect.ignore,
      Effect.forkScoped({ startImmediately: true }),
    );

    const lookupCached = (
      nodeId: string,
      nowMs: number,
    ): Option.Option<HubProxyNode> | undefined => {
      if (cache === undefined) return undefined;
      if (nowMs - cache.cachedAtMs > CACHE_MAX_AGE_MS) {
        cache = undefined;
        return undefined;
      }
      const found =
        cache.byId.get(nodeId) ??
        (nodeId.startsWith("route:") ? cache.byRouteId.get(nodeId.slice(6)) : undefined);
      return Option.fromUndefinedOr(found);
    };

    return HubProxyNodes.of({
      // An unreadable node list serves nothing rather than a stale destination.
      get: Effect.fn("HubProxyNodes.get")(function* (nodeId: string) {
        const nowMs = yield* Clock.currentTimeMillis;
        const cached = lookupCached(nodeId, nowMs);
        if (cached !== undefined) return cached;
        return yield* hubNodes.get(nodeId).pipe(
          Effect.map(Option.map(toProxyNode)),
          Effect.orElseSucceed(() => Option.none()),
        );
      }),
      // Retried forever: losing this stream would leave removed nodes' sockets open.
      changes: Stream.unwrap(
        PubSub.subscribe(changeSignals).pipe(
          Effect.map((subscription) => Stream.fromSubscription(subscription)),
        ),
      ),
      refreshIdentity: (nodeId) =>
        hubNodes.check({ nodeId }).pipe(
          Effect.tap((snapshot) =>
            Clock.currentTimeMillis.pipe(
              Effect.tap((cachedAtMs) =>
                Effect.sync(() => {
                  cache = indexSnapshot(snapshot.nodes, cachedAtMs);
                }),
              ),
            ),
          ),
          Effect.ignore,
        ),
    });
  }),
);
