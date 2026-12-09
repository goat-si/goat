// #4750: updates that waited because threads were working on their machine, and the person's explicit
// "Force update now", confirmed first because it may interrupt those threads.
import { useState } from "react";
import { useWebT } from "../../../../i18n/index.ts";
import { CircleAlertIcon } from "../../../components/solar";
import {
  AlertDialog,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogPopup,
  AlertDialogTitle,
} from "../../../components/ui/alert-dialog";
import { Button } from "../../../components/ui/button";
import type { RowProgressState } from "./updateEverything.logic.ts";

/** A row's "Waiting" status: how many threads work on its machine, or that it could not be read. */
export function WaitingStatus({ progress }: { readonly progress: RowProgressState }) {
  const t = useWebT();
  const threads = progress.waiting?.busyThreads;
  const label =
    progress.waiting?.reason === "activity_unknown"
      ? t("fleetUpdates.dialog.statusWaitingUnknown")
      : threads === undefined
        ? t("fleetUpdates.dialog.statusWaitingBusy")
        : t(threads === 1 ? "fleetUpdates.dialog.statusWaitingBusyOne" : "fleetUpdates.dialog.statusWaitingBusyOther", { count: threads });
  return (
    <span
      data-row-status="waiting"
      className="inline-flex shrink-0 items-center gap-1 text-xs font-medium text-warning-foreground"
    >
      <CircleAlertIcon className="size-3.5" aria-hidden />
      <span>{label}</span>
    </span>
  );
}

/** What a Force update now asks to run, and on which machines. */
export interface ForceRequest {
  readonly ids: ReadonlyArray<string>;
  readonly machines: ReadonlyArray<string>;
}

/** The dialog-wide line under the rows: how many updates wait, with Force update now for all of them. */
export function WaitingUpdatesBanner({
  request,
  disabled,
  onForce,
}: {
  readonly request: ForceRequest;
  readonly disabled: boolean;
  readonly onForce: (request: ForceRequest) => void;
}) {
  const t = useWebT();
  const count = request.ids.length;
  if (count === 0) return null;
  return (
    <div
      role="status"
      data-fleet-waiting=""
      className="flex items-center justify-between gap-3 rounded-lg border border-warning/40 bg-warning-surface px-3 py-2 text-xs text-warning-foreground"
    >
      <span>{t(count === 1 ? "fleetUpdates.dialog.waitingOne" : "fleetUpdates.dialog.waitingOther", { count })}</span>
      <Button
        type="button"
        size="xs"
        variant="outline"
        disabled={disabled}
        onClick={() => onForce(request)}
        data-fleet-force-all=""
      >
        {t("fleetUpdates.dialog.forceNow")}
      </Button>
    </div>
  );
}

/** Asks before a Force update now: threads on those machines may be interrupted. */
export function ForceUpdateConfirm({
  request,
  onCancel,
  onConfirm,
}: {
  readonly request: ForceRequest | null;
  readonly onCancel: () => void;
  readonly onConfirm: (request: ForceRequest) => void;
}) {
  const t = useWebT();
  // Keeps the last request while the dialog closes, so its words do not change mid-animation.
  const [shown, setShown] = useState<ForceRequest | null>(request);
  if (request !== null && request !== shown) setShown(request);
  const current = request ?? shown;
  const machines = current?.machines.join(", ") ?? "";
  const count = current?.ids.length ?? 0;
  return (
    <AlertDialog open={request !== null} onOpenChange={(open) => (open ? undefined : onCancel())}>
      <AlertDialogPopup data-fleet-force-confirm="">
        <AlertDialogHeader>
          <AlertDialogTitle>{t("fleetUpdates.dialog.forceTitle")}</AlertDialogTitle>
          <AlertDialogDescription>
            {t(count === 1 ? "fleetUpdates.dialog.forceDescriptionOne" : "fleetUpdates.dialog.forceDescriptionOther", { count, machines })}
          </AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <Button variant="outline" onClick={onCancel} data-fleet-force-cancel="">
            {t("fleetUpdates.dialog.cancel")}
          </Button>
          <Button
            variant="destructive"
            onClick={() => (current ? onConfirm(current) : undefined)}
            data-fleet-force-confirm-action=""
          >
            {t("fleetUpdates.dialog.forceConfirm")}
          </Button>
        </AlertDialogFooter>
      </AlertDialogPopup>
    </AlertDialog>
  );
}

