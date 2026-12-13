// Advanced SSH onboarding tab: preserves full ~/.ssh/config picker, Username/Port options, key-only note,
// Saved in GOAT 2-step forget, host-key trust review, failure recovery (with Pen 2 escape hatch), and success view.
import { useId, useState } from "react";
import type { SshHostList } from "@goat2/contracts-rs";
import { HostErrorText } from "../../i18n/HostErrorText.tsx";
import { localizeHostError } from "../../i18n/hostErrors.ts";
import { useWebT } from "../../i18n/index.ts";
import { Button, INK, MUTED, FAINT, text } from "../../providers/ui.tsx";
import { isImeComposingEvent } from "../../ui-state/ime.ts";
import { OS_LABEL, SOURCE_KEY, type SshPhase } from "./types.ts";

export interface AddMachineSshTabProps {
  readonly hosts: SshHostList["hosts"];
  readonly target: string;
  readonly user: string;
  readonly portText: string;
  readonly phase: SshPhase;
  readonly busy: boolean;
  readonly canForget: boolean;
  readonly hasPenTab: boolean;
  readonly onTargetChange: (value: string) => void;
  readonly onUserChange: (value: string) => void;
  readonly onPortChange: (value: string) => void;
  readonly onSubmit: () => void;
  readonly onApprove: (trustToken?: string) => void;
  readonly onBackToForm: () => void;
  readonly onForget: (alias: string) => Promise<{ readonly ok: boolean; readonly message?: string }>;
  readonly onSwitchToPen: () => void;
}

export function AddMachineSshTab(props: AddMachineSshTabProps) {
  const webT = useWebT();
  const listId = useId();
  const [forgetting, setForgetting] = useState<string | null>(null);
  const [forgetError, setForgetError] = useState<string | null>(null);
  const saved = props.hosts.filter((h) => h.source === "goat");

  const confirmForget = async (alias: string) => {
    const res = await props.onForget(alias);
    if (!res.ok) {
      setForgetError(res.message ?? webT("fleet.add.failedGeneric"));
      return;
    }
    setForgetting(null);
    setForgetError(null);
  };

  if (props.phase.kind === "review") {
    const { result } = props.phase;
    return (
      <div className="add-machine-section" data-add-machine-ssh-review="">
        <div style={text(13, INK)}>
          {webT("fleet.add.trustBody", { host: result.target, alias: result.alias ?? result.target })}
        </div>
        <div style={text(13, MUTED)}>{webT("fleet.add.trustCheck")}</div>
        <code className="add-machine-code-plate" data-add-machine-fingerprint="">
          {`${result.hostKey?.fingerprint ?? ""} (${result.hostKey?.algorithm ?? ""})`}
        </code>
        <div style={text(12, FAINT)}>{webT("fleet.add.trustPrivate")}</div>
      </div>
    );
  }

  if (props.phase.kind === "failed") {
    const { result } = props.phase;
    return (
      <div className="add-machine-section" data-add-machine-ssh-failed="">
        <div role="alert" style={text(13, INK)}>
          {result.message ? localizeHostError(result.message) : webT("fleet.add.failedGeneric")}
        </div>
        {result.fix ? <code className="add-machine-code-plate">{result.fix}</code> : null}
        {props.hasPenTab ? (
          <div className="add-machine-notice">
            <div style={{ display: "flex", flexDirection: "column", gap: 6, width: "100%" }}>
              <span style={text(12, MUTED)}>{webT("fleet.add.sshFailedPenHint")}</span>
              <div style={{ display: "flex", justifyContent: "flex-end" }}>
                <Button onClick={props.onSwitchToPen}>{webT("fleet.add.sshFailedUsePen")}</Button>
              </div>
            </div>
          </div>
        ) : null}
      </div>
    );
  }

  if (props.phase.kind === "connected") {
    const { result } = props.phase;
    return (
      <div className="add-machine-section" data-add-machine-ssh-connected="">
        <div role="status" aria-live="polite" style={text(13, INK, 500)}>
          {webT("fleet.add.joined", { name: result.machine?.name ?? result.target })}
        </div>
        {result.prepare ? (
          <div style={text(13, MUTED)}>
            {[
              result.prepare.version ? `GOAT ${result.prepare.version}` : null,
              [OS_LABEL[result.prepare.os ?? ""] ?? result.prepare.os, result.prepare.arch].filter(Boolean).join(" ") || null,
            ]
              .filter(Boolean)
              .join(" · ")}
          </div>
        ) : null}
        {result.prepare && result.prepare.providersDiagnosed.some((p) => p.installed) ? (
          <div style={text(12, MUTED)}>
            {result.prepare.providersDiagnosed
              .filter((p) => p.installed)
              .map((p) => `${p.provider.slice(0, 1).toUpperCase()}${p.provider.slice(1)}${p.version ? ` ${p.version}` : ""}`)
              .join(" · ")}
          </div>
        ) : null}
        {result.prepare?.serviceMode === "keepalive" ? (
          <div role="note" data-add-machine-keepalive="" style={text(12, MUTED)}>
            {webT("fleet.add.keepaliveNotice")}
          </div>
        ) : null}
      </div>
    );
  }

  return (
    <div className="add-machine-section" data-add-machine-ssh-form="">
      <div style={text(13, MUTED)}>{webT("fleet.add.description")}</div>
      <label style={{ display: "flex", flexDirection: "column", gap: 6 }}>
        <span style={text(12, MUTED, 500)}>{webT("fleet.add.hostLabel")}</span>
        <input
          name="ssh-host"
          list={listId}
          className="add-machine-input"
          value={props.target}
          disabled={props.busy}
          autoComplete="off"
          spellCheck={false}
          placeholder={webT("fleet.add.hostPlaceholder")}
          onChange={(e) => props.onTargetChange(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !isImeComposingEvent(e) && !props.busy) props.onSubmit();
          }}
        />
        <datalist id={listId}>
          {props.hosts.map((h) => (
            <option key={h.target} value={h.target} label={webT(SOURCE_KEY[h.source])} />
          ))}
        </datalist>
      </label>

      <div style={{ display: "flex", gap: 10 }}>
        <label style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 6 }}>
          <span style={text(12, MUTED, 500)}>{webT("fleet.add.userLabel")}</span>
          <input
            name="ssh-user"
            className="add-machine-input"
            value={props.user}
            disabled={props.busy}
            autoComplete="off"
            spellCheck={false}
            placeholder={webT("fleet.add.userPlaceholder")}
            onChange={(e) => props.onUserChange(e.target.value)}
          />
        </label>
        <label style={{ display: "flex", flexDirection: "column", gap: 6, width: 96 }}>
          <span style={text(12, MUTED, 500)}>{webT("fleet.add.portLabel")}</span>
          <input
            name="ssh-port"
            className="add-machine-input add-machine-input-mono"
            value={props.portText}
            disabled={props.busy}
            inputMode="numeric"
            placeholder="22"
            onChange={(e) => props.onPortChange(e.target.value)}
          />
        </label>
      </div>

      <div style={text(12, FAINT)}>{webT("fleet.add.keysOnly")}</div>
      <div style={text(12, MUTED)}>
        {webT("fleet.add.sshWindowsSetup")}{" "}
        <a
          className="add-machine-help-link"
          href="https://learn.microsoft.com/windows-server/administration/openssh/openssh_install_firstuse"
          target="_blank"
          rel="noreferrer"
        >
          {webT("fleet.add.sshWindowsGuide")}
        </a>
      </div>

      {props.phase.kind === "form" && props.phase.error ? (
        <div role="alert" className="add-machine-alert">
          <HostErrorText message={props.phase.error} />
        </div>
      ) : null}

      {props.phase.kind === "connecting" ? (
        <div role="status" aria-live="polite" style={text(13, MUTED)}>
          {props.phase.approving ? webT("fleet.add.connectingApproved") : webT("fleet.add.connecting")}
        </div>
      ) : null}

      {props.phase.kind === "form" && props.canForget && saved.length > 0 ? (
        <div data-add-machine-saved="" className="add-machine-section" style={{ paddingTop: 6 }}>
          <hr className="add-machine-divider" />
          <span className="add-machine-section-title">{webT("fleet.add.savedTitle")}</span>
          <div className="add-machine-group">
            {saved.map((h) =>
              forgetting === h.target ? (
                <div key={h.target} style={{ padding: "10px 12px", display: "flex", flexDirection: "column", gap: 8 }}>
                  <div style={text(13, INK)}>{webT("fleet.add.forgetConfirm", { alias: h.target })}</div>
                  {forgetError ? (
                    <div role="alert" className="add-machine-alert">
                      <HostErrorText message={forgetError} />
                    </div>
                  ) : null}
                  <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
                    <Button onClick={() => setForgetting(null)}>{webT("fleet.add.cancel")}</Button>
                    <Button danger onClick={() => void confirmForget(h.target)}>
                      {webT("fleet.add.forgetHost")}
                    </Button>
                  </div>
                </div>
              ) : (
                <div key={h.target} className="add-machine-peer-row" style={{ cursor: "default" }}>
                  <span className="add-machine-peer-name">{h.target}</span>
                  <Button onClick={() => setForgetting(h.target)}>{webT("fleet.add.forget")}</Button>
                </div>
              ),
            )}
          </div>
        </div>
      ) : null}
    </div>
  );
}
