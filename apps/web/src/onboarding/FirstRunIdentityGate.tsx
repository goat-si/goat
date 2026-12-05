// Part 10: shows first run J0 over the app while this machine has not confirmed its owner name and machine name,
// and the same card as an editor when the account menu or Settings › Account asks for it. Nothing shows on a host
// without host_status.machineIdentity, on a phone (the host refuses its identity commands), or while Pen is not
// running here (nothing could be saved).
import { useSyncExternalStore } from "react";
import { useMachineIdentity } from "../identity/machineIdentity.ts";
import { OnboardingIdentity } from "./OnboardingIdentity.tsx";

let editorOpen = false;
const editorListeners = new Set<() => void>();
function setEditorOpen(next: boolean) {
  if (editorOpen === next) return;
  editorOpen = next;
  for (const listener of [...editorListeners]) listener();
}

/** Opens the owner and machine name editor (account menu pencil, Settings › Account). */
export function openIdentityEditor(): void {
  setEditorOpen(true);
}

function subscribeEditor(listener: () => void) {
  editorListeners.add(listener);
  return () => { editorListeners.delete(listener); };
}
const readEditor = () => editorOpen;

export function FirstRunIdentityGate() {
  const { state, save } = useMachineIdentity();
  const editing = useSyncExternalStore(subscribeEditor, readEditor, readEditor);
  if (state.status !== "ready" || state.identity.machineName == null) return null;
  const identity = state.identity;
  const mode = identity.needsConfirmation ? "first_run" : editing ? "edit" : null;
  if (mode === null) return null;
  return (
    <div
      data-identity-overlay=""
      onKeyDown={(e) => {
        if (e.key === "Escape" && mode === "edit") setEditorOpen(false);
      }}
      style={{
        position: "fixed",
        inset: 0,
        zIndex: 1000,
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
        padding: 24,
        backgroundColor: "var(--goat2-backdrop-scrim, rgba(16, 16, 18, 0.32))",
      }}
    >
      <OnboardingIdentity
        key={mode}
        identity={identity}
        mode={mode}
        onSave={async (input) => {
          const result = await save(input);
          if (result.ok) setEditorOpen(false);
          return result.ok ? { ok: true } : result;
        }}
        onCancel={mode === "edit" ? () => setEditorOpen(false) : undefined}
      />
    </div>
  );
}
