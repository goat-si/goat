import type { EnvironmentThreadShell, ThreadStructure } from "@goat2/client-runtime/state/shell";
import { threadSupportsProviderHandoff } from "@goat2/client-runtime/state/thread-workflows";
import type { OrchestrationV2ThreadProjection } from "@goat2/contracts";

type ThreadStartMarkers = Pick<
  EnvironmentThreadShell,
  "latestRun" | "latestUserMessageAt" | "runtime"
>;

function threadShellHasStarted(thread: ThreadStartMarkers | null | undefined): boolean {
  return Boolean(
    thread &&
    (thread.latestRun !== null || thread.latestUserMessageAt !== null || thread.runtime !== null),
  );
}

export function threadAllowsProviderSwitch(input: {
  readonly thread: ThreadStartMarkers | null | undefined;
  readonly projection: OrchestrationV2ThreadProjection | ThreadStructure | null | undefined;
  readonly providerHandoff?: boolean | undefined;
  readonly capabilities?: Record<string, unknown> | null | undefined;
}): boolean {
  if (input.providerHandoff === true || input.capabilities?.providerHandoff === true) {
    return true;
  }
  return input.projection != null
    ? threadSupportsProviderHandoff(input.projection)
    : !threadShellHasStarted(input.thread);
}
