import * as HostProcess from "@goat/shared/HostProcess";
import { inspectPenExactAlias, type PenAliasUnreadable } from "@goat/ssh/penAlias";
import { SshPreparationPriority } from "@goat/ssh/preparationAdmission";
import type { PenMembershipView } from "@goat/ssh/penMembershipWatch";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Path from "effect/Path";
import * as Stream from "effect/Stream";
import * as ChildProcessSpawner from "effect/process/ChildProcessSpawner";

import { PenMembershipWatch } from "../pen/PenMembershipWatch.ts";
import { ServerSettingsService } from "../serverSettings.ts";
import { HubNodes } from "./HubNodes.ts";
import type { PenRouteBinding } from "./PenManagedRoutes.ts";

type PenAliasInspection = Effect.Success<ReturnType<typeof inspectPenExactAlias>>;
const CHECK_TIMEOUT = "60 seconds";
const RETRY_DELAYS = ["2 seconds", "30 seconds", "2 minutes", "10 minutes"] as const;

/**
 * Keeps one hub registration per trusted Pen member, on a server that is itself a member and has
 * `penHubNodes` on. The member list only proposes: a member is registered when ssh's exact alias
 * pins the same node id and key, and every later use is admitted again by PenManagedRoutes.
 * Nothing here installs GOAT anywhere or grants a client anything.
 */
export const make = Effect.fn("PenHubNodes.make")(function* (input: {
  readonly inspect: (alias: string) => Effect.Effect<PenAliasInspection, PenAliasUnreadable>;
}) {
  const nodes = yield* HubNodes;
  const settings = yield* ServerSettingsService;
  // Bumped by every trigger, so work begun for an older member list or setting writes nothing.
  let revision = 0;

  const inspectAll = Effect.fn("PenHubNodes.inspectAll")(function* (
    view: Extract<PenMembershipView, { kind: "ready" }>,
    isCurrent: () => boolean,
  ) {
    const members: Array<PenRouteBinding & { readonly name: string }> = [];
    const online = new Set<string>();
    // Could not be read just now: neither proof of trust nor of a departure.
    const keep = new Set<string>();
    let unsettled = false;
    for (const member of view.snapshot.members) {
      if (member.nodeId === view.snapshot.self) continue;
      if (!isCurrent()) return undefined;
      if (member.online) online.add(member.nodeId);
      const route = yield* input.inspect(`pen-${member.nodeId}`).pipe(
        Effect.catchTags({
          PenAliasUnreadable: () => Effect.succeed({ refused: "unreadable" as const }),
        }),
      );
      if ("refused" in route) {
        if (route.refused === "unreadable") keep.add(member.nodeId);
        // Pen writes its ssh config after it publishes a snapshot, so a new member settles late.
        else if (route.refused === "not-in-pen-config" || route.refused === "no-recorded-key")
          unsettled = true;
        continue;
      }
      if (route.nodeId !== member.nodeId || route.noisePub !== member.noisePub) continue;
      members.push({
        meshId: view.snapshot.mesh,
        nodeId: member.nodeId,
        noisePub: member.noisePub,
        name: member.name,
      });
    }
    return { members, online, keep, unsettled };
  });

  const pass = Effect.fn("PenHubNodes.pass")(function* (view: PenMembershipView) {
    const mine = ++revision;
    const isCurrent = () => revision === mine;
    const stored = yield* settings.getSettings.pipe(Effect.option);
    if (stored._tag === "None") return;
    // A Pen that is down says nothing about who left, but the setting off empties the list anyway.
    if (stored.value.penHubNodes && view.kind === "unavailable") return;
    const enabled = stored.value.penHubNodes && view.kind === "ready";
    // Every round re-reads every alias, so a revoked key closes its route within the pass.
    for (let round = 0; ; round++) {
      if (round > 0)
        yield* Effect.sleep(RETRY_DELAYS[Math.min(round, RETRY_DELAYS.length) - 1] ?? "10 minutes");
      const inspected = enabled
        ? yield* inspectAll(view, isCurrent)
        : { members: [], online: new Set<string>(), keep: new Set<string>(), unsettled: false };
      if (inspected === undefined || !isCurrent()) return;
      const result = yield* nodes.reconcilePen({
        members: inspected.members,
        keep: inspected.keep,
        isCurrent,
      });
      // A member GOAT does not know yet is read once it is online; nothing is prepared for it.
      const listed = yield* nodes.snapshot.pipe(Effect.option);
      for (const node of listed._tag === "Some" ? listed.value.nodes : []) {
        const route = node.routes.find((candidate) => candidate.pen !== undefined);
        if (
          node.environmentId !== null ||
          route?.pen === undefined ||
          !inspected.online.has(route.pen.nodeId)
        )
          continue;
        if (!isCurrent()) return;
        yield* nodes
          .check({ nodeId: `route:${route.routeId}` })
          .pipe(Effect.timeout(CHECK_TIMEOUT), Effect.ignore);
      }
      // Unreadable aliases, and members Pen has not written to ssh config or known_hosts yet, are
      // looked at again on the retry schedule, like a failed close.
      if (!result.retry && inspected.keep.size === 0 && !inspected.unsettled) return;
      // Past the schedule only a failed close keeps looking; Pen settles a new member in minutes,
      // and a newer member list or setting starts a fresh pass.
      if (!result.retry && round >= RETRY_DELAYS.length) return;
    }
  });
  return { pass };
});

const follow = Effect.fn("PenHubNodes.follow")(function* (input: Parameters<typeof make>[0]) {
  const settings = yield* ServerSettingsService;
  const watch = yield* PenMembershipWatch;
  // Subscribed before the first read, so a setting changed during startup is not missed.
  const settingChanges = yield* settings.subscribeChanges;
  const { pass } = yield* make(input);
  yield* Stream.merge(
    watch.changes,
    settingChanges.pipe(
      Stream.map((value) => value.penHubNodes),
      Stream.changes,
      Stream.mapEffect(() => watch.current),
    ),
  ).pipe(
    Stream.switchMap((view) =>
      Stream.fromEffect(
        pass(view).pipe(
          Effect.provideService(SshPreparationPriority, "background"),
          // One failed pass must not end reconciliation for the life of the server.
          Effect.catchCause((cause) => Effect.logWarning("pen.hubNodes.pass.failed", cause)),
        ),
      ),
    ),
    Stream.runDrain,
    Effect.forkScoped,
  );
});

export const layer = Layer.effectDiscard(
  Effect.gen(function* () {
    const homeDirectory = yield* HostProcess.HomeDirectory;
    const services = yield* Effect.context<
      FileSystem.FileSystem | Path.Path | ChildProcessSpawner.ChildProcessSpawner
    >();
    yield* follow({
      inspect: (alias) =>
        inspectPenExactAlias({ alias, homeDirectory }).pipe(Effect.provide(services)),
    });
  }),
);
