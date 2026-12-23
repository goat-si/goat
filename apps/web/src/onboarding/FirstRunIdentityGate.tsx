// Part 10: shows first run J0 over the app while this machine has not confirmed its owner name and machine name,
// and the same card as an editor when the account menu or Settings › Account asks for it. Nothing shows on a host
// without host_status.machineIdentity, on a phone (the host refuses its identity commands), or while Pen is not
// running here (nothing could be saved).
import { useState, useSyncExternalStore, type ComponentType } from "react";
import type { MachineIdentity } from "@goat2/contracts-rs";
import type { OnboardingIdentityProps } from "./OnboardingIdentity.tsx";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useMachineIdentity } from "../identity/machineIdentity.ts";
import { deferredSurface } from "../deferredSurface.ts";
import { DeferredLoadFailedToast } from "../DeferredLoadFailed.tsx";
import { readWelcomeDismissed, readWelcomeInProgress } from "./welcomeProgress.ts";

import { closeReplay, readEditor, readReplay, setEditorOpen, subscribeEditor } from "./identityEditorStore.ts";
export { openIdentityEditor, openWelcomeReplay } from "./identityEditorStore.ts";

// Perf-R6 entry split: the welcome flow and the identity editor show only on a first run, a replay or an edit, so each
// is its own chunk, fetched when the gate shows it; a chunk that did not load says so in a toast with a retry.
// Dismissing a failure closes the view as its own close or cancel would.
const WelcomePopup = deferredSurface(() => import("./WelcomePopup.tsx").then((m) => m.WelcomePopup), {
  failed: ({ retry, onClose }) => <DeferredLoadFailedToast retry={retry} onCancel={onClose} />,
});
// The editor's backdrop comes with its card, so the scrim never shows empty while the chunk loads.
function identityEditorOverlay(Editor: ComponentType<OnboardingIdentityProps>): ComponentType<OnboardingIdentityProps> {
  return function IdentityEditorOverlay(props: OnboardingIdentityProps) {
    return (
      <div
        data-identity-overlay=""
        style={{
          position: "fixed",
          inset: 0,
          zIndex: 1000,
          overflowY: "auto",
          display: "flex",
          alignItems: "flex-start",
          justifyContent: "center",
          padding: 24,
          boxSizing: "border-box",
          backgroundColor: "var(--goat2-backdrop-scrim, rgba(16, 16, 18, 0.32))",
        }}
      >
        <div style={{ margin: "auto", width: "100%", maxWidth: 480 }}>
          <Editor {...props} />
        </div>
      </div>
    );
  };
}
const IdentityEditorOverlay = deferredSurface(
  () => import("./OnboardingIdentity.tsx").then((m) => identityEditorOverlay(m.OnboardingIdentity)),
  { failed: ({ retry, onCancel }) => <DeferredLoadFailedToast retry={retry} onCancel={onCancel} /> },
);
/** Fetch the welcome flow and the identity editor ahead of use (the account menu opening, which offers both). Never
 * rejects: a failed fetch shows when the gate shows the view. */
export const prefetchFirstRunIdentityViews = (): Promise<void> =>
  Promise.all([WelcomePopup.preload(), IdentityEditorOverlay.preload()]).then(() => undefined, () => undefined);

export function FirstRunIdentityGate({ onHome = () => {} }: { readonly onHome?: () => void }) {
  const { state, save } = useMachineIdentity();
  const editing = useSyncExternalStore(subscribeEditor, readEditor, readEditor);
  const replay = useSyncExternalStore(subscribeEditor, readReplay, readReplay);
  const client = useOptionalHostClient();
  const [initialFresh, setInitialFresh] = useState<boolean | null>(null);
  const [lastIdentity, setLastIdentity] = useState<MachineIdentity | null>(null);
  const liveIdentity = state.status === "ready" && state.identity.machineName != null ? state.identity : null;
  if (liveIdentity !== null && liveIdentity !== lastIdentity) setLastIdentity(liveIdentity);
  const identity = liveIdentity ?? (initialFresh === true ? lastIdentity : null);
  // Capture the first host identity: saving it during welcome must not close the remaining steps.
  // Also resume an interrupted welcome when this browser had an in-progress onboarding session.
  // A welcome the person closed stays closed after a reload; only an explicit replay opens it again.
  if (initialFresh === null && liveIdentity) {
    setInitialFresh((liveIdentity.needsConfirmation || readWelcomeInProgress()) && !readWelcomeDismissed());
  }
  const fresh = initialFresh ?? liveIdentity?.needsConfirmation ?? false;
  if (client && (replay || (fresh && identity))) return <WelcomePopup client={client} identity={identity} replay={replay} onHome={onHome}
    onClose={() => { setInitialFresh(false); closeReplay(); }}
    save={async (input) => { const result = await save(input); return result.ok ? { ok: true } : result; }} />;
  if (!liveIdentity) return null;
  const mode = editing ? "edit" : null;
  if (mode === null) return null;
  return (
    <IdentityEditorOverlay
      key={mode}
      identity={liveIdentity}
      mode={mode}
      onSave={async (input) => {
        const result = await save(input);
        if (result.ok) setEditorOpen(false);
        return result.ok ? { ok: true } : result;
      }}
      onCancel={mode === "edit" ? () => setEditorOpen(false) : undefined}
    />
  );
}
