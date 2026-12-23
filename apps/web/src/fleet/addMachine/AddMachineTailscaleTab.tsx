// Tailscale discovery tab: inline search at scale (20+ peers), two-bucket separation
// (Ready to connect vs collapsible Already in your fleet), and smart 1-click Pen 2 / Windows / SSH connect.
import { useState } from "react";
import type { MachineInvite, MachineRef, TailnetPeer, TailscaleState } from "@goat2/contracts-rs";
import { HostErrorText } from "../../i18n/HostErrorText.tsx";
import { useWebT } from "../../i18n/index.ts";
import type { TailscaleOffKey } from "../../identity/tailscaleReach.ts";
import { isWindowsPlatform } from "../../lib/utils.ts";
import { Button, INK, MUTED, FAINT, text } from "../../providers/ui.tsx";
import { InviteCopyFailed, useInviteCopy } from "./AddMachinePenTab.tsx";
import { ChevronIcon, CopyIcon, LaptopIcon, SearchIcon } from "./icons.tsx";
import {
  OS_LABEL,
  resolveLinkedMembers,
  type AddMachineFleet,
  type AddMachineFleetMember,
} from "./types.ts";

export interface AddMachineTailscaleTabProps {
  readonly tailscaleState: TailscaleState | null;
  readonly needsLogin: boolean;
  readonly tailscaleOff: TailscaleOffKey | null;
  readonly tailnetError?: string | null;
  readonly loading: boolean;
  readonly scanning: boolean;
  readonly peers: ReadonlyArray<TailnetPeer>;
  readonly fleet?: AddMachineFleet | undefined;
  readonly busy: boolean;
  readonly canCodeJoin: boolean;
  readonly canCreateInvite: boolean;
  readonly guidedPeer: TailnetPeer | null;
  readonly invite: MachineInvite | null;
  readonly inviteBusy: boolean;
  readonly inviteError: string | null;
  readonly onRescan: () => void;
  readonly onSelectUnlinkedPeer: (peer: TailnetPeer) => void;
  readonly onClearGuidedPeer: () => void;
  readonly onGenerateInvite: () => void;
  readonly onConnectOverSsh: (peer: TailnetPeer) => void;
  readonly onSwitchToPen: () => void;
  readonly onDispatchMachine?: ((machine: MachineRef) => void) | undefined;
  readonly onClose: () => void;
}

const SEARCH_THRESHOLD = 6;

export function AddMachineTailscaleTab(props: AddMachineTailscaleTabProps) {
  const webT = useWebT();
  const [query, setQuery] = useState("");
  const [linkedExpanded, setLinkedExpanded] = useState<boolean | null>(null);
  const inviteCopy = useInviteCopy();

  const linkedByAddress = resolveLinkedMembers(props.peers, props.fleet, props.canCreateInvite);
  const rows: ReadonlyArray<{ readonly peer: TailnetPeer; readonly member: AddMachineFleetMember | null }> =
    props.peers.map((peer) => ({ peer, member: linkedByAddress.get(peer.address) ?? null }));
  const q = query.trim().toLowerCase();
  const matchesQuery = (row: { readonly peer: TailnetPeer; readonly member: AddMachineFleetMember | null }) => {
    if (q === "") return true;
    const osLabel = row.peer.os ? (OS_LABEL[row.peer.os] ?? row.peer.os) : "";
    return (
      row.peer.name.toLowerCase().includes(q) ||
      row.peer.address.toLowerCase().includes(q) ||
      (row.peer.dnsName?.toLowerCase().includes(q) ?? false) ||
      (row.member?.name.toLowerCase().includes(q) ?? false) ||
      osLabel.toLowerCase().includes(q) ||
      (row.peer.goat && "goat".includes(q))
    );
  };
  const filtered = rows.filter(matchesQuery);
  const readyRows = filtered.filter((r) => r.member === null);
  const linkedRows = filtered.filter((r) => r.member !== null);
  const showSearch = rows.length >= SEARCH_THRESHOLD || query !== "";
  const isLinkedOpen = linkedExpanded !== null ? linkedExpanded : readyRows.length === 0 || q !== "";

  // Inline guided Pen 2 panel for a clicked Tailscale peer (e.g. Windows peer or running GOAT peer from a fleet).
  if (props.guidedPeer !== null) {
    const peer = props.guidedPeer;
    const isWindows = peer.os === "windows";
    const command = isWindows
      ? (props.invite?.windowsCommand ?? props.invite?.command ?? null)
      : (props.invite?.command ?? props.invite?.windowsCommand ?? null);
    return (
      <div className="add-machine-section" data-add-machine-tailnet-guided={peer.address}>
        <div className="add-machine-section-header">
          <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
            <span style={text(14, INK, 600)}>{webT("fleet.add.tailnetGuidedTitle", { name: peer.name })}</span>
            <span style={text(12, MUTED)}>
              {[peer.address, peer.os ? OS_LABEL[peer.os] : null, peer.goat ? webT("fleet.add.tailnetGoat") : null]
                .filter(Boolean)
                .join(" · ")}
            </span>
          </div>
          <Button onClick={props.onClearGuidedPeer}>{webT("fleet.add.back")}</Button>
        </div>

        <div style={text(13, MUTED)}>
          {isWindows ? webT("fleet.add.tailnetGuidedWindows") : webT("fleet.add.tailnetGuidedPen")}
        </div>

        {props.invite ? (
          <div className="add-machine-inline-card">
            <div className="add-machine-section-header">
              <span style={text(12, MUTED, 500)}>{webT("fleet.add.pen.inviteCodeLabel")}</span>
              <Button
                onClick={() => {
                  const token = props.invite?.token;
                  if (token) inviteCopy.copy("token", token);
                }}
              >
                <span style={{ display: "inline-flex", alignItems: "center", gap: 5 }}>
                  <CopyIcon />
                  {inviteCopy.stateOf("token", props.invite.token) === "copied" ? webT("fleet.add.copied") : webT("fleet.add.copy")}
                </span>
              </Button>
            </div>
            <code className="add-machine-code-plate">{props.invite.token}</code>
            {inviteCopy.stateOf("token", props.invite.token) === "failed" ? <InviteCopyFailed field="token" /> : null}

            {command ? (
              <>
                <div className="add-machine-section-header">
                  <span style={text(12, MUTED, 500)}>
                    {isWindows ? webT("fleet.add.pen.osWindows") : webT("fleet.add.pen.osUnix")}
                  </span>
                  <Button onClick={() => inviteCopy.copy("command", command)}>
                    <span style={{ display: "inline-flex", alignItems: "center", gap: 5 }}>
                      <CopyIcon />
                      {inviteCopy.stateOf("command", command) === "copied" ? webT("fleet.add.copied") : webT("fleet.add.copyCommand")}
                    </span>
                  </Button>
                </div>
                <code className="add-machine-code-plate">{command}</code>
                {inviteCopy.stateOf("command", command) === "failed" ? <InviteCopyFailed field="command" /> : null}
              </>
            ) : null}
          </div>
        ) : props.inviteBusy ? (
          <div role="status" aria-live="polite" style={text(13, MUTED)}>
            {webT("fleet.add.pen.generatingInvite")}
          </div>
        ) : props.inviteError ? (
          <div role="alert" className="add-machine-inline-card">
            <div className="add-machine-alert">
              <HostErrorText message={props.inviteError} />
            </div>
            <div style={{ display: "flex", justifyContent: "flex-end" }}>
              <Button onClick={props.onGenerateInvite}>{webT("fleet.add.tryAgain")}</Button>
            </div>
          </div>
        ) : null}

        <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 8 }}>
          <span style={text(12, FAINT)}>{webT("fleet.add.tailnetSshFallbackHint")}</span>
          <Button disabled={props.busy} onClick={() => props.onConnectOverSsh(peer)}>
            {webT("fleet.add.pen.useSshFallback")}
          </Button>
        </div>
      </div>
    );
  }

  if (
    props.tailnetError ||
    props.tailscaleState === "missing" ||
    props.tailscaleState === "stopped" ||
    (props.tailscaleState === null && props.tailscaleOff !== null)
  ) {
    const key =
      props.needsLogin
        ? "fleet.add.tailscaleSignIn"
        : props.tailscaleState === "missing"
        ? "fleet.add.tailscaleMissing"
        : props.tailscaleState === "stopped"
          ? "fleet.add.tailscaleOff"
          : (props.tailscaleOff ?? "fleet.add.tailscaleOff");
    return (
      <div className="add-machine-section" data-add-machine-tailnet-unavailable="">
        <div role="note" data-add-machine-tailscale-off="" className="add-machine-notice">
          <span>
            {props.tailnetError ? <HostErrorText message={props.tailnetError} /> : webT(key)}
            {key === "fleet.add.tailscaleMissing" ? (
              <>
                {" "}
                <a
                  className="add-machine-help-link"
                  href={isWindowsPlatform(navigator.platform) ? "https://tailscale.com/download/windows" : "https://tailscale.com/download"}
                  target="_blank"
                  rel="noopener noreferrer"
                >
                  {webT("fleet.add.tailscaleDownload")}
                </a>
              </>
            ) : null}
          </span>
        </div>
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <Button disabled={props.scanning} onClick={props.onRescan}>
            {props.scanning ? webT("fleet.add.tailnetScanning") : webT("fleet.add.tailnetRescan")}
          </Button>
          {props.canCreateInvite || props.canCodeJoin ? (
            <Button primary onClick={props.onSwitchToPen}>
              {webT("fleet.add.pen.openTab")}
            </Button>
          ) : null}
        </div>
      </div>
    );
  }

  return (
    <div className="add-machine-section" data-add-machine-tailnet="">
      <div className="add-machine-section-header">
        <span className="add-machine-section-title">{webT("fleet.add.tailnetTitle")}</span>
        <Button disabled={props.scanning || props.busy} onClick={props.onRescan}>
          {props.scanning ? webT("fleet.add.tailnetScanning") : webT("fleet.add.tailnetRescan")}
        </Button>
      </div>

      {showSearch ? (
        <div className="add-machine-section" style={{ gap: 6 }}>
          <div className="add-machine-search-wrap">
            <SearchIcon className="add-machine-search-icon" />
            <input
              type="search"
              name="tailnet-search"
              data-add-machine-tailnet-search=""
              className="add-machine-input add-machine-search-input"
              value={query}
              placeholder={webT("fleet.add.tailnetSearchPlaceholder")}
              onChange={(e) => setQuery(e.target.value)}
            />
          </div>
          {q !== "" ? (
            <div style={text(12, MUTED)}>
              {webT("fleet.add.tailnetShowing", { matched: String(filtered.length), total: String(rows.length) })}
            </div>
          ) : null}
        </div>
      ) : null}

      {props.loading && rows.length === 0 ? (
        <div role="status" aria-live="polite" style={text(13, MUTED)}>
          {webT("fleet.add.tailnetScanning")}
        </div>
      ) : rows.length === 0 ? (
        <div className="add-machine-inline-card" data-add-machine-tailnet-empty="">
          <div style={text(13, INK, 500)}>{webT("fleet.add.tailnetEmptyTitle")}</div>
          <div style={text(12, MUTED)}>{webT("fleet.add.tailnetEmptyBody")}</div>
          <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
            <Button onClick={props.onSwitchToPen}>{webT("fleet.add.pen.openTab")}</Button>
          </div>
        </div>
      ) : filtered.length === 0 ? (
        <div className="add-machine-inline-card" data-add-machine-tailnet-no-match="">
          <div style={text(13, MUTED)}>{webT("fleet.add.tailnetNoMatch", { query: query.trim() })}</div>
          <div style={{ display: "flex", justifyContent: "flex-end" }}>
            <Button onClick={() => setQuery("")}>{webT("fleet.add.clearSearch")}</Button>
          </div>
        </div>
      ) : (
        <>
          {readyRows.length > 0 ? (
            <div className="add-machine-section" data-add-machine-tailnet-ready="">
              <span className="add-machine-section-title">
                {webT("fleet.add.tailnetReadyTitle", { count: String(readyRows.length) })}
              </span>
              <div className="add-machine-group">
                {readyRows.map(({ peer }) => (
                  <button
                    key={peer.address}
                    type="button"
                    className="add-machine-peer-row"
                    data-add-machine-tailnet-peer={peer.address}
                    disabled={props.busy}
                    onClick={() => {
                      // Computers share one invite: this one must not show the last one's copy result.
                      inviteCopy.reset();
                      props.onSelectUnlinkedPeer(peer);
                    }}
                  >
                    <span className="add-machine-peer-main">
                      <LaptopIcon className="add-machine-peer-icon" />
                      <span className="add-machine-peer-text">
                        <span className="add-machine-peer-name-row">
                          <span className="add-machine-peer-name">{peer.name}</span>
                          {peer.goat ? <span className="add-machine-peer-tag">{` · ${webT("fleet.add.tailnetGoat")}`}</span> : null}
                        </span>
                        <span className="add-machine-peer-meta">
                          {` ${[peer.address, peer.os ? OS_LABEL[peer.os] : null].filter(Boolean).join(" · ")}`}
                        </span>
                      </span>
                    </span>
                    <span className="add-machine-peer-action">{webT("fleet.add.connect")}</span>
                  </button>
                ))}
              </div>
            </div>
          ) : null}

          {linkedRows.length > 0 ? (
            <div className="add-machine-section" data-add-machine-tailnet-linked-section="">
              <button
                type="button"
                className="add-machine-disclosure-btn"
                aria-expanded={isLinkedOpen}
                data-add-machine-tailnet-linked-toggle=""
                onClick={() => setLinkedExpanded(!isLinkedOpen)}
              >
                <span>{webT("fleet.add.tailnetLinkedTitle", { count: String(linkedRows.length) })}</span>
                <ChevronIcon open={isLinkedOpen} />
              </button>
              {isLinkedOpen ? (
                <div className="add-machine-group">
                  {linkedRows.map(({ peer, member }) => {
                    if (member === null) return null;
                    const displayName =
                      member.name.toLowerCase() === peer.name.toLowerCase()
                        ? member.name
                        : `${member.name} (${peer.name})`;
                    return (
                      <div
                        key={peer.address}
                        style={{ display: "flex", alignItems: "center", gap: 6 }}
                      >
                        <button
                          type="button"
                          className="add-machine-peer-row"
                          style={{ flex: "1 1 0%", minWidth: 0 }}
                          data-add-machine-tailnet-peer={peer.address}
                          data-add-machine-tailnet-linked={member.nodeId}
                          disabled={props.busy}
                          onClick={() => {
                            props.fleet?.open(member.nodeId);
                            props.onClose();
                          }}
                        >
                          <span className="add-machine-peer-main">
                            <LaptopIcon className="add-machine-peer-icon" />
                            <span className="add-machine-peer-text">
                              <span className="add-machine-peer-name">{displayName}</span>
                              <span className="add-machine-peer-meta">
                                {` ${[
                                  peer.address,
                                  webT("fleet.add.tailnetLinked"),
                                  member.online
                                    ? webT("fleet.add.tailnetLinkedOnline")
                                    : webT("fleet.add.tailnetLinkedOffline"),
                                ].join(" · ")}`}
                              </span>
                            </span>
                          </span>
                          <span className="add-machine-peer-action">{webT("fleet.add.tailnetOpen")}</span>
                        </button>
                        {member.online && props.onDispatchMachine ? (
                          <Button
                            actionId={`tailnet-dispatch:${member.nodeId}`}
                            disabled={props.busy}
                            onClick={() => props.onDispatchMachine?.({ nodeId: member.nodeId, name: member.name })}
                          >
                            {webT("fleet.add.newThreadShort")}
                          </Button>
                        ) : null}
                      </div>
                    );
                  })}
                </div>
              ) : null}
            </div>
          ) : null}
        </>
      )}
    </div>
  );
}
