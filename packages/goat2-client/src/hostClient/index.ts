// The host client core (Part 3): the class chain every client shares and the platform port it runs on, kept out of
// index.ts so the barrel stays under the file-size ratchet.
export { HostClientCore } from "./core.ts";
export type { HostClientActions } from "./actions.ts";
export type { ClientSettingsPatch } from "./settings.ts";
export type { ProviderCommandBody } from "./forge.ts";
export type {
  HostClientOptions,
  HostClientPerfHook,
  HostClientPlatform,
  HostClientSendTrace,
  HostClientTransport,
  HostTimer,
} from "./platform.ts";
export type { CommandBody, CommandFrame, CommandType } from "../wire.ts";
export { hasRemoteThreadContextRecord } from "../composerContext.ts";
