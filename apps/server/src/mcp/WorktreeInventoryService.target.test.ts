import { describe, expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as GitVcsDriver from "../vcs/GitVcsDriver.ts";
import { fixture, testLayer } from "./WorktreeInventoryService.testkit.ts";

describe("single-worktree removal", () => {
  it.effect.each(["remove", "removeAbandoned"] as const)(
    "%s only probes the requested checkout",
    (method) => {
      const probes: string[] = [];
      return Effect.gen(function* () {
        const { service, fs, addWorktree, run } = yield* fixture;
        const sibling = yield* addWorktree("sibling");
        const path = yield* addWorktree("target");
        const head = (yield* run(path, ["rev-parse", "HEAD"])).stdout.trim();
        if (method === "remove") yield* service.remove({ path });
        else
          expect(
            yield* service.removeAbandoned({
              path,
              head,
              branch: "target",
              verify: Effect.succeed(null),
            }),
          ).toEqual({ removed: true });
        expect(probes).toEqual([path, path]);
        expect(yield* fs.exists(sibling)).toBe(true);
        expect(yield* fs.exists(path)).toBe(false);
      }).pipe(
        Effect.updateService(GitVcsDriver.GitVcsDriver, (git) => ({
          ...git,
          execute: (input) => {
            if (input.operation === "WorktreeInventory.read" && input.args[0] === "status")
              probes.push(input.cwd);
            return git.execute(input);
          },
        })),
        Effect.provide(testLayer),
        Effect.scoped,
      );
    },
  );

  it.effect.each([
    ["remove", 1],
    ["removeAbandoned", 1],
    ["remove", 2],
    ["removeAbandoned", 2],
  ] as const)("%s keeps ambiguous paths introduced on scan %i", ([method, ambiguousOn]) =>
    Effect.gen(function* () {
      const { service, fs, addWorktree, run, setDuringScan } = yield* fixture;
      const path = yield* addWorktree("a-target");
      const alias = yield* addWorktree("z-alias");
      const head = (yield* run(path, ["rev-parse", "HEAD"])).stdout.trim();
      let scans = 0;
      setDuringScan(
        Effect.suspend(() =>
          ++scans === ambiguousOn
            ? fs
                .remove(alias, { recursive: true })
                .pipe(Effect.andThen(fs.symlink(path, alias)), Effect.orDie)
            : Effect.void,
        ),
      );
      const reason = "Multiple registered Git worktree paths resolve to " + path + ".";
      if (method === "remove")
        expect((yield* service.remove({ path }).pipe(Effect.flip)).message).toBe(reason);
      else
        expect(
          yield* service.removeAbandoned({
            path,
            head,
            branch: "a-target",
            verify: Effect.succeed(null),
          }),
        ).toEqual({ removed: false, reason });
      expect(yield* fs.exists(path)).toBe(true);
    }).pipe(Effect.provide(testLayer), Effect.scoped),
  );
});
