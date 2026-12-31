import type { ReactNode, Ref } from "react";
import { XIcon } from "../../components/solar/index.tsx";

/** The frame of the add and edit dialogs. A click beside it does not close it, so that typed text is not lost. */
export function VaultDialogFrame({ frameRef, title, description, closeLabel, busy, onClose, children }: {
  readonly frameRef: Ref<HTMLElement>;
  readonly title: string;
  readonly description: string;
  readonly closeLabel: string;
  readonly busy: boolean;
  readonly onClose: () => void;
  readonly children: ReactNode;
}) {
  return (
    <div className="goat2-modal-backdrop" style={{ zIndex: 1000 }}>
      <section ref={frameRef} role="dialog" aria-modal="true" aria-label={title} tabIndex={-1} className="goat2-modal-dialog" style={{ maxWidth: 560 }}>
        <div className="goat2-modal-header">
          <div style={{ flex: 1, minWidth: 0 }}>
            <h2 className="goat2-modal-title" style={{ overflowWrap: "anywhere" }}>{title}</h2>
            <p className="goat2-modal-description">{description}</p>
          </div>
          <button type="button" className="goat2-modal-close" aria-label={closeLabel} disabled={busy} onClick={onClose}>
            <XIcon aria-hidden="true" style={{ width: 16, height: 16 }} />
          </button>
        </div>
        {children}
      </section>
    </div>
  );
}
