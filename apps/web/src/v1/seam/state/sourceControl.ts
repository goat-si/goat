// Seam (G20) for v1 apps/web/src/state/sourceControl.ts @916b5ccc1b2:
// Remote source control discovery & cloning are not bridged in GOAT 2 yet; returns empty discovery
// (so remote sources cleanly show "Setup required" / disabled) and honest errors on clone commands.
import type {
  EnvironmentId,
  ProjectId,
  SourceControlDiscoveryResult,
  SourceControlProviderKind,
  SourceControlRepositoryInfo,
} from "@goat/contracts";
import type { AtomCommand } from "@goat/client-runtime/state/runtime";
import * as Cause from "effect/Cause";
import { AsyncResult, Atom } from "effect/reactivity";

const unavailable = new Error("Cloning remote repositories is not available in GOAT 2 yet.");

/** Remote source-control discovery & repository cloning are not wired in GOAT 2 yet. */
export const REMOTE_PROJECT_CLONE_SUPPORTED: boolean = false;

const EMPTY_DISCOVERY = Atom.make<AsyncResult.AsyncResult<SourceControlDiscoveryResult, Error>>(
  AsyncResult.initial(false),
);

const FAILING_REPOSITORY = Atom.make<AsyncResult.AsyncResult<SourceControlRepositoryInfo, Error>>(
  AsyncResult.failure<SourceControlRepositoryInfo, Error>(Cause.fail(unavailable)),
);

export const sourceControlEnvironment = {
  discovery: (_target: { readonly environmentId: EnvironmentId; readonly input: Record<string, never> }) =>
    EMPTY_DISCOVERY,
  repository: (_target: {
    readonly environmentId: EnvironmentId;
    readonly input: { readonly provider: SourceControlProviderKind; readonly repository: string };
  }) => FAILING_REPOSITORY,
  cloneRepository: {
    label: "source-control:clone-repository",
    run: async () => AsyncResult.failure(Cause.fail(unavailable)),
  } satisfies AtomCommand<
    { readonly environmentId: EnvironmentId; readonly input: unknown },
    { readonly cwd: string },
    Error
  >,
  startProjectClone: {
    label: "source-control:start-project-clone",
    run: async () => AsyncResult.failure(Cause.fail(unavailable)),
  } satisfies AtomCommand<
    { readonly environmentId: EnvironmentId; readonly input: unknown },
    { readonly projectId: ProjectId },
    Error
  >,
} as const;
