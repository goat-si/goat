// Add a machine onboarding dialog: top-anchored 3-zone scrollable L3-Overlay with 3-tab IA
// (Pen 2 Desktop-to-Desktop | Tailscale 1-click & deduplicated fleet | SSH Advanced).
// GOAT 1 parity @ 916b5ccc1b2: ConnectionEnvironmentsSection.tsx:1496-1751 (SSH fields, Connect),
// HandoffReview.tsx:19-92 (trust review copy), SshPreflightChecklist / preflight.ts failure copy.
import { useEffect, useId, useRef, useState } from "react";
import type {
  LanConnectionsStatus,
  MachineInvite,
  MachineRef,
  SshConnectResult,
  SshHostList,
  TailnetPeer,
  TailscaleState,
} from "@goat2/contracts-rs";
import { useWebT } from "../i18n/index.ts";
import { useOptionalFleetFeed } from "./fleetFeedStore.ts";
import { onlineFleetMachineForPenNode } from "./joinedMachine.ts";
import type { TailscaleOffKey } from "../identity/tailscaleReach.ts";
import { isValidPenMachineName } from "../onboarding/machineSlug.ts";
import { Button } from "../providers/ui.tsx";
import { attachModalFocusTrap } from "../settings/memory/memoryPageHelpers.ts";
import { AddMachinePenTab } from "./addMachine/AddMachinePenTab.tsx";
import { AddMachineSshTab } from "./addMachine/AddMachineSshTab.tsx";
import { AddMachineTailscaleTab } from "./addMachine/AddMachineTailscaleTab.tsx";
import "./addMachine/addMachine.css";
import { CloseIcon } from "./addMachine/icons.tsx";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import {
  canUseCodeJoin,
  classifyJoinInput,
  resolveLinkedMembers,
  sshCandidate,
  type AddMachineAnswer,
  type AddMachineFleet,
  type AddMachineFleetMember,
  type AddMachineIdentityInfo,
  type AddMachinePort,
  type AddMachineTab,
  type CodeJoinPhase,
  type SshPhase,
} from "./addMachine/types.ts";

export type {
  AddMachineAnswer,
  AddMachineFleet,
  AddMachineFleetMember,
  AddMachineIdentityInfo,
  AddMachinePort,
  AddMachineTab,
};

/** How often an open dialog renews its lease; the host ends one not renewed for 10 minutes. */
export const LAN_LEASE_RENEW_MS = 60_000;

function newLeaseId(): string {
  const uuid = globalThis.crypto?.randomUUID?.();
  return uuid ?? `lease-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
}

function initialTabFor(port: AddMachinePort, initialTarget: string): AddMachineTab {
  if (initialTarget.trim() !== "") return "ssh";
  if (port.createInvite || port.joinInvite || port.codeJoinStart) return "pen";
  if (port.listTailnetPeers) return "tailscale";
  return "ssh";
}

export function AddMachineDialog({
  port,
  onClose,
  tailscaleOff = null,
  initialTarget = "",
  onJoined,
  onDispatchMachine,
  fleet,
  identity,
}: {
  readonly port: AddMachinePort;
  readonly onClose: () => void;
  /** Set while this machine has no account and Tailscale is off (PRD part10 done condition 2). */
  readonly tailscaleOff?: TailscaleOffKey | null;
  /** The host field filled in on open (opens directly on the SSH tab). */
  readonly initialTarget?: string;
  /** Called once a machine joined this fleet (before the person closes the dialog). */
  readonly onJoined?: (result?: SshConnectResult) => void;
  /** Optional 1-click dispatch CTA after a machine joins or on a linked online peer. */
  readonly onDispatchMachine?: ((machine: MachineRef) => void) | undefined;
  /** This fleet's machines: a tailnet device already in it opens that machine instead of connecting again. */
  readonly fleet?: AddMachineFleet | undefined;
  /** This machine's identity (fleet count + anonymous/account mode) to choose legal Pen 2 flows. */
  readonly identity?: AddMachineIdentityInfo | undefined;
}) {
  const webT = useWebT();
  const fleetFeed = useOptionalFleetFeed();
  const titleId = useId();
  const dialogRef = useRef<HTMLDivElement | null>(null);
  const [tab, setTab] = useState<AddMachineTab>(() => initialTabFor(port, initialTarget));
  const [hosts, setHosts] = useState<SshHostList["hosts"]>([]);
  const [tailnetStatus, setTailnetStatus] = useState<{
    readonly state: TailscaleState;
    readonly needsLogin: boolean;
  } | null>(null);
  const [tailnetError, setTailnetError] = useState<string | null>(null);
  const [tailnetPeers, setTailnetPeers] = useState<ReadonlyArray<TailnetPeer>>([]);
  const [tailnetLoading, setTailnetLoading] = useState(Boolean(port.listTailnetPeers));
  const [tailnetScanning, setTailnetScanning] = useState(false);
  const [guidedPeer, setGuidedPeer] = useState<TailnetPeer | null>(null);

  // SSH tab state (preserved across tab switches)
  const [target, setTarget] = useState(initialTarget);
  const [user, setUser] = useState("");
  const [portText, setPortText] = useState("");
  const [sshPhase, setSshPhase] = useState<SshPhase>({ kind: "form" });
  const [listRound, setListRound] = useState(0);

  // Pen 2 tab state (preserved across tab switches)
  const [invite, setInvite] = useState<MachineInvite | null>(null);
  const [inviteBusy, setInviteBusy] = useState(false);
  const [inviteError, setInviteError] = useState<string | null>(null);
  const [joinInput, setJoinInput] = useState("");
  const [joinName, setJoinName] = useState("");
  const [joinBusy, setJoinBusy] = useState(false);
  const [joinError, setJoinError] = useState<string | null>(null);
  const [joinSuccessMachines, setJoinSuccessMachines] = useState<number | null>(null);
  const [codeJoin, setCodeJoin] = useState<CodeJoinPhase>({ kind: "idle" });
  const activeCodeJoinRef = useRef<string | null>(null);

  // LAN lease & mount-once code-join canceler (P0-1: never cancel an active code join when `busy` changes).
  const [lease] = useState(() => port.lease);
  const [finishCodeJoin] = useState(() => port.codeJoinFinish);
  const [leased, setLeased] = useState(false);
  const [lanStatus, setLanStatus] = useState<LanConnectionsStatus | null>(null);
  // The machine a code join went through: its name for the confirmation, its Pen node id (code_join_start) for the
  // first-thread action, which never follows a name (issue 5550).
  const [joinedPeer, setJoinedPeer] = useState<{ readonly name: string; readonly penNodeId: string } | null>(null);

  // Single-flight guard for SSH connect so double-clicks cannot overlap.
  const sshInFlight = useRef(false);
  const hasPenTab = Boolean(port.createInvite || port.joinInvite || port.codeJoinStart);
  const hasTailscaleTab = Boolean(port.listTailnetPeers);
  const canCodeJoin = canUseCodeJoin(port, identity);
  const sshBusy = sshPhase.kind === "connecting";
  const busy = sshBusy || joinBusy || codeJoin.kind === "starting" || codeJoin.kind === "waiting";

  const tabs: ReadonlyArray<AddMachineTab> = [
    ...(hasPenTab ? (["pen"] as const) : []),
    ...(hasTailscaleTab ? (["tailscale"] as const) : []),
    "ssh",
  ];
  const activeTab: AddMachineTab = tabs.includes(tab) ? tab : (tabs[0] ?? "ssh");
  const linkedByAddress = resolveLinkedMembers(tailnetPeers, fleet, Boolean(port.createInvite));
  const unlinkedTailnetCount = tailnetPeers.filter((p) => !linkedByAddress.has(p.address)).length;

  // oxlint-disable-next-line goat/react-effect-budget -- Keep connections on this network open while the dialog is open (lan_lease) and cancel any pending code join only on unmount (P0-1).
  useEffect(() => {
    let live = true;
    let timer: ReturnType<typeof setInterval> | null = null;
    let releaseLease: (() => void) | null = null;
    if (lease) {
      const id = newLeaseId();
      let chain: Promise<unknown> = Promise.resolve();
      const send = (release: boolean) => {
        const next = chain.then(() => lease(id, release));
        chain = next.catch(() => undefined);
        return next;
      };
      const take = () => {
        void send(false).then((answer) => {
          if (!live) return;
          setLeased(answer.ok);
          if (answer.ok) setLanStatus(answer.value);
        }, () => undefined);
      };
      take();
      timer = setInterval(take, LAN_LEASE_RENEW_MS);
      releaseLease = () => {
        void send(true).catch(() => undefined);
      };
    }
    return () => {
      live = false;
      if (timer !== null) clearInterval(timer);
      releaseLease?.();
      const pendingJoinId = activeCodeJoinRef.current;
      if (pendingJoinId !== null && finishCodeJoin) {
        activeCodeJoinRef.current = null;
        void finishCodeJoin(pendingJoinId, false);
      }
    };
  }, [lease, finishCodeJoin]);

  // oxlint-disable-next-line goat/react-effect-budget -- Load the host's SSH host list and tailnet peers on open and rescan; cancel any pending code join on unmount.
  useEffect(() => {
    let live = true;
    void port.listHosts().then((answer) => {
      if (live && answer.ok) setHosts(answer.value.hosts);
    });
    if (port.listTailnetPeers) {
      setTailnetScanning(true);
      void port.listTailnetPeers().then((answer) => {
        if (!live) return;
        setTailnetLoading(false);
        setTailnetScanning(false);
        if (answer.ok) {
          setTailnetStatus({ state: answer.value.tailscale, needsLogin: answer.value.needsLogin === true });
          setTailnetError(null);
          setTailnetPeers(answer.value.peers.filter(sshCandidate));
        } else {
          setTailnetStatus(null);
          setTailnetError(answer.message);
          setTailnetPeers([]);
        }
      });
    }
    return () => {
      live = false;
    };
  }, [port, listRound]);

  // oxlint-disable-next-line goat/react-effect-budget -- Modal focus trap and Escape handling while the dialog is open.
  useEffect(() => {
    const detach = dialogRef.current ? attachModalFocusTrap(dialogRef.current) : undefined;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !isImeComposingEvent(event) && !busy) {
        event.preventDefault();
        onClose();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      detach?.();
    };
  }, [busy, onClose]);

  const runSsh = async (trustToken?: string, targetOverride?: string) => {
    if (sshInFlight.current) return;
    const t = (targetOverride ?? target).trim();
    if (t.length === 0) {
      setSshPhase({ kind: "form", error: webT("fleet.add.error.emptyHost") });
      return;
    }
    const portNumber = portText.trim() === "" ? undefined : Number(portText.trim());
    if (portNumber !== undefined && !(Number.isInteger(portNumber) && portNumber >= 1 && portNumber <= 65535)) {
      setSshPhase({ kind: "form", error: webT("fleet.add.error.port") });
      return;
    }
    setSshPhase({ kind: "connecting", approving: trustToken !== undefined });
    sshInFlight.current = true;
    const answer = await port
      .connect({
        target: t,
        ...(user.trim() ? { user: user.trim() } : {}),
        ...(portNumber !== undefined ? { port: portNumber } : {}),
        ...(trustToken !== undefined ? { trustToken } : {}),
      })
      .finally(() => {
        sshInFlight.current = false;
      });
    if (!answer.ok) {
      setSshPhase({ kind: "form", error: answer.message });
      return;
    }
    const result = answer.value;
    if (result.outcome === "needs_trust") setSshPhase({ kind: "review", result });
    else if (result.outcome === "connected") {
      setSshPhase({ kind: "connected", result });
      onJoined?.(result);
    } else setSshPhase({ kind: "failed", result });
  };

  const generateInvite = async () => {
    if (!port.createInvite || inviteBusy) return;
    setInviteBusy(true);
    setInviteError(null);
    const answer = await port.createInvite().finally(() => {
      setInviteBusy(false);
    });
    if (answer.ok) {
      setInvite(answer.value);
    } else {
      setInviteError(answer.message);
    }
  };

  const startCodeJoin = async (address: string, peerName: string, machineName?: string) => {
    if (!port.codeJoinStart || !canCodeJoin) return;
    setTab("pen");
    setJoinError(null);
    setCodeJoin({ kind: "starting", peerName });
    const started = await port.codeJoinStart({ address, ...(machineName ? { name: machineName } : {}) });
    if (!started.ok) {
      setCodeJoin({ kind: "error", message: started.message, peerAddress: address, peerName });
      return;
    }
    activeCodeJoinRef.current = started.value.joinId;
    setCodeJoin({ kind: "verify", joinId: started.value.joinId, code: started.value.code, peerName, peerNodeId: started.value.nodeId });
  };

  const confirmCodeJoin = async () => {
    if (codeJoin.kind !== "verify" || !port.codeJoinFinish) return;
    const { joinId, code, peerName, peerNodeId } = codeJoin;
    activeCodeJoinRef.current = joinId;
    setCodeJoin({ kind: "waiting", joinId, code, peerName, peerNodeId });
    const done = await port.codeJoinFinish(joinId, true);
    if (activeCodeJoinRef.current !== joinId) return;
    activeCodeJoinRef.current = null;
    if (done.ok && done.value.outcome === "joined") {
      setJoinedPeer({ name: peerName, penNodeId: peerNodeId });
      setCodeJoin({ kind: "joined", machines: done.value.machines ?? null });
      onJoined?.();
      return;
    }
    const message = !done.ok
      ? done.message
      : done.value.outcome === "declined"
        ? webT("onboarding.j3.declined", { peerName })
        : done.value.outcome === "expired"
          ? webT("onboarding.j3.expired", { peerName })
          : done.value.message ?? webT("fleet.add.failedGeneric");
    setCodeJoin({ kind: "error", message, peerName });
  };

  const cancelCodeJoin = () => {
    if ((codeJoin.kind === "verify" || codeJoin.kind === "waiting") && port.codeJoinFinish) {
      activeCodeJoinRef.current = null;
      void port.codeJoinFinish(codeJoin.joinId, false);
    }
    setCodeJoin({ kind: "idle" });
  };

  const submitJoinInput = async () => {
    const parsed = classifyJoinInput(joinInput);
    if (parsed.kind === "empty") return;
    const trimmedName = joinName.trim();
    if (trimmedName !== "" && !isValidPenMachineName(trimmedName)) {
      setJoinError(webT("onboarding.j0.machineInvalid"));
      return;
    }
    setJoinError(null);
    if (parsed.kind === "token") {
      if (!port.joinInvite || joinBusy || !identity || identity.machines > 1) return;
      setJoinBusy(true);
      const answer = await port
        .joinInvite({ token: parsed.token, ...(trimmedName !== "" ? { name: trimmedName } : {}) })
        .finally(() => {
          setJoinBusy(false);
        });
      if (!answer.ok) {
        setJoinError(answer.message);
        return;
      }
      setJoinSuccessMachines(answer.value.machines ?? 2);
      onJoined?.();
      return;
    }
    if (!canCodeJoin) {
      setJoinError(
        identity?.account === "account"
          ? webT("fleet.add.pen.accountRequiresInvite")
          : webT("fleet.add.pen.invalidTokenOnly"),
      );
      return;
    }
    await startCodeJoin(parsed.address, parsed.address, trimmedName !== "" ? trimmedName : undefined);
  };

  const connectOverSshFromPeer = (peer: TailnetPeer) => {
    setGuidedPeer(null);
    setTarget(peer.address);
    setTab("ssh");
    void runSsh(undefined, peer.address);
  };

  const handleSelectUnlinkedPeer = (peer: TailnetPeer) => {
    // 1. Anonymous solo machine + running GOAT peer: 1-click Pen 2 6-digit SAS code join.
    if (canCodeJoin && peer.goat) {
      void startCodeJoin(peer.address, peer.name);
      return;
    }
    // 2. Running GOAT peer or Windows peer when this host can mint a Pen 2 invite: guided Pen 2 invite panel (zero Windows OpenSSH pain).
    if (port.createInvite && (peer.goat || peer.os === "windows")) {
      setGuidedPeer(peer);
      if (!invite && !inviteBusy) {
        void generateInvite();
      }
      return;
    }
    // 3. Headless macOS/Linux peer (or legacy host without Pen invite): 1-click SSH connect (with Pen 2 fallback on failure).
    connectOverSshFromPeer(peer);
  };

  const forgetSavedHost = async (alias: string) => {
    if (!port.forget) return { ok: false, message: webT("fleet.add.failedGeneric") };
    const answer = await port.forget(alias);
    if (!answer.ok) return { ok: false, message: answer.message };
    setListRound((n) => n + 1);
    return { ok: true };
  };

  const switchToSsh = (prefill?: string) => {
    if (prefill) setTarget(prefill);
    setSshPhase({ kind: "form" });
    setTab("ssh");
  };

  const switchToPen = () => {
    setSshPhase({ kind: "form" });
    setTab("pen");
  };

  const onTabKeyDown = (event: React.KeyboardEvent<HTMLButtonElement>, index: number) => {
    if (isImeComposingEvent(event)) return;
    let nextIndex = index;
    if (event.key === "ArrowRight") nextIndex = (index + 1) % tabs.length;
    else if (event.key === "ArrowLeft") nextIndex = (index - 1 + tabs.length) % tabs.length;
    else if (event.key === "Home") nextIndex = 0;
    else if (event.key === "End") nextIndex = tabs.length - 1;
    else return;
    event.preventDefault();
    const next = tabs[nextIndex];
    if (next) {
      setTab(next);
      setGuidedPeer(null);
      dialogRef.current?.querySelector<HTMLButtonElement>(`[data-add-machine-tab="${next}"]`)?.focus();
    }
  };

  const title =
    activeTab === "ssh" && sshPhase.kind === "review"
      ? webT("fleet.add.trustTitle")
      : activeTab === "ssh" && sshPhase.kind === "failed"
        ? webT("fleet.add.failedTitle", { host: sshPhase.result.target })
        : webT("fleet.add.title");

  const showTabBar = tabs.length > 1 && !(activeTab === "ssh" && (sshPhase.kind === "review" || sshPhase.kind === "failed" || sshPhase.kind === "connected"));

  const renderFooter = () => {
    if (activeTab === "ssh") {
      if (sshPhase.kind === "review") {
        return (
          <div className="add-machine-footer">
            <Button onClick={() => setSshPhase({ kind: "form" })}>{webT("fleet.add.decline")}</Button>
            <Button primary onClick={() => void runSsh(sshPhase.result.trustToken)}>
              {webT("fleet.add.approve")}
            </Button>
          </div>
        );
      }
      if (sshPhase.kind === "failed") {
        return (
          <div className="add-machine-footer">
            <Button onClick={onClose}>{webT("fleet.add.close")}</Button>
            <Button primary onClick={() => setSshPhase({ kind: "form" })}>
              {webT("fleet.add.tryAgain")}
            </Button>
          </div>
        );
      }
      if (sshPhase.kind === "connected") {
        const connectedMachine = sshPhase.result.machine ?? null;
        return (
          <div className="add-machine-footer">
            {connectedMachine && onDispatchMachine ? (
              <>
                <Button onClick={onClose}>{webT("fleet.add.done")}</Button>
                <Button
                  primary
                  actionId={`dispatch:${connectedMachine.nodeId}`}
                  onClick={() => onDispatchMachine(connectedMachine)}
                >
                  {webT("fleet.add.startThreadOn", { name: connectedMachine.name || connectedMachine.nodeId })}
                </Button>
              </>
            ) : (
              <Button primary onClick={onClose}>
                {webT("fleet.add.done")}
              </Button>
            )}
          </div>
        );
      }
      return (
        <div className="add-machine-footer">
          <Button onClick={onClose} disabled={sshBusy}>
            {webT("fleet.add.cancel")}
          </Button>
          <Button primary onClick={() => void runSsh()} disabled={sshBusy}>
            {sshBusy ? webT("fleet.add.connectingShort") : webT("fleet.add.connect")}
          </Button>
        </div>
      );
    }
    if (activeTab === "pen" && (codeJoin.kind === "verify" || codeJoin.kind === "waiting" || codeJoin.kind === "joined" || joinSuccessMachines !== null)) {
      return null;
    }
    return (
      <div className="add-machine-footer">
        <Button onClick={onClose} disabled={busy}>
          {webT("fleet.add.close")}
        </Button>
      </div>
    );
  };

  return (
    <div
      data-add-machine-backdrop=""
      className="add-machine-backdrop"
      onClick={(event) => {
        if (event.target === event.currentTarget && !busy) onClose();
      }}
    >
      <div
        ref={dialogRef}
        tabIndex={-1}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        data-add-machine-dialog=""
        className="add-machine-dialog"
      >
        <div className="add-machine-header">
          <div className="add-machine-header-row">
            <div className="add-machine-title-group">
              <h2 id={titleId} className="add-machine-title">
                {title}
              </h2>
              {showTabBar ? <p className="add-machine-subtitle">{webT("fleet.add.subtitle")}</p> : null}
            </div>
            <button
              type="button"
              className="add-machine-close"
              aria-label={webT("fleet.add.close")}
              disabled={busy}
              onClick={onClose}
            >
              <CloseIcon />
            </button>
          </div>

          {showTabBar ? (
            <div
              role="tablist"
              aria-label={webT("fleet.add.methodAria")}
              className="add-machine-tablist"
              style={{ gridTemplateColumns: `repeat(${tabs.length}, minmax(0, 1fr))` }}
            >
              {tabs.map((id, index) => {
                const selected = activeTab === id;
                const label =
                  id === "pen"
                    ? webT("fleet.add.tab.pen")
                    : id === "tailscale"
                      ? webT("fleet.add.tab.tailscale")
                      : webT("fleet.add.tab.ssh");
                return (
                  <button
                    key={id}
                    type="button"
                    role="tab"
                    data-add-machine-tab={id}
                    aria-selected={selected}
                    tabIndex={selected ? 0 : -1}
                    disabled={busy}
                    className="add-machine-tab"
                    onClick={() => {
                      setTab(id);
                      setGuidedPeer(null);
                    }}
                    onKeyDown={(event) => onTabKeyDown(event, index)}
                  >
                    <span>{label}</span>
                    {id === "tailscale" && unlinkedTailnetCount > 0 ? (
                      <span className="add-machine-tab-count" data-add-machine-tailnet-count="">
                        {unlinkedTailnetCount}
                      </span>
                    ) : null}
                  </button>
                );
              })}
            </div>
          ) : null}
        </div>

        <div className="add-machine-body" data-add-machine-body="">
          {tailscaleOff !== null && activeTab !== "tailscale" ? (
            <div role="note" data-add-machine-tailscale-off="" className="add-machine-notice">
              <span>{webT(tailnetStatus?.needsLogin ? "fleet.add.tailscaleSignIn" : tailscaleOff)}</span>
            </div>
          ) : null}

          {activeTab === "pen" ? (
            <AddMachinePenTab
              port={port}
              identity={identity}
              canCodeJoin={canCodeJoin}
              lanStatus={lanStatus}
              leased={leased}
              invite={invite}
              inviteBusy={inviteBusy}
              inviteError={inviteError}
              onGenerateInvite={() => void generateInvite()}
              joinInput={joinInput}
              onJoinInputChange={setJoinInput}
              joinName={joinName}
              onJoinNameChange={setJoinName}
              joinBusy={joinBusy}
              joinError={joinError}
              joinSuccessMachines={joinSuccessMachines}
              onSubmitJoin={() => void submitJoinInput()}
              codeJoin={codeJoin}
              onConfirmCodeJoin={() => void confirmCodeJoin()}
              onCancelCodeJoin={cancelCodeJoin}
              onResetCodeJoin={() => setCodeJoin({ kind: "idle" })}
              onSwitchToSsh={switchToSsh}
              onClose={onClose}
              joinedPeerName={joinedPeer?.name ?? null}
              dispatchTarget={
                onDispatchMachine && joinedPeer
                  ? (() => {
                      const liveMatch = onlineFleetMachineForPenNode(fleetFeed, joinedPeer.penNodeId);
                      if (liveMatch) return { nodeId: liveMatch.nodeId, name: liveMatch.name, online: true };
                      // With a live fleet its answer stands (a hidden or last-known row is no target); the fleet prop
                      // is read only when this dialog has no fleet feed of its own.
                      if (fleetFeed.snapshot !== null) return null;
                      const propMatch = fleet?.machines.find((m) => m.penNodeId === joinedPeer.penNodeId && m.online);
                      return propMatch ? { nodeId: propMatch.nodeId, name: propMatch.name, online: true } : null;
                    })()
                  : null
              }
              onDispatchMachine={onDispatchMachine}
            />
          ) : null}

          {activeTab === "tailscale" ? (
            <AddMachineTailscaleTab
              tailscaleState={tailnetStatus?.state ?? null}
              needsLogin={tailnetStatus?.needsLogin === true}
              tailscaleOff={tailscaleOff}
              tailnetError={tailnetError}
              loading={tailnetLoading}
              scanning={tailnetScanning}
              peers={tailnetPeers}
              fleet={fleet}
              busy={busy}
              canCodeJoin={canCodeJoin}
              canCreateInvite={Boolean(port.createInvite)}
              guidedPeer={guidedPeer}
              invite={invite}
              inviteBusy={inviteBusy}
              inviteError={inviteError}
              onRescan={() => setListRound((n) => n + 1)}
              onSelectUnlinkedPeer={handleSelectUnlinkedPeer}
              onClearGuidedPeer={() => setGuidedPeer(null)}
              onGenerateInvite={() => void generateInvite()}
              onConnectOverSsh={connectOverSshFromPeer}
              onSwitchToPen={switchToPen}
              onDispatchMachine={onDispatchMachine}
              onClose={onClose}
            />
          ) : null}

          {activeTab === "ssh" ? (
            <>
              {!hasPenTab && leased ? (
                <div role="note" data-add-machine-lan-lease="" className="add-machine-notice">
                  <span>
                    {lanStatus?.relayOnly ? webT("fleet.add.lanLeaseRelayOnly") : webT("fleet.add.lanLease")}
                  </span>
                </div>
              ) : null}
              <AddMachineSshTab
                hosts={hosts}
                target={target}
                user={user}
                portText={portText}
                phase={sshPhase}
                busy={sshBusy}
                canForget={Boolean(port.forget)}
                hasPenTab={hasPenTab}
                onTargetChange={setTarget}
                onUserChange={setUser}
                onPortChange={setPortText}
                onSubmit={() => void runSsh()}
                onApprove={(token) => void runSsh(token)}
                onBackToForm={() => setSshPhase({ kind: "form" })}
                onForget={forgetSavedHost}
                onSwitchToPen={switchToPen}
              />
            </>
          ) : null}
        </div>

        {renderFooter()}
      </div>
    </div>
  );
}
