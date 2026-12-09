import * as Context from "effect/Context";
import type { Goat2PenConnectionTarget } from "../connection/model.ts";
export class Goat2MachineIdentity extends Context.Service<
  Goat2MachineIdentity,
  {
    readonly completeMachineIdentity: (
      nodeId: string,
      identity: { environmentId: string; label: string },
    ) => Promise<void>;
    readonly noteMachineSession: (
      nodeId: string,
      phoneKeyRef: string,
      deviceId?: string,
    ) => Promise<void>;
    /**
     * The machine's push advertisement from its phone_hello (`push`), or null when it sends none. Called once per
     * accepted session; the mobile app keeps its native push token registered there. `entitlement` is a secret.
     */
    readonly notePushTarget?: (
      environmentId: string,
      phoneKeyRef: string,
      push: { readonly baseUrl: string; readonly accountId: string; readonly entitlement?: string } | null,
    ) => Promise<void>;
    /**
     * Optional Pen-aware HTTP fetch implementation for `http://pen.invalid/...` requests over the
     * mobile Pen HTTP tunnel. Falls back to `globalThis.fetch` only for non-placeholder URLs.
     */
    readonly fetchHttp?: (
      input: RequestInfo | URL,
      init: RequestInit | undefined,
      target: Goat2PenConnectionTarget,
    ) => Promise<Response>;
    readonly isBusyError: (error: unknown) => boolean;
    readonly newId?: () => string;
  }
>()("@goat/client-runtime/goat2/Goat2MachineIdentity") {}

export {
  remotePanelCapability,
  subscribeRemotePanelCapability,
  setRemotePanelCapability,
  clearRemotePanelCapability,
  remoteSideChatForkCapability,
  subscribeRemoteSideChatForkCapability,
  setRemoteSideChatForkCapability,
  clearRemoteSideChatForkCapability,
  remoteThreadCommandsCapability,
  subscribeRemoteThreadCommandsCapability,
  setRemoteThreadCommandsCapability,
  clearRemoteThreadCommandsCapability,
} from "./remotePanelCapability.ts";
