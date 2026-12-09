import { HostErrorText } from "../i18n/HostErrorText";
import { localizeHostError } from "../i18n/hostErrors";
// Add a machine over SSH (lane goat2_ssh_fleet_connect): pick an ~/.ssh/config, Pen or known_hosts host or type an
// address, review the host key once, and GOAT installs itself there and joins it to this fleet.
// GOAT 1 parity @ 916b5ccc1b2: ConnectionEnvironmentsSection.tsx:1496-1751 (fields, "Connect"), HandoffReview.tsx:19-92
// (the trust review copy), SshPreflightChecklist / preflight.ts copy for failures, PendingSshAddRow toasts.
import { useEffect, useId, useRef, useState } from "react";
import type { LanConnectionsStatus, SshConnectResult, SshForgetResult, SshHostList, SshHostSource, TailnetPeer, TailnetPeerList } from "@goat2/contracts-rs";
import { useWebT } from "../i18n/index.ts";
import type { TailscaleOffKey } from "../identity/tailscaleReach.ts";
import { Button, INK, MUTED, FAINT, text } from "../providers/ui.tsx";
import { attachModalFocusTrap } from "../settings/memory/memoryPageHelpers.ts";

export type AddMachineAnswer<T> =
  | { readonly ok: true; readonly value: T }
  | { readonly ok: false; readonly message: string };

/** What the dialog needs from the host (HostClient.sshHostsList / sshConnect in the app; fakes in tests). */
export interface AddMachinePort {
  readonly listHosts: () => Promise<AddMachineAnswer<SshHostList>>;
  /** The computers Tailscale sees that are not in this fleet yet (tailnet_peers_list). Absent on a host without
   * host_status.tailnetPeers; each one connects over SSH to its tailnet address in one click. */
  readonly listTailnetPeers?: () => Promise<AddMachineAnswer<TailnetPeerList>>;
  readonly connect: (input: {
    readonly target: string;
    readonly user?: string;
    readonly port?: number;
    readonly trustToken?: string;
  }) => Promise<AddMachineAnswer<SshConnectResult>>;
  /** Forget a host GOAT saved (its alias and pinned key). */
  readonly forget?: (alias: string) => Promise<AddMachineAnswer<SshForgetResult>>;
  /** Take or renew (release false) or end (release true) the lease that keeps connections on this network open while
   * the dialog is open, so a new machine can join this one with a code (lan_lease, docs/design/pen-lan-off.md rule 4 B).
   * Absent on a host without the switch; refused on Windows (relay only). */
  readonly lease?: (leaseId: string, release: boolean) => Promise<AddMachineAnswer<LanConnectionsStatus>>;
}

/** How often an open dialog renews its lease; the host ends one not renewed for 10 minutes. */
export const LAN_LEASE_RENEW_MS = 60_000;

function newLeaseId(): string {
  const uuid = globalThis.crypto?.randomUUID?.();
  return uuid ?? `lease-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
}

type Phase =
  | { readonly kind: "form"; readonly error?: string }
  | { readonly kind: "connecting"; readonly approving: boolean }
  | { readonly kind: "review"; readonly result: SshConnectResult }
  | { readonly kind: "failed"; readonly result: SshConnectResult }
  | { readonly kind: "connected"; readonly result: SshConnectResult };

const SOURCE_KEY: Record<SshHostSource, "fleet.add.source.sshConfig" | "fleet.add.source.pen" | "fleet.add.source.goat" | "fleet.add.source.knownHosts"> = {
  ssh_config: "fleet.add.source.sshConfig",
  pen: "fleet.add.source.pen",
  goat: "fleet.add.source.goat",
  known_hosts: "fleet.add.source.knownHosts",
};

const OS_LABEL: Record<string, string> = { linux: "Linux", darwin: "macOS", macos: "macOS", windows: "Windows" };

/** A tailnet device SSH can add: a computer, or any device whose GOAT answers. Phones, other devices and ones of unknown
 * kind are left out (as the code join list does). */
function sshCandidate(peer: TailnetPeer): boolean {
  return peer.goat || peer.os === "macos" || peer.os === "linux" || peer.os === "windows";
}

/** A machine already in this fleet, as the dialog matches tailnet devices against it. */
export interface AddMachineFleetMember {
  readonly nodeId: string;
  readonly name: string;
  readonly online: boolean;
}

/** The fleet the dialog adds to, and how to open one of its machines (Settings › Machines detail). */
export interface AddMachineFleet {
  readonly machines: ReadonlyArray<AddMachineFleetMember>;
  readonly open: (nodeId: string) => void;
}

/** A name compared loosely: case and punctuation aside ("Jun's Mini" and "juns-mini" match). */
function nameKey(name: string): string {
  return name.trim().toLowerCase().replace(/['\u2019]/g, "").replace(/[^\p{L}\p{N}]+/gu, "-").replace(/^-+|-+$/g, "");
}

/** The fleet member a tailnet device is, by name. tailnet_peers_list leaves out devices holding an address a member
 * published, but a member in direct mode off publishes none (TS-1), so it can still be listed: it is then opened, not
 * added over SSH again. Only the first label of a MagicDNS name counts ("studio.tail1234.ts.net" is "studio"), and only
 * a name exactly one member has links: GOAT names are not unique, and a guess between two would hide Connect. */
function linkedMember(peer: TailnetPeer, fleet: AddMachineFleet | undefined): AddMachineFleetMember | null {
  if (!fleet) return null;
  const [label = ""] = peer.name.trim().split(".");
  const key = nameKey(label);
  if (key === "") return null;
  const matches = fleet.machines.filter((machine) => nameKey(machine.name) === key);
  return matches.length === 1 ? (matches[0] ?? null) : null;
}

const field = {
  boxSizing: "border-box",
  height: 32,
  borderRadius: 8,
  border: "1px solid var(--goat2-input-border, #DFDFDF)",
  paddingInline: 10,
  backgroundColor: "var(--goat2-surface, #FFFFFF)",
  ...text(13, INK),
} as const;

export function AddMachineDialog({
  port,
  onClose,
  tailscaleOff = null,
  initialTarget = "",
  onJoined,
  fleet,
}: {
  readonly port: AddMachinePort;
  readonly onClose: () => void;
  /** Set while this machine has no account and Tailscale is off (PRD part10 done condition 2): said above the form. */
  readonly tailscaleOff?: TailscaleOffKey | null;
  /** The host field filled in on open (a tailnet computer the code join list handed over). */
  readonly initialTarget?: string;
  /** Called once a machine joined this fleet (before the person closes the dialog). */
  readonly onJoined?: (result: SshConnectResult) => void;
  /** This fleet's machines: a tailnet device that is one of them opens it instead of connecting over SSH. */
  readonly fleet?: AddMachineFleet | undefined;
}) {
  const webT = useWebT();
  const titleId = useId();
  const listId = useId();
  const dialogRef = useRef<HTMLDivElement | null>(null);
  const [hosts, setHosts] = useState<SshHostList["hosts"]>([]);
  const [tailnetPeers, setTailnetPeers] = useState<ReadonlyArray<TailnetPeer>>([]);
  const [target, setTarget] = useState(initialTarget);
  const [user, setUser] = useState("");
  const [portText, setPortText] = useState("");
  const [phase, setPhase] = useState<Phase>({ kind: "form" });
  const [forgetting, setForgetting] = useState<string | null>(null);
  const [forgetError, setForgetError] = useState<string | null>(null);
  const [listRound, setListRound] = useState(0);
  // The lease function as the dialog opened with it: the port object is rebuilt on every parent render.
  const [lease] = useState(() => port.lease);
  const [leased, setLeased] = useState(false);
  // A second click before React shows the connecting state must not start a second ssh_connect.
  const inFlight = useRef(false);
  const busy = phase.kind === "connecting";

  // oxlint-disable-next-line goat/react-effect-budget -- Keep connections on this network open while the dialog is open (lan_lease): take on open, renew every minute, end on close.
  useEffect(() => {
    if (!lease) return;
    const id = newLeaseId();
    let live = true;
    // One call at a time, in order: the end of the lease never overtakes a take still in flight, which would leave
    // the host holding it for ten minutes after the dialog closed (slice 2b review r1).
    let chain: Promise<unknown> = Promise.resolve();
    const send = (release: boolean) => {
      const next = chain.then(() => lease(id, release));
      chain = next.catch(() => undefined);
      return next;
    };
    const take = () => {
      void send(false).then((answer) => {
        if (live) setLeased(answer.ok);
      }, () => undefined);
    };
    take();
    const timer = setInterval(take, LAN_LEASE_RENEW_MS);
    return () => {
      live = false;
      clearInterval(timer);
      void send(true).catch(() => undefined);
    };
  }, [lease]);

  // oxlint-disable-next-line goat/react-effect-budget -- Load the host's ssh host list and the computers on its tailnet once when the dialog opens.
  useEffect(() => {
    let live = true;
    void port.listHosts().then((answer) => {
      if (live && answer.ok) setHosts(answer.value.hosts);
    });
    void port.listTailnetPeers?.().then((answer) => {
      if (live && answer.ok) setTailnetPeers(answer.value.peers.filter(sshCandidate));
    });
    return () => {
      live = false;
    };
  }, [port, listRound]);

  // oxlint-disable-next-line goat/react-effect-budget -- Modal focus trap and Escape while the dialog is open.
  useEffect(() => {
    const detach = dialogRef.current ? attachModalFocusTrap(dialogRef.current) : undefined;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !busy) {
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

  const run = async (trustToken?: string, targetOverride?: string) => {
    if (inFlight.current) return;
    const t = (targetOverride ?? target).trim();
    if (t.length === 0) {
      setPhase({ kind: "form", error: webT("fleet.add.error.emptyHost") });
      return;
    }
    const portNumber = portText.trim() === "" ? undefined : Number(portText.trim());
    if (portNumber !== undefined && !(Number.isInteger(portNumber) && portNumber >= 1 && portNumber <= 65535)) {
      setPhase({ kind: "form", error: webT("fleet.add.error.port") });
      return;
    }
    setPhase({ kind: "connecting", approving: trustToken !== undefined });
    inFlight.current = true;
    const answer = await port
      .connect({
        target: t,
        ...(user.trim() ? { user: user.trim() } : {}),
        ...(portNumber !== undefined ? { port: portNumber } : {}),
        ...(trustToken !== undefined ? { trustToken } : {}),
      })
      .finally(() => {
        inFlight.current = false;
      });
    if (!answer.ok) {
      setPhase({ kind: "form", error: answer.message });
      return;
    }
    const result = answer.value;
    if (result.outcome === "needs_trust") setPhase({ kind: "review", result });
    else if (result.outcome === "connected") {
      setPhase({ kind: "connected", result });
      onJoined?.(result);
    } else setPhase({ kind: "failed", result });
  };

  /** One click on a tailnet computer: its address goes in the host field and the SSH connect starts. */
  const connectTailnetPeer = (peer: TailnetPeer) => {
    setTarget(peer.address);
    void run(undefined, peer.address);
  };

  const tailnetRows = tailnetPeers.map((peer) => ({ peer, member: linkedMember(peer, fleet) }));
  const saved = hosts.filter((h) => h.source === "goat");
  const confirmForget = async (alias: string) => {
    if (!port.forget) return;
    const answer = await port.forget(alias);
    if (!answer.ok) {
      setForgetError(answer.message);
      return;
    }
    setForgetting(null);
    setForgetError(null);
    setListRound((n) => n + 1);
  };

  const title =
    phase.kind === "review"
      ? webT("fleet.add.trustTitle")
      : phase.kind === "failed"
        ? webT("fleet.add.failedTitle", { host: phase.result.target })
        : webT("fleet.add.title");

  return (
    <div
      data-add-machine-backdrop=""
      onClick={(event) => {
        if (event.target === event.currentTarget && !busy) onClose();
      }}
      style={{ alignItems: "center", backgroundColor: "rgba(0, 0, 0, 0.35)", display: "flex", inset: 0, justifyContent: "center", padding: 20, position: "fixed", zIndex: 1000 }}
    >
      <div
        ref={dialogRef}
        tabIndex={-1}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        data-add-machine-dialog=""
        style={{
          backgroundColor: "var(--goat2-surface, #FFFFFF)",
          border: "1px solid var(--goat2-border, #ECECEC)",
          borderRadius: 12,
          boxShadow: "0 12px 32px rgba(0, 0, 0, 0.14)",
          boxSizing: "border-box",
          display: "flex",
          flexDirection: "column",
          gap: 14,
          maxWidth: 480,
          padding: "20px 22px",
          width: "100%",
        }}
      >
        <h2 id={titleId} style={{ ...text(15, INK, 600), margin: 0 }}>{title}</h2>

        {phase.kind === "form" || phase.kind === "connecting" ? (
          <>
            <div style={text(13, MUTED)}>{webT("fleet.add.description")}</div>
            {leased ? (
              <div role="note" data-add-machine-lan-lease="" style={text(12, MUTED)}>
                {webT("fleet.add.lanLease")}
              </div>
            ) : null}
            {tailscaleOff !== null ? (
              <div
                role="note"
                data-add-machine-tailscale-off=""
                style={{ ...text(13, INK), backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)", borderRadius: 8, padding: "8px 10px" }}
              >
                {webT(tailscaleOff)}
              </div>
            ) : null}
            <label style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              <span style={text(12, MUTED, 500)}>{webT("fleet.add.hostLabel")}</span>
              <input
                name="ssh-host"
                list={listId}
                value={target}
                disabled={busy}
                autoComplete="off"
                spellCheck={false}
                placeholder={webT("fleet.add.hostPlaceholder")}
                onChange={(e) => setTarget(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !busy) void run();
                }}
                style={field}
              />
              <datalist id={listId}>
                {hosts.map((h) => (
                  <option key={h.target} value={h.target} label={webT(SOURCE_KEY[h.source])} />
                ))}
              </datalist>
            </label>
            <div style={{ display: "flex", gap: 10 }}>
              <label style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 6 }}>
                <span style={text(12, MUTED, 500)}>{webT("fleet.add.userLabel")}</span>
                <input name="ssh-user" value={user} disabled={busy} autoComplete="off" spellCheck={false} placeholder={webT("fleet.add.userPlaceholder")} onChange={(e) => setUser(e.target.value)} style={field} />
              </label>
              <label style={{ display: "flex", flexDirection: "column", gap: 6, width: 96 }}>
                <span style={text(12, MUTED, 500)}>{webT("fleet.add.portLabel")}</span>
                <input name="ssh-port" value={portText} disabled={busy} inputMode="numeric" placeholder="22" onChange={(e) => setPortText(e.target.value)} style={field} />
              </label>
            </div>
            <div style={text(12, FAINT)}>{webT("fleet.add.keysOnly")}</div>
            {tailnetPeers.length > 0 ? (
              <div data-add-machine-tailnet="" style={{ borderTop: "1px solid var(--goat2-line)", display: "flex", flexDirection: "column", gap: 6, paddingTop: 10 }}>
                <span style={text(12, MUTED, 500)}>{webT("fleet.add.tailnetTitle")}</span>
                {tailnetRows.map(({ peer, member }) => (
                  <button
                    key={peer.address}
                    type="button"
                    data-add-machine-tailnet-peer={peer.address}
                    data-add-machine-tailnet-linked={member?.nodeId}
                    disabled={busy}
                    onClick={() => {
                      if (member !== null && fleet) {
                        fleet.open(member.nodeId);
                        onClose();
                        return;
                      }
                      connectTailnetPeer(peer);
                    }}
                    style={{
                      alignItems: "center",
                      appearance: "none",
                      backgroundColor: "var(--goat2-surface-subtle)",
                      border: "1px solid var(--goat2-border)",
                      borderRadius: 8,
                      boxSizing: "border-box",
                      cursor: busy ? "default" : "pointer",
                      display: "flex",
                      font: "inherit",
                      gap: 8,
                      justifyContent: "space-between",
                      opacity: busy ? 0.6 : 1,
                      padding: "7px 10px",
                      textAlign: "start",
                      width: "100%",
                    }}
                  >
                    <span style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
                      <span style={{ ...text(13, INK, 500), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{peer.name}</span>
                      <span style={text(12, FAINT)}>
                        {(member !== null
                          ? [peer.address, webT("fleet.add.tailnetLinked"), member.online ? webT("fleet.add.tailnetLinkedOnline") : webT("fleet.add.tailnetLinkedOffline")]
                          : [peer.address, peer.os ? OS_LABEL[peer.os] : null, peer.goat ? webT("fleet.add.tailnetGoat") : null]
                        ).filter(Boolean).join(" · ")}
                      </span>
                    </span>
                    <span style={{ ...text(12, INK, 500), flexShrink: 0 }}>{member !== null ? webT("fleet.add.tailnetOpen") : webT("fleet.add.connect")}</span>
                  </button>
                ))}
              </div>
            ) : null}
            {phase.kind === "form" && phase.error ? (
              <div role="alert" style={text(13, "var(--goat2-danger-text, #b42318)")}><HostErrorText message={phase.error} /></div>
            ) : null}
            {phase.kind === "connecting" ? (
              <div role="status" style={text(13, MUTED)}>
                {phase.approving ? webT("fleet.add.connectingApproved") : webT("fleet.add.connecting")}
              </div>
            ) : null}
            {phase.kind === "form" && port.forget && saved.length > 0 ? (
              <div data-add-machine-saved="" style={{ borderTop: "1px solid var(--goat2-line, #F0F0F0)", display: "flex", flexDirection: "column", gap: 6, paddingTop: 10 }}>
                <span style={text(12, MUTED, 500)}>{webT("fleet.add.savedTitle")}</span>
                {saved.map((h) =>
                  forgetting === h.target ? (
                    <div key={h.target} style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                      <div style={text(13, INK)}>{webT("fleet.add.forgetConfirm", { alias: h.target })}</div>
                      {forgetError ? <div role="alert" style={text(12, "var(--goat2-danger-text, #b42318)")}><HostErrorText message={forgetError} /></div> : null}
                      <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
                        <Button onClick={() => setForgetting(null)}>{webT("fleet.add.cancel")}</Button>
                        <Button danger onClick={() => void confirmForget(h.target)}>{webT("fleet.add.forgetHost")}</Button>
                      </div>
                    </div>
                  ) : (
                    <div key={h.target} style={{ alignItems: "center", display: "flex", gap: 8, justifyContent: "space-between" }}>
                      <span style={{ ...text(13, INK), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{h.target}</span>
                      <Button onClick={() => setForgetting(h.target)}>{webT("fleet.add.forget")}</Button>
                    </div>
                  ),
                )}
              </div>
            ) : null}
            <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
              <Button onClick={onClose} disabled={busy}>{webT("fleet.add.cancel")}</Button>
              <Button primary onClick={() => void run()} disabled={busy}>
                {busy ? webT("fleet.add.connectingShort") : webT("fleet.add.connect")}
              </Button>
            </div>
          </>
        ) : null}

        {phase.kind === "review" ? (
          <>
            <div style={text(13, INK)}>
              {webT("fleet.add.trustBody", { host: phase.result.target, alias: phase.result.alias ?? phase.result.target })}
            </div>
            <div style={text(13, MUTED)}>{webT("fleet.add.trustCheck")}</div>
            <code data-add-machine-fingerprint="" style={{ ...text(13, INK), backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)", borderRadius: 8, fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace", overflowWrap: "anywhere", padding: "8px 10px" }}>
              {`${phase.result.hostKey?.fingerprint ?? ""} (${phase.result.hostKey?.algorithm ?? ""})`}
            </code>
            <div style={text(12, FAINT)}>{webT("fleet.add.trustPrivate")}</div>
            <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
              <Button onClick={() => setPhase({ kind: "form" })}>{webT("fleet.add.decline")}</Button>
              <Button primary onClick={() => void run(phase.result.trustToken)}>{webT("fleet.add.approve")}</Button>
            </div>
          </>
        ) : null}

        {phase.kind === "failed" ? (
          <>
            <div role="alert" style={text(13, INK)}>{phase.result.message ? localizeHostError(phase.result.message) : webT("fleet.add.failedGeneric")}</div>
            {phase.result.fix ? (
              <code style={{ ...text(13, INK), backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)", borderRadius: 8, fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace", overflowWrap: "anywhere", padding: "8px 10px" }}>
                {phase.result.fix}
              </code>
            ) : null}
            <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
              <Button onClick={onClose}>{webT("fleet.add.close")}</Button>
              <Button primary onClick={() => setPhase({ kind: "form" })}>{webT("fleet.add.tryAgain")}</Button>
            </div>
          </>
        ) : null}

        {phase.kind === "connected" ? (
          <>
            <div role="status" style={text(13, INK, 500)}>
              {webT("fleet.add.joined", { name: phase.result.machine?.name ?? phase.result.target })}
            </div>
            {phase.result.prepare ? (
              <div style={text(13, MUTED)}>
                {[
                  phase.result.prepare.version ? `GOAT ${phase.result.prepare.version}` : null,
                  [OS_LABEL[phase.result.prepare.os ?? ""] ?? phase.result.prepare.os, phase.result.prepare.arch].filter(Boolean).join(" ") || null,
                ]
                  .filter(Boolean)
                  .join(" · ")}
              </div>
            ) : null}
            {phase.result.prepare && phase.result.prepare.providersDiagnosed.some((p) => p.installed) ? (
              <div style={text(12, MUTED)}>
                {phase.result.prepare.providersDiagnosed
                  .filter((p) => p.installed)
                  .map((p) => `${p.provider.slice(0, 1).toUpperCase()}${p.provider.slice(1)}${p.version ? ` ${p.version}` : ""}`)
                  .join(" · ")}
              </div>
            ) : null}
            <div style={{ display: "flex", justifyContent: "flex-end" }}>
              <Button primary onClick={onClose}>{webT("fleet.add.done")}</Button>
            </div>
          </>
        ) : null}
      </div>
    </div>
  );
}
