import type { AddressInfo } from "node:net";
import * as Effect from "effect/Effect";
import { ChildProcessSpawner } from "effect/process";
import { DEFAULT_SERVER_SETTINGS, type ServerSettings } from "../../../../packages/v1/contracts/src/settings.ts";
import type { SourceControlProcessOutput } from "../../../../packages/v1/source-control-core/src/server/SourceControlHost.ts";

/** Full default server settings with only the source control hosts a test needs. */
export function settingsWith(sourceControlHosts: ServerSettings["sourceControlHosts"] = {}): ServerSettings {
  return { ...DEFAULT_SERVER_SETTINGS, sourceControlHosts };
}

/** The TCP port a test server listens on; fails the test for a pipe or a closed server. */
export function portOf(server: { address(): AddressInfo | string | null }): number {
  const address = server.address();
  if (address === null || typeof address === "string") throw new Error("test server is not listening on a TCP port");
  return address.port;
}

/** A successful process run that printed stdout. */
export function processSucceeded(stdout: string): Effect.Effect<SourceControlProcessOutput> {
  return Effect.succeed({ exitCode: ChildProcessSpawner.ExitCode(0), stdout, stderr: "", stdoutTruncated: false, stderrTruncated: false });
}
