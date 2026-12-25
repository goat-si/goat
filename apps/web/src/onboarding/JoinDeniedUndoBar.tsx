// After a denial: the way to take it back, while joinUndoStore.ts offers it.
import { formatRemaining } from "../auth/recoveryTime.ts";
import { useWebT } from "../i18n/index.ts";
import { closeJoinUndo, holdJoinUndo, releaseJoinUndo, undoJoinDenial, type DeniedUndo } from "./joinUndoStore.ts";
import { disabledStyle, dockCardStyle, secondaryButtonStyle, subtitleStyle } from "./onboardingStyles.ts";

/** A bar that goes away under the pointer (the dock moves into a dialog) hears no leave, so its time goes on from here. */
function releaseOnUnmount(node: HTMLElement | null) {
  const id = node?.dataset.joinUndo;
  return id === undefined ? undefined : () => releaseJoinUndo(id);
}

export function JoinDeniedUndoBar({ undo }: { readonly undo: DeniedUndo }) {
  const webT = useWebT();
  const { id, name } = undo.computer;
  const hold = () => holdJoinUndo(id);
  const release = () => releaseJoinUndo(id);
  const message =
    undo.state === "undone"
      ? webT("authGate.recovery.undone")
      : undo.state === "failed"
        ? webT("authGate.recovery.undoFailed")
        : undo.blockedForMs === null
          ? webT("authGate.recovery.undoBarPlain", { machine: name })
          : webT("authGate.recovery.undoBar", { machine: name, time: formatRemaining(webT, undo.blockedForMs, false) });
  return (
    <section
      ref={releaseOnUnmount}
      data-join-undo={id}
      data-state={undo.state}
      onPointerEnter={hold}
      onPointerLeave={(event) => (event.currentTarget.contains(document.activeElement) ? undefined : release())}
      onFocus={hold}
      onBlur={(event) => (event.currentTarget.matches(":hover") ? undefined : release())}
      style={{ ...dockCardStyle, display: "flex", flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12, padding: "12px 14px" }}
    >
      <p role={undo.state === "failed" ? "alert" : "status"} style={{ ...subtitleStyle, margin: 0, minWidth: 0, overflowWrap: "anywhere" }}>{message}</p>
      {undo.state === "undone" ? null : (
        <button
          type="button"
          data-join-undo-action={undo.state === "failed" ? "close" : "undo"}
          disabled={undo.state === "clearing"}
          onClick={() => (undo.state === "failed" ? closeJoinUndo(id) : void undoJoinDenial(undo.computer))}
          style={{ ...secondaryButtonStyle, flexShrink: 0, ...disabledStyle(undo.state === "clearing") }}
        >
          {webT(undo.state === "failed" ? "authGate.recovery.repDismiss" : "authGate.recovery.undo")}
        </button>
      )}
    </section>
  );
}
