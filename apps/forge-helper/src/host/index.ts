import * as Layer from "effect/Layer";
import { SourceControlHost } from "../../../../packages/v1/source-control-core/src/server/SourceControlHost.ts";
import { makeGit } from "./git.ts";
import { sharedProcess } from "./process.ts";
import { makeSettings, type SettingsProvider } from "./settings.ts";

/** Instantiate once per helper generation. Supply HostRequestContext on each request fiber. */
export function makeHost(provider: SettingsProvider) {
  const process = sharedProcess;
  return SourceControlHost.of({ settings: makeSettings(provider), process, git: makeGit(process) });
}
export function hostLayer(provider: SettingsProvider) { return Layer.succeed(SourceControlHost, makeHost(provider)); }
export { HostRequestContext, makeSettings, normalizeDestination } from "./settings.ts";
export type { RequestContext, RequestCredential, SettingsProvider } from "./settings.ts";
export { makeProcess, processEnvironment } from "./process.ts";
export { makeGit } from "./git.ts";
export { makeHttpClient, httpLayer } from "./http.ts";
