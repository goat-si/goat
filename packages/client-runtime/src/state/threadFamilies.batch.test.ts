import {
  EnvironmentId,
  ProjectId,
  ProviderInstanceId,
  ThreadId,
  type OrchestrationV2ThreadShell,
} from "@goat2/contracts";
import { expect, it } from "@effect/vitest";
import * as DateTime from "effect/DateTime";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";

import { PrimaryConnectionTarget } from "../connection/model.ts";
import type { EnvironmentCatalogState } from "./connections.ts";
import { createRemoteLauncherFamilies } from "./remoteLauncherFamilies.ts";
import { makeFamilyHarness, TARGET } from "./threadFamiliesTestSupport.ts";
import { createEnvironmentThreadShellAtoms } from "./threadShell.ts";

const REMOTE = EnvironmentId.make("environment-remote");
const NOW = "2026-01-01T00:00:00.000Z";

const fullRow = (
  id: string,
  patch: Partial<OrchestrationV2ThreadShell> = {},
): OrchestrationV2ThreadShell =>
  ({
    id: ThreadId.make(id),
    projectId: ProjectId.make("project-1"),
    title: id,
    providerInstanceId: ProviderInstanceId.make("codex"),
    modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "fixture" },
    runtimeMode: "full-access",
    interactionMode: "default",
    branch: null,
    worktreePath: null,
    createdBy: "user",
    creationSource: "web",
    activeProviderThreadId: null,
    lineage: { rootThreadId: ThreadId.make(id), parentThreadId: null, relationshipToParent: null },
    latestRunId: null,
    activeRunId: null,
    status: "idle",
    activityRunStatus: null,
    pendingRuntimeRequest: null,
    pendingBackgroundTasks: [],
    latestUserMessageAt: null,
    hasActionableProposedPlan: false,
    itemCount: 1,
    visibleItemCount: 1,
    createdAt: DateTime.makeUnsafe(NOW),
    updatedAt: DateTime.makeUnsafe(NOW),
    archivedAt: null,
    deletedAt: null,
    settledOverride: null,
    settledAt: null,
    forkedFrom: null,
    ...patch,
  }) as OrchestrationV2ThreadShell;

const launched = (id: string, launcherId: string): OrchestrationV2ThreadShell =>
  fullRow(id, {
    launchedBy: {
      kind: "launch",
      via: "ssh_thread_launch",
      environmentId: TARGET.environmentId,
      threadId: ThreadId.make(launcherId),
      environmentLabel: null,
      threadTitle: null,
    },
  });

it.effect(
  "batches remote launcher drop/remount and reuses settled family reads across same-generation sync",
  () =>
    Effect.scoped(
      Effect.gen(function* () {
        const h = yield* makeFamilyHarness();
        const launcherIds = ["launcher-1", "launcher-2", "launcher-3", "launcher-4", "launcher-5"];
        const remoteChildren = launcherIds.map((launcherId, index) =>
          launched(`remote-${index + 1}`, launcherId),
        );
        h.registry.set(h.shells(REMOTE), AsyncResult.success(h.shellAt(1, remoteChildren)));

        const catalog = Atom.make<EnvironmentCatalogState>({
          isReady: true,
          entries: new Map(
            [TARGET.environmentId, REMOTE].map((id) => [
              id,
              {
                target: new PrimaryConnectionTarget({ ...TARGET, environmentId: id }),
                enabled: true,
                profile: Option.none(),
              },
            ]),
          ),
        });
        const shells = createEnvironmentThreadShellAtoms({
          catalogValueAtom: catalog,
          snapshotAtom: h.families.snapshotAtom,
        });
        const readyGenerationAtom = Atom.family((id: EnvironmentId) =>
          Atom.make((get) =>
            get(h.families.readinessAtom(id)) === null ? 0 : get(h.families.generationAtom(id)),
          ),
        );
        const controller = createRemoteLauncherFamilies({
          catalogAtom: catalog,
          threadsAtom: shells.quietThreadShellsAtom,
          readyGenerationAtom,
          familyAtom: h.families.familyAtom,
          mount: h.families.mount,
          batch: h.families.batch,
        });
        h.registry.mount(shells.quietThreadShellsAtom);
        const release = controller.retain(h.registry);
        for (const launcherId of launcherIds) {
          const req = yield* Queue.take(h.started);
          expect(req.threadId).toBe(launcherId);
          yield* Deferred.succeed(req.reply, {
            snapshotSequence: 1,
            threads: [fullRow(launcherId)],
          });
          yield* AtomRegistry.getResult(
            h.registry,
            h.families.familyAtom(TARGET.environmentId, ThreadId.make(launcherId)),
            { suspendOnWaiting: true },
          );
        }
        expect(h.activity.calls).toBe(launcherIds.length);

        let snapshotNotifications = 0;
        const stopCount = h.registry.subscribe(
          h.families.snapshotAtom(TARGET.environmentId),
          () => {
            snapshotNotifications++;
          },
        );
        h.registry.set(h.shell, AsyncResult.success({ ...h.shellAt(1), status: "synchronizing" }));
        const dropNotifications = snapshotNotifications;
        h.registry.set(h.shell, AsyncResult.success(h.shellAt(1)));
        yield* Effect.promise(() => Promise.resolve());
        const remountNotifications = snapshotNotifications - dropNotifications;
        stopCount();

        // All 5 drops commit in one batch and all 5 cached remounts commit in one batch,
        // without re-running getThreadFamily on the same session and generation.
        expect(h.activity.calls).toBe(launcherIds.length);
        expect(dropNotifications).toBeLessThanOrEqual(2);
        expect(remountNotifications).toBeLessThanOrEqual(2);
        const visibleIds = new Set(h.registry.get(shells.quietThreadShellsAtom).map((t) => t.id));
        for (const launcherId of launcherIds) {
          expect(visibleIds.has(ThreadId.make(launcherId))).toBe(true);
        }
        release();
        yield* Effect.promise(() => Promise.resolve());
      }),
    ),
);
