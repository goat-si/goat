import type { DesktopSshEnvironmentTarget } from "@goat/contracts";
import { PEN_EXACT_ALIAS } from "@goat/ssh/penRoute";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";

import * as HubNodeRepository from "../hubNodes/HubNodeRepository.ts";
import { PenMembershipWatch } from "../pen/PenMembershipWatch.ts";

/**
 * Maps SSH aliases (`pen-<name>`, `pen-<nodeId>`, and registered HubNode aliases) to one
 * canonical host key so concurrent runtime preparations for the same physical machine coalesce.
 */
export const makeServerCanonicalHostKeyResolver = Effect.fn(
  "SshRemoteDispatch.makeCanonicalHostKeyResolver",
)(function* () {
  const penWatch = yield* Effect.serviceOption(PenMembershipWatch);
  const hubNodeRepo = yield* Effect.serviceOption(HubNodeRepository.HubNodeRepository);
  return (target: DesktopSshEnvironmentTarget): Effect.Effect<string | undefined> =>
    Effect.gen(function* () {
      const alias = target.alias.trim();
      if (alias === "") return undefined;
      const exact = PEN_EXACT_ALIAS.exec(alias);
      if (exact !== null) return `pen-node:${exact[1]}`;
      if (Option.isSome(penWatch)) {
        const view = yield* penWatch.value.current.pipe(Effect.orElseSucceed(() => undefined));
        if (view?.kind === "ready") {
          const member = view.snapshot.members.find(
            (entry) =>
              `pen-${entry.nodeId}` === alias ||
              (entry.name.trim() !== "" && `pen-${entry.name.trim()}` === alias),
          );
          if (member !== undefined) return `pen-node:${member.nodeId}`;
        }
      }
      if (Option.isSome(hubNodeRepo)) {
        const registrations = yield* hubNodeRepo.value.listRegistrations.pipe(
          Effect.orElseSucceed(() => []),
        );
        const match = registrations.find(
          (row) => row.target.kind === "ssh" && row.target.alias.trim() === alias,
        );
        if (match !== undefined && match.environmentId !== null) {
          const penSibling = registrations.find(
            (row) =>
              row.environmentId === match.environmentId &&
              row.target.kind === "ssh" &&
              PEN_EXACT_ALIAS.test(row.target.alias.trim()),
          );
          if (penSibling !== undefined && penSibling.target.kind === "ssh") {
            const siblingExact = PEN_EXACT_ALIAS.exec(penSibling.target.alias.trim());
            if (siblingExact !== null) return `pen-node:${siblingExact[1]}`;
          }
          return `env:${match.environmentId}`;
        }
      }
      return undefined;
    });
});
