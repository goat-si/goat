import { describe, expect, it } from "@effect/vitest";
import { EnvironmentId, type ReviewDiffPreviewSource } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import { AtomRegistry } from "effect/reactivity";
import { vi } from "vite-plus/test";

type OnAnswer = (
  target: { readonly environmentId: EnvironmentId; readonly input: { readonly cwd: string } },
  value: { readonly sources: ReadonlyArray<ReviewDiffPreviewSource> },
  registry: AtomRegistry.AtomRegistry,
) => Effect.Effect<void>;
const captured = vi.hoisted(() => ({ onAnswer: null as unknown }));
vi.mock("../connection/runtime", () => ({ connectionAtomRuntime: {} }));
vi.mock("@goat2/client-runtime/state/review", () => ({
  createReviewEnvironmentAtoms: (_runtime: unknown, options: { onDiffPreviewAnswer: unknown }) => {
    captured.onAnswer = options.onDiffPreviewAnswer;
    return {};
  },
}));

import { lastReviewGitSectionsAtom } from "./review";

const environmentId = EnvironmentId.make("env-1");
const source = (diff: string): ReviewDiffPreviewSource => ({
  id: "working-tree",
  kind: "working-tree",
  title: "Working tree",
  baseRef: null,
  headRef: null,
  diff,
  diffHash: "hash",
  truncated: false,
});

describe("lastReviewGitSectionsAtom", () => {
  it.effect("keeps the last sections of a worktree after its query is gone", () =>
    Effect.gen(function* () {
      const registry = AtomRegistry.make();
      const sources = [source("diff")];
      yield* (captured.onAnswer as OnAnswer)({ environmentId, input: { cwd: "/repo" } }, { sources }, registry);
      expect(registry.get(lastReviewGitSectionsAtom(environmentId, "/repo"))).toBe(sources);
      expect(registry.get(lastReviewGitSectionsAtom(environmentId, "/other"))).toEqual([]);
      registry.dispose();
    }),
  );

  it.effect("holds a bounded amount of diff text however many worktrees were reviewed", () =>
    Effect.gen(function* () {
      const registry = AtomRegistry.make();
      const million = "x".repeat(1_000_000);
      const folders = Array.from({ length: 24 }, (_, index) => `/repo-${index}`);
      for (const cwd of folders) {
        yield* (captured.onAnswer as OnAnswer)(
          { environmentId, input: { cwd } },
          { sources: [source(`${cwd}${million}`)] },
          registry,
        );
      }
      const held = folders.map((cwd) => registry.get(lastReviewGitSectionsAtom(environmentId, cwd))[0]?.diff ?? "");
      expect(held.reduce((total, diff) => total + diff.length, 0)).toBeLessThanOrEqual(5_000_000);
      expect(held.at(-1)).toBe(`/repo-23${million}`);
      registry.dispose();
    }),
  );
});
