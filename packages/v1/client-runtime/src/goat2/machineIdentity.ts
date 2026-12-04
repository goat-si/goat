import * as Context from "effect/Context";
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
    readonly isBusyError: (error: unknown) => boolean;
    readonly newId?: () => string;
  }
>()("@goat/client-runtime/goat2/Goat2MachineIdentity") {}

export { remotePanelCapability, subscribeRemotePanelCapability, setRemotePanelCapability, clearRemotePanelCapability } from "./remotePanelCapability.ts";
