// Part 10: shows first run J0 over the app while this machine has not confirmed its owner name and machine name,
// and the same card as an editor when the account menu or Settings › Account asks for it. Nothing shows on a host
// without host_status.machineIdentity, on a phone (the host refuses its identity commands), or while Pen is not
// running here (nothing could be saved).
import { useState, useSyncExternalStore } from "react";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { WelcomePopup } from "./WelcomePopup.tsx";
import { useMachineIdentity } from "../identity/machineIdentity.ts";
import { OnboardingIdentity } from "./OnboardingIdentity.tsx";

import { closeReplay, readEditor, readReplay, setEditorOpen, subscribeEditor } from "./identityEditorStore.ts";
export { openIdentityEditor, openWelcomeReplay } from "./identityEditorStore.ts";

export function FirstRunIdentityGate({ onHome = () => {} }: { readonly onHome?: () => void }) {
  const { state, save } = useMachineIdentity();
  const editing = useSyncExternalStore(subscribeEditor, readEditor, readEditor);
  const replay = useSyncExternalStore(subscribeEditor, readReplay, readReplay);
  const client = useOptionalHostClient();
  const [initialFresh, setInitialFresh] = useState<boolean | null>(null);
  const identity = state.status === "ready" && state.identity.machineName != null ? state.identity : null;
  // Capture the first host identity: saving it during welcome must not close the remaining steps.
  if (initialFresh === null && identity) setInitialFresh(identity.needsConfirmation);
  const fresh = initialFresh ?? identity?.needsConfirmation ?? false;
  if (client && (replay || (fresh && identity))) return <WelcomePopup client={client} identity={identity} replay={replay} onHome={onHome}
    onClose={() => { setInitialFresh(false); closeReplay(); }}
    save={async (input) => { const result = await save(input); return result.ok ? { ok: true } : result; }} />;
  if (!identity) return null;
  const mode = editing ? "edit" : null;
  if (mode === null) return null;
  return (
    <div
      data-identity-overlay=""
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
