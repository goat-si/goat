import { IPC_CHANNELS } from "../ipcChannels.ts";
import type { DesktopPasskeyStateSnapshot } from "./types.ts";

export interface PasskeyIpcEvent {
  readonly sender: unknown;
  readonly senderFrame: unknown;
}

export interface PasskeyIpcMain<TEvent extends PasskeyIpcEvent = PasskeyIpcEvent> {
  handle(
    channel: string,
    listener: (event: TEvent, ...args: unknown[]) => unknown,
  ): void;
  removeHandler(channel: string): void;
}

export interface PasskeyBroadcastTarget {
  isDestroyed(): boolean;
  send(channel: string, state: DesktopPasskeyStateSnapshot): void;
}

export interface PasskeyBridgePort {
  getState(): DesktopPasskeyStateSnapshot;
  cancel(requestId?: string): { readonly cancelled: boolean };
  subscribe(listener: (state: DesktopPasskeyStateSnapshot) => void): () => void;
  dispose(): Promise<void> | void;
}

export interface InstallDesktopPasskeyIpcOptions<TEvent extends PasskeyIpcEvent = PasskeyIpcEvent> {
  readonly ipcMain: PasskeyIpcMain<TEvent>;
  readonly bridge: PasskeyBridgePort;
  readonly isTrustedInvoke: (event: TEvent) => boolean;
  readonly getBroadcastTargets: () => Iterable<PasskeyBroadcastTarget>;
  readonly onDispose?: () => void;
  readonly log?: (line: string) => void;
}

export interface DesktopPasskeyIpcController {
  /** Sends the current passkey bridge status and active prompt snapshot to a newly loaded renderer. */
  syncTarget(target: PasskeyBroadcastTarget): void;
  dispose(): Promise<void>;
}

const HANDLED_PASSKEY_CHANNELS = [
  IPC_CHANNELS.PASSKEY_GET_STATUS,
  IPC_CHANNELS.PASSKEY_CANCEL,
] as const;

export function installDesktopPasskeyIpc<TEvent extends PasskeyIpcEvent = PasskeyIpcEvent>(
  options: InstallDesktopPasskeyIpcOptions<TEvent>,
): DesktopPasskeyIpcController {
  const { ipcMain, bridge, isTrustedInvoke, getBroadcastTargets } = options;
  let disposed = false;
  let disposal: Promise<void> | undefined;

  const assertTrusted = (event: TEvent): void => {
    if (!isTrustedInvoke(event)) {
      throw new Error("Untrusted IPC sender.");
    }
  };

  ipcMain.handle(IPC_CHANNELS.PASSKEY_GET_STATUS, (event): DesktopPasskeyStateSnapshot => {
    assertTrusted(event);
    return bridge.getState();
  });

  ipcMain.handle(
    IPC_CHANNELS.PASSKEY_CANCEL,
    (event, payload: unknown): { readonly cancelled: boolean } => {
      assertTrusted(event);
      if (payload === undefined) {
        return bridge.cancel();
      }
      if (typeof payload !== "object" || payload === null || Array.isArray(payload)) {
        throw new Error("Invalid passkey cancel payload.");
      }
      const requestId = (payload as Record<string, unknown>)["requestId"];
      if (requestId !== undefined && (typeof requestId !== "string" || requestId.trim().length === 0)) {
        throw new Error("Invalid passkey requestId.");
      }
      return bridge.cancel(requestId?.trim());
    },
  );

  const sendStateToTarget = (
    target: PasskeyBroadcastTarget,
    state: DesktopPasskeyStateSnapshot,
  ): void => {
    try {
      if (target.isDestroyed()) return;
      target.send(IPC_CHANNELS.PASSKEY_STATE, state);
    } catch (error) {
      options.log?.(`passkeys: failed to broadcast state: ${String(error)}`);
    }
  };

  const unsubscribe = bridge.subscribe((state) => {
    if (disposed) return;
    for (const target of getBroadcastTargets()) {
      sendStateToTarget(target, state);
    }
  });

  return {
    syncTarget(target: PasskeyBroadcastTarget): void {
      if (disposed) return;
      sendStateToTarget(target, bridge.getState());
    },
    dispose(): Promise<void> {
      if (disposal) return disposal;
      disposed = true;
      unsubscribe();
      for (const channel of HANDLED_PASSKEY_CHANNELS) {
        ipcMain.removeHandler(channel);
      }
      options.onDispose?.();
      try {
        disposal = Promise.resolve(bridge.dispose());
      } catch (error) {
        disposal = Promise.reject(error);
      }
      return disposal;
    },
  };
}
