// Race-free permission polling controller for Settings > Computer use.
// Separates initial / explicit manual checks (which toggle the "Checking…" busy state)
// from silent 1500ms background polls so the "Check again" button never flickers.
import { readComputerUsePermissions, type ComputerUsePermissions } from "../host/computerUsePermissions.ts";
import type { CommandBody, CommandResult } from "../host/wire.ts";
import { watchVisiblePermissions } from "./PermissionsPage.tsx";

export interface PermissionCheckRequest {
  readonly showBusy: boolean;
  readonly force?: boolean;
}

export interface PermissionPollingController {
  readonly trigger: (opts: PermissionCheckRequest) => void;
  readonly stop: () => void;
}

export interface StartPermissionPollingOptions {
  readonly sendCommand: (body: CommandBody) => Promise<CommandResult>;
  readonly hasPermissions: () => boolean;
  readonly pollWhileUnfocused: () => boolean;
  readonly onResult: (result: ComputerUsePermissions | null) => void;
  readonly onError: () => void;
  readonly onBusyChange: (busy: boolean) => void;
  readonly win?: Window;
  readonly doc?: Document;
}

export function startComputerUsePermissionPolling(
  opts: StartPermissionPollingOptions,
): PermissionPollingController {
  let disposed = false;
  let inFlight = false;
  let isBusy = false;
  let hasRunInitial = false;
  let queuedBusy = false;
  let queuedSilent = false;

  const setBusy = (next: boolean) => {
    if (isBusy === next) return;
    isBusy = next;
    opts.onBusyChange(next);
  };

  const runCheck = ({ showBusy, force = false }: PermissionCheckRequest) => {
    if (disposed) return;
    if (inFlight) {
      if (showBusy) {
        queuedBusy = true;
        setBusy(true);
      } else if (force) {
        queuedSilent = true;
      }
      return;
    }
    inFlight = true;
    if (showBusy) setBusy(true);
    void readComputerUsePermissions(true, opts.sendCommand)
      .then((result) => {
        if (!disposed) opts.onResult(result);
      })
      .catch(() => {
        if (!disposed) opts.onError();
      })
      .finally(() => {
        inFlight = false;
        if (disposed) return;
        if (queuedBusy) {
          queuedBusy = false;
          queuedSilent = false;
          runCheck({ showBusy: true });
          return;
        }
        if (showBusy) setBusy(false);
        if (queuedSilent) {
          queuedSilent = false;
          runCheck({ showBusy: false });
        }
      });
  };

  const refresh = () => {
    const showInitialBusy = !hasRunInitial && !opts.hasPermissions();
    hasRunInitial = true;
    runCheck({ showBusy: showInitialBusy });
  };

  const stopWatch = watchVisiblePermissions(
    refresh,
    opts.win ?? window,
    opts.doc ?? document,
    opts.pollWhileUnfocused,
  );

  return {
    trigger: runCheck,
    stop: () => {
      disposed = true;
      queuedBusy = false;
      queuedSilent = false;
      stopWatch();
      setBusy(false);
    },
  };
}
