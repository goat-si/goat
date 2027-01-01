import { webT, type WebLocale } from "../../i18n/index.ts";
import {
  COMPOSER_LANE_STYLE,
  COMPOSER_LINK_BUTTON_CLASS,
  COMPOSER_LINK_BUTTON_STYLE,
  type RecoveredQueuedEdit,
} from "./queuedEditController.tsx";

export function QueuedEditStatusBars({
  editing,
  recovered,
  viewId,
  locale,
  onCancel,
  onRestore,
  onDismiss,
}: {
  readonly editing: boolean;
  readonly recovered: RecoveredQueuedEdit | null;
  readonly viewId: string | null;
  readonly locale: WebLocale;
  readonly onCancel: () => void;
  readonly onRestore: () => void;
  readonly onDismiss: () => void;
}) {
  const showRecovery = recovered !== null && recovered[0] === viewId;
  if (!editing && !showRecovery) return null;
  return (
    <>
      {editing && (
        <div data-volatile-composer-edit="" data-composer-lane="" style={COMPOSER_LANE_STYLE}>
          {webT("thread.editingQueued", undefined, locale)} ·{" "}
          <button
            type="button"
            aria-label={webT("thread.cancelEditing", undefined, locale)}
            onClick={onCancel}
            className={COMPOSER_LINK_BUTTON_CLASS}
            style={COMPOSER_LINK_BUTTON_STYLE}
          >
            {webT("thread.cancel", undefined, locale)}
          </button>
        </div>
      )}
      {showRecovery && (
        <div role="status" data-queued-edit-recovery="" data-composer-lane="" style={COMPOSER_LANE_STYLE}>
          {webT("composer.queued.revisionConflict", undefined, locale)} ·{" "}
          <button
            type="button"
            data-queued-edit-restore=""
            onClick={onRestore}
            className={COMPOSER_LINK_BUTTON_CLASS}
            style={COMPOSER_LINK_BUTTON_STYLE}
          >
            {webT("sidebar.deleted.restore", undefined, locale)}
          </button>{" "}
          ·{" "}
          <button
            type="button"
            onClick={onDismiss}
            className={COMPOSER_LINK_BUTTON_CLASS}
            style={COMPOSER_LINK_BUTTON_STYLE}
          >
            {webT("thread.dismiss", undefined, locale)}
          </button>
        </div>
      )}
    </>
  );
}

export default QueuedEditStatusBars;
