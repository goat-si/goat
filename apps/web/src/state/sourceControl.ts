// Adapted bridge for v1 state/sourceControl.ts @ 916b5ccc1b2; clone requests are kept only in memory.
import type { EnvironmentId, ProjectId, SourceControlDiscoveryResult, SourceControlProviderKind, SourceControlRepositoryInfo } from "@goat2/contracts";
import type { SourceControlCloneProtocol } from "@goat2/contracts-rs";
import type { AtomCommand } from "~/lib/atomCommands.ts";
import * as Cause from "effect/Cause";
import { AsyncResult, Atom } from "effect/reactivity";
import { currentPalettePort } from "../palette/palettePort";
import { formatCloneFailureMessage } from "../projectCloneFormatting";
import { findHostProjectClone } from "./projectClones";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { webT } from "../i18n/index.ts";

export const REMOTE_PROJECT_CLONE_SUPPORTED: boolean = true;
/** Lane RP: cloning runs on this machine's host only; Add project on another machine offers its folders (browse, new
 * folder) until clone travels there too, so the palette hides the clone sources for that machine. */
export function projectCloneSupportedIn(environmentId: EnvironmentId): boolean {
  return environmentId === GOAT2_ENVIRONMENT_ID;
}
const unavailable = () => new Error(webT("appError.cloneUnsupported"));
const EMPTY_DISCOVERY = Atom.make<AsyncResult.AsyncResult<SourceControlDiscoveryResult, Error>>(AsyncResult.initial(false));
const FAILING_REPOSITORY = Atom.make((): AsyncResult.AsyncResult<SourceControlRepositoryInfo, Error> => AsyncResult.failure<SourceControlRepositoryInfo, Error>(Cause.fail(unavailable())));
type CloneInput = { readonly projectId?: ProjectId; readonly createdAt?: string; readonly remoteUrl?: string; readonly destinationPath: string; readonly title?: string; readonly protocol?: SourceControlCloneProtocol };
type Request = { readonly remoteUrl: string; readonly destinationPath: string; readonly title?: string; readonly protocol?: SourceControlCloneProtocol };
export const MAX_CLONE_REQUESTS = 64;
const requests = new Map<string, Request>();
async function start(input: CloneInput) {
  const port = currentPalettePort();
  if (!port?.cloneProject || !input.remoteUrl) throw unavailable();
  const request: Request = { remoteUrl: input.remoteUrl, destinationPath: input.destinationPath, ...(input.title ? { title: input.title } : {}), ...(input.protocol ? { protocol: input.protocol } : {}) };
  const result = await port.cloneProject(request);
  if (!result.ok) throw new Error(formatCloneFailureMessage(result.reason, result.error));
  requests.delete(result.cloneId);
  requests.set(result.cloneId, request);
  while (requests.size > MAX_CLONE_REQUESTS) {
    const oldest = requests.keys().next().value;
    if (oldest === undefined) break;
    requests.delete(oldest);
  }
  return { projectId: result.cloneId as ProjectId, cloneId: result.cloneId, cwd: input.destinationPath };
}
function command<I, O>(label: string, action: (input: I) => Promise<O>): AtomCommand<{ readonly environmentId: EnvironmentId; readonly input: I }, O, Error> {
  return { label, run: async (_registry, { input }) => { try { return AsyncResult.success(await action(input)); } catch (error) { return AsyncResult.failure(Cause.fail(error instanceof Error ? error : new Error(String(error)))); } } };
}
export const sourceControlEnvironment = {
  discovery: (_target: { readonly environmentId: EnvironmentId; readonly input: Record<string, never> }) => EMPTY_DISCOVERY,
  repository: (_target: { readonly environmentId: EnvironmentId; readonly input: { readonly provider: SourceControlProviderKind; readonly repository: string } }) => FAILING_REPOSITORY,
  cloneRepository: command("source-control:clone-repository", start),
  startProjectClone: command("source-control:start-project-clone", start),
  cancelProjectClone: command("source-control:cancel-project-clone", async (input: { readonly projectId: ProjectId }) => {
    const cloneId = findHostProjectClone(input.projectId)?.cloneId ?? input.projectId;
    const cancel = currentPalettePort()?.cancelProjectClone;
    if (!cancel) throw unavailable();
    const result = await cancel(cloneId);
    if (!result.ok) throw new Error(result.error);
    return { applied: result.applied };
  }),
  retryProjectClone: command("source-control:retry-project-clone", async (input: { readonly projectId: ProjectId }) => {
    const snapshot = findHostProjectClone(input.projectId);
    const request = requests.get(snapshot?.cloneId ?? input.projectId) ?? (snapshot && { remoteUrl: snapshot.remoteUrl, destinationPath: snapshot.destinationPath });
    if (!request) throw new Error(webT("appError.cloneRequestGone"));
    return start(request);
  }),
} as const;
