// Part 10 #2b (PRD part10 identity.md J2 "코드로 들어가기" and J3, index.md done condition 2): this machine, alone in
// its fleet, finds another GOAT machine on the tailnet (tailnet_peers_list) and joins it with the six-digit code both
// screens show (code_join_start / code_join_finish, Pen v1.10 code join): no account, no relay. The other machine's
// person allows it in its dock (CodeJoinDock). Shown over the app once first run named this machine, while it is the
// only machine in its fleet and a GOAT machine answers on the tailnet, or another computer is on it (its GOAT answers once
// its person opens Add a machine, docs/design/pen-lan-off.md rule 4); "Use this Mac on its own" puts it away for good
// on this computer. Nothing shows on a host without host_status.codeJoin and tailnetPeers.
import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { TailnetPeer } from "@goat2/contracts-rs";
import { useAddMachine } from "../fleet/useAddMachine.tsx";
import { dispatchToMachine } from "../fleet/dispatchToMachine.ts";
import { useOptionalFleetFeed } from "../fleet/fleetFeedStore.ts";
import { onlineFleetMachineForPenNode } from "../fleet/joinedMachine.ts";
import type { HostClient } from "../host/client";
import { useOptionalHostClient } from "../host/HostProvider";
import { useWebT } from "../i18n/index.ts";
import { useMachineIdentity } from "../identity/machineIdentity.ts";
import { readWelcomeOpen, subscribeEditor } from "./identityEditorStore.ts";
import { deferredSurface } from "../deferredSurface.ts";
import { DeferredLoadFailedToast } from "../DeferredLoadFailed.tsx";
import type { DiscoveredPeer, UnreachablePeer } from "./OnboardingJoinPeer.tsx";
import { cardSurfaceStyle, eyebrowStyle, headingStyle, headerStackStyle, primaryButtonStyle, secondaryButtonStyle, subtitleStyle } from "./onboardingStyles.ts";
import { attachModalFocusTrap } from "../ui-state/modalFocusTrap.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";

const DeferredOnboardingJoinPeer = deferredSurface(
  () => import("./OnboardingJoinPeer.tsx").then((m) => m.OnboardingJoinPeer),
  { failed: ({ retry, onBack }) => <DeferredLoadFailedToast retry={retry} onCancel={onBack} /> },
);
const DeferredOnboardingSasVerify = deferredSurface(
  () => import("./OnboardingSasVerify.tsx").then((m) => m.OnboardingSasVerify),
  { failed: ({ retry, onMismatch }) => <DeferredLoadFailedToast retry={retry} onCancel={onMismatch} /> },
);

export const CODE_JOIN_DISMISSED_KEY = "goat2.codeJoin.dismissed";

/** What the gate offers (docs/design/pen-lan-off.md rule 4): a GOAT machine that answers, and a computer whose GOAT may
 * answer once its person opens Add a machine (macOS, Linux) or that never takes a code join (Windows, said so). Phones
 * and devices of unknown kind are left out, so they never bring the gate up. */
function offerable(peer: TailnetPeer): boolean {
  if (peer.fleetNodeId) return false;
  return peer.goat || peer.os === "macos" || peer.os === "linux" || peer.os === "windows";
}

function readDismissed(): boolean {
  try {
    return globalThis.localStorage?.getItem(CODE_JOIN_DISMISSED_KEY) === "1";
  } catch {
    return false;
  }
}

type CapabilityStore = { readonly subscribe: (cb: () => void) => () => void; readonly get: () => boolean };
const capabilityStores = new WeakMap<HostClient, Record<string, CapabilityStore>>();
const NONE: CapabilityStore = { subscribe: () => () => {}, get: () => false };

/** host_status.codeJoin / tailnetPeers as an external store per client (as useAddMachine reads sshConnect). */
function capabilityStore(client: HostClient, field: "codeJoin" | "tailnetPeers"): CapabilityStore {
  const byField = capabilityStores.get(client) ?? {};
  capabilityStores.set(client, byField);
  const existing = byField[field];
  if (existing) return existing;
  let enabled = false;
  const store: CapabilityStore = {
    subscribe: (cb) => {
      const watch = field === "codeJoin" ? client.watchCodeJoinCapability.bind(client) : client.watchTailnetPeersCapability.bind(client);
      return watch((value) => {
        enabled = value === true;
        cb();
      });
    },
    get: () => enabled,
  };
  byField[field] = store;
  return store;
}

function useCapability(client: HostClient | null, field: "codeJoin" | "tailnetPeers"): boolean {
  const store = client ? capabilityStore(client, field) : NONE;
  return useSyncExternalStore(store.subscribe, store.get, store.get);
}

// peerNodeId: the Pen node id code_join_start named for the machine joined through; the first-thread action follows it,
// never the name Tailscale found the machine under (issue 5550).
type Phase =
  | { readonly kind: "list" }
  | { readonly kind: "code"; readonly joinId: string; readonly code: string; readonly peerName: string; readonly peerNodeId: string }
  | { readonly kind: "waiting"; readonly joinId: string; readonly code: string; readonly peerName: string; readonly peerNodeId: string }
  | { readonly kind: "joined"; readonly peerName: string; readonly peerNodeId: string };

/** The overlay itself takes the focus: it comes up unasked, and a key meant for the page must not press one of its buttons. */
function holdFocus(overlay: HTMLDivElement | null) {
  if (overlay === null) return undefined;
  const release = attachModalFocusTrap(overlay);
  overlay.focus();
  return release;
}

function CodeJoinGateImpl() {
  const webT = useWebT();
  const client = useOptionalHostClient();
  const fleetFeed = useOptionalFleetFeed();
  const { state, refresh } = useMachineIdentity();
  const codeJoin = useCapability(client, "codeJoin");
  const tailnet = useCapability(client, "tailnetPeers");
  // A computer that does not answer a code join yet can still be added over SSH at its tailnet address (P0 20261209.1).
  // Once it joins, this Mac is no longer alone: the gate goes away (the dialog stays to say the machine joined).
  const addMachine = useAddMachine({ onJoined: () => setJoined(true) });
  const [dismissed, setDismissed] = useState(readDismissed);
  const [joined, setJoined] = useState(false);
  const [peers, setPeers] = useState<ReadonlyArray<TailnetPeer> | null>(null);
  const [scanning, setScanning] = useState(false);
  const [round, setRound] = useState(0);
  const [connecting, setConnecting] = useState<string | null>(null);
  const [phase, setPhase] = useState<Phase>({ kind: "list" });
  const [notice, setNotice] = useState<string | null>(null);
  const activeJoinIdRef = useRef<string | null>(null);
  const welcomeOpen = useSyncExternalStore(subscribeEditor, readWelcomeOpen, readWelcomeOpen);
  const alone =
    state.status === "ready" &&
    !state.identity.needsConfirmation &&
    state.identity.account === "anonymous" &&
    state.identity.machines <= 1 &&
    state.identity.machineName != null;
  const activeFlow = phase.kind !== "list";
  const eligible = client !== null && (activeFlow || (codeJoin && tailnet && alone && !dismissed && !joined && !welcomeOpen));
  // ratchet-allow react-effect-hooks -- Reads the tailnet when this machine becomes eligible to join another and on every rescan (a host command, not render state); the last list stays on screen meanwhile (slice 2b review r1).
  useEffect(() => {
    if (!eligible || client === null) return;
    let live = true;
    void DeferredOnboardingJoinPeer.preload().catch(() => undefined);
    void DeferredOnboardingSasVerify.preload().catch(() => undefined);
    setScanning(true);
    void client.tailnetPeersList().then((answer) => {
      if (!live) return;
      setScanning(false);
      setPeers(answer.ok ? answer.value.peers.filter(offerable) : []);
    });
    return () => {
      live = false;
    };
  }, [eligible, client, round]);
  // ratchet-allow react-effect-hooks -- Cancels an in-flight join only when the gate unmounts or becomes ineligible, never on rescan ticks.
  useEffect(() => {
    if (!eligible || client === null) return;
    return () => {
      const pendingJoinId = activeJoinIdRef.current;
      if (pendingJoinId !== null) {
        activeJoinIdRef.current = null;
        void client.codeJoinFinish(pendingJoinId, false);
      }
    };
  }, [eligible, client]);
  // ratchet-allow react-effect-hooks -- Reads the tailnet again every 30 s while no GOAT machine answered, so a Home that starts later (or opens Add a machine) is still offered.
  useEffect(() => {
    if (!eligible || peers === null || peers.some((peer) => peer.goat)) return;
    const timer = setTimeout(() => setRound((n) => n + 1), 30_000);
    return () => clearTimeout(timer);
  }, [eligible, peers]);
  // Runs again with each step, because the button that had the focus is gone or disabled then.
  const keepFocus = useCallback(
    (card: HTMLDivElement | null) => {
      const overlay = card?.parentElement;
      const active = document.activeElement;
      if (overlay && (active === null || active === document.body || overlay.contains(active))) overlay.focus();
    },
    // oxlint-disable-next-line react-hooks/exhaustive-deps -- The step is what makes it run again.
    [phase.kind, connecting],
  );
  // The Add a machine dialog this gate opened outlives it: once its machine joins, this Mac is no longer alone and the
  // gate goes away, but the dialog still says the machine joined.
  if (!eligible || client === null || peers === null) return <>{null}{addMachine.dialog}</>;
  if (peers.length === 0 && phase.kind === "list") return <>{null}{addMachine.dialog}</>;

  const dismiss = () => {
    try {
      globalThis.localStorage?.setItem(CODE_JOIN_DISMISSED_KEY, "1");
    } catch {
      // Private mode: put away for this window only.
    }
    setDismissed(true);
  };
  const discovered: ReadonlyArray<DiscoveredPeer> = peers.filter((peer) => peer.goat).map((peer) => ({
    id: peer.address,
    name: peer.name,
    source: "tailnet",
    online: true,
    addressHint: peer.address,
  }));
  const unreachable: ReadonlyArray<UnreachablePeer> = peers
    .filter((peer) => !peer.goat)
    .map((peer) => ({ id: peer.address, name: peer.name, windows: peer.os === "windows" }));
  const connect = async (peer: DiscoveredPeer) => {
    setNotice(null);
    setConnecting(peer.id);
    const started = await client.codeJoinStart({ address: peer.id });
    setConnecting(null);
    if (!started.ok) {
      setNotice(webT("onboarding.j3.failed", { message: started.message }));
      return;
    }
    activeJoinIdRef.current = started.value.joinId;
    setPhase({ kind: "code", joinId: started.value.joinId, code: started.value.code, peerName: peer.name, peerNodeId: started.value.nodeId });
  };
  const confirm = async () => {
    if (phase.kind !== "code") return;
    const { joinId, peerName, peerNodeId } = phase;
    activeJoinIdRef.current = joinId;
    setPhase({ ...phase, kind: "waiting" });
    const done = await client.codeJoinFinish(joinId, true);
    if (activeJoinIdRef.current !== joinId) return;
    activeJoinIdRef.current = null;
    if (done.ok && done.value.outcome === "joined") {
      setJoined(true);
      setPhase({ kind: "joined", peerName, peerNodeId });
      void refresh();
      return;
    }
    setPhase({ kind: "list" });
    if (!done.ok) {
      setNotice(webT("onboarding.j3.failed", { message: done.message }));
    } else if (done.value.outcome === "declined") {
      setNotice(webT("onboarding.j3.declined", { peerName }));
    } else if (done.value.outcome === "expired") {
      setNotice(webT("onboarding.j3.expired", { peerName }));
    } else if (done.value.outcome === "failed") {
      setNotice(webT("onboarding.j3.failed", { message: done.value.message ?? "" }));
    }
  };
  const cancelWaiting = () => {
    if (phase.kind !== "waiting") return;
    activeJoinIdRef.current = null;
    // The confirm still waiting on the host ends as cancelled; this machine's person sees the list again at once.
    void client.codeJoinFinish(phase.joinId, false);
    setPhase({ kind: "list" });
  };
  const mismatch = () => {
    if (phase.kind !== "code") return;
    activeJoinIdRef.current = null;
    void client.codeJoinFinish(phase.joinId, false);
    setPhase({ kind: "list" });
  };

  const title =
    phase.kind === "list" ? webT("onboarding.j2.title")
    : phase.kind === "joined" ? webT("fleet.add.joined", { name: phase.peerName })
    : webT("onboarding.j3.title");

  // Same two slots on every render (overlay, dialog), so the dialog keeps its state when the overlay goes away.
  return (
    <>
    <div
      ref={holdFocus}
      role="dialog"
      aria-modal="true"
      aria-label={title}
      data-code-join-overlay=""
      tabIndex={-1}
      onKeyDown={(event) => {
        // An Escape that ends an IME composition (CJK) belongs to the composition, never to the dialog (issue 5566).
        if (event.key === "Escape" && !isImeComposingEvent(event) && !event.defaultPrevented && phase.kind === "list" && connecting === null) {
          event.preventDefault();
          dismiss();
        }
      }}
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
        backgroundColor: "var(--goat2-backdrop-scrim)",
        outline: "none",
      }}
    >
      <div ref={keepFocus} style={{ margin: "auto", width: "100%", maxWidth: 480 }}>
      {phase.kind === "list" ? (
        <DeferredOnboardingJoinPeer
          peers={discovered}
          unreachable={unreachable}
          scanning={scanning}
          connectingPeerId={connecting}
          onRescan={() => setRound((n) => n + 1)}
          onSshPeer={addMachine.sshAvailable ? (peer) => addMachine.openWithTarget(peer.id) : undefined}
          subtitle={webT("onboarding.j2.tailnetSubtitle")}
          backLabel={webT("onboarding.j2.standalone")}
          notice={notice}
          onConnectPeer={(peer) => void connect(peer)}
          onBack={dismiss}
        />
      ) : phase.kind === "joined" ? (() => {
        const joinedPeer = phase.peerName;
        const fleetMatch = onlineFleetMachineForPenNode(fleetFeed, phase.peerNodeId);
        return (
          <section data-code-join-joined="" style={cardSurfaceStyle}>
            <header style={headerStackStyle}>
              <p style={eyebrowStyle}>{webT("onboarding.eyebrow")}</p>
              <h2 style={headingStyle}>{webT("fleet.add.joined", { name: joinedPeer })}</h2>
              <p style={subtitleStyle}>{webT("fleet.add.pen.joinedSubtitle")}</p>
            </header>
            <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
              {fleetMatch ? (
                <>
                  <button
                    type="button"
                    style={secondaryButtonStyle}
                    onClick={() => setPhase({ kind: "list" })}
                  >
                    {webT("fleet.add.done")}
                  </button>
                  <button
                    type="button"
                    data-code-join-dispatch={fleetMatch.nodeId}
                    style={primaryButtonStyle}
                    onClick={() => {
                      setPhase({ kind: "list" });
                      dispatchToMachine(fleetMatch, { client });
                    }}
                  >
                    {webT("fleet.add.startThreadOn", { name: fleetMatch.name || joinedPeer })}
                  </button>
                </>
              ) : (
                <button
                  type="button"
                  style={primaryButtonStyle}
                  onClick={() => setPhase({ kind: "list" })}
                >
                  {webT("fleet.add.done")}
                </button>
              )}
            </div>
          </section>
        );
      })() : (
        <DeferredOnboardingSasVerify
          peerName={phase.peerName}
          sasCode={phase.code}
          busy={phase.kind === "waiting"}
          notice={phase.kind === "waiting" ? webT("onboarding.j3.waiting", { peerName: phase.peerName }) : null}
          onCancel={phase.kind === "waiting" ? cancelWaiting : undefined}
          onConfirm={() => void confirm()}
          onMismatch={mismatch}
        />
      )}
      </div>
    </div>
    {addMachine.dialog}
    </>
  );
}

export const CodeJoinGate = Object.assign(CodeJoinGateImpl, {
  preload: (): Promise<void> =>
    Promise.all([DeferredOnboardingJoinPeer.preload(), DeferredOnboardingSasVerify.preload()]).then(() => undefined, () => undefined),
});
