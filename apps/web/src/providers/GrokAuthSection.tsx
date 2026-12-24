// Settings > Providers Grok dual-slot auth switch & Private Inference guard controls.
// Both slots persist simultaneously in isolated GROK_HOME folders (grok-unified / grok-legacy-sub)
// with zero re-login on switch and zero collision against ~/.grok or ~/.opencodex.
import "../i18n/groups/providers.ts";
import { useState } from "react";
import type { ServerProviderEntry } from "./wire.ts";
import { useAction, useProviderCall } from "./context.tsx";
import { Button, DotMark, ErrorLine, FAINT, INK, MUTED, Row, Section, Toggle, text } from "./ui.tsx";
import { useWebT } from "../i18n/index.ts";

export const GROK_UNIFIED_OAUTH_METHOD_ID = "grok-unified-oauth";
export const GROK_LEGACY_SUB_OAUTH_METHOD_ID = "grok-legacy-sub-oauth";

function baseWireInstance(e: ServerProviderEntry) {
  return {
    instanceId: e.instanceId,
    driver: e.driver,
    enabled: e.enabled,
    ...(e.displayName ? { displayName: e.displayName } : {}),
    ...(e.acpAgentId ? { acpAgentId: e.acpAgentId } : {}),
  };
}

export function GrokAuthSection({
  e,
  onSignIn,
  signInBusy = false,
}: {
  e: ServerProviderEntry;
  onSignIn: (methodId: string) => void;
  /** The account section is starting, cancelling or answering a sign-in. */
  signInBusy?: boolean;
}) {
  const tr = useWebT();
  const call = useProviderCall();
  const act = useAction();
  const [legacyBinaryDraft, setLegacyBinaryDraft] = useState("");

  if (e.driver !== "grok") return null;

  const config = e.config ?? [];
  const legacySubOn = config.includes("grokLegacySub");
  const legacyBinaryPinned = config.includes("grokLegacyBinaryPath");
  const privateInferenceOn = config.includes("grokPrivateInference");
  const unifiedSignedIn = config.includes("grokSlotUnifiedSignedIn");
  const legacySignedIn = config.includes("grokSlotLegacySubSignedIn");
  const ocxDetected = config.includes("grokOcxDetected");
  const busy = act.busy !== null || signInBusy;

  const patchConfig = (actionKey: string, patch: Record<string, string | null>) =>
    act.run(actionKey, () =>
      call("goat2.setProviderInstance", {
        ...baseWireInstance(e),
        config: patch,
      }),
    );

  const signInSlot = (methodId: string) => onSignIn(methodId);

  return (
    <Section title={tr("providers.grokDualAuth.sectionTitle")}>
      <Row
        label={tr("providers.grokDualAuth.legacySwitchLabel")}
        actions={(
          <Toggle
            on={legacySubOn}
            label={tr("providers.grokDualAuth.legacySwitchLabel")}
            disabled={busy}
            onChange={(on) =>
              void patchConfig("grok-legacy-sub", {
                grokLegacySub: on ? "true" : "false",
              })
            }
          />
        )}
      >
        <span style={text(12, FAINT)}>{tr("providers.grokDualAuth.legacySwitchHint")}</span>
      </Row>

      <Row
        label={tr("providers.grokDualAuth.unifiedSlot")}
        actions={(
          <Button
            actionId="grok-signin-unified"
            disabled={busy}
            onClick={() => signInSlot(GROK_UNIFIED_OAUTH_METHOD_ID)}
          >
            {tr("providers.grokDualAuth.signInSlot")}
          </Button>
        )}
      >
        <span
          data-grok-slot-status="unified"
          data-signed-in={unifiedSignedIn ? "true" : "false"}
          data-active={!legacySubOn ? "true" : "false"}
          style={{ alignItems: "center", display: "inline-flex", gap: 6 }}
        >
          <DotMark dot={unifiedSignedIn ? "green" : "grey"} />
          <span style={text(13, INK)}>
            {unifiedSignedIn
              ? tr("providers.grokDualAuth.slotSignedIn")
              : tr("providers.grokDualAuth.slotNotSignedIn")}
          </span>
          {!legacySubOn ? (
            <span style={text(12, MUTED)}>
              {"· "}
              {tr("providers.grokDualAuth.slotActive")}
            </span>
          ) : null}
        </span>
      </Row>

      <Row
        label={tr("providers.grokDualAuth.legacySlot")}
        actions={(
          <Button
            actionId="grok-signin-legacy-sub"
            disabled={busy}
            onClick={() => signInSlot(GROK_LEGACY_SUB_OAUTH_METHOD_ID)}
          >
            {tr("providers.grokDualAuth.signInSlot")}
          </Button>
        )}
      >
        <span
          data-grok-slot-status="legacy-sub"
          data-signed-in={legacySignedIn ? "true" : "false"}
          data-active={legacySubOn ? "true" : "false"}
          style={{ alignItems: "center", display: "inline-flex", gap: 6 }}
        >
          <DotMark dot={legacySignedIn ? "green" : "grey"} />
          <span style={text(13, INK)}>
            {legacySignedIn
              ? tr("providers.grokDualAuth.slotSignedIn")
              : tr("providers.grokDualAuth.slotNotSignedIn")}
          </span>
          {legacySubOn ? (
            <span style={text(12, MUTED)}>
              {"· "}
              {tr("providers.grokDualAuth.slotActive")}
            </span>
          ) : null}
        </span>
      </Row>

      {legacySubOn || legacyBinaryPinned ? (
        <Row
          label={tr("providers.grokDualAuth.legacyBinaryLabel")}
          actions={
            legacyBinaryPinned ? (
              <Button
                actionId="grok-legacy-bin-clear"
                disabled={busy}
                onClick={() =>
                  void patchConfig("grok-legacy-bin-clear", {
                    grokLegacyBinaryPath: null,
                  })
                }
              >
                {tr("providers.action.useDefault")}
              </Button>
            ) : (
              <Button
                actionId="grok-legacy-bin-set"
                disabled={busy || !legacyBinaryDraft.trim()}
                onClick={() =>
                  void patchConfig("grok-legacy-bin-set", {
                    grokLegacyBinaryPath: legacyBinaryDraft.trim(),
                  }).then((ok) => {
                    if (ok) setLegacyBinaryDraft("");
                  })
                }
              >
                {tr("providers.action.set")}
              </Button>
            )
          }
        >
          {legacyBinaryPinned ? (
            <span style={text(13, MUTED)}>{tr("providers.grokDualAuth.legacyBinarySet")}</span>
          ) : (
            <input
              aria-label={tr("providers.grokDualAuth.legacyBinaryLabel")}
              value={legacyBinaryDraft}
              placeholder={tr("providers.grokDualAuth.legacyBinaryPlaceholder")}
              autoComplete="off"
              disabled={busy}
              onChange={(ev) => setLegacyBinaryDraft(ev.target.value)}
              style={{
                all: "unset",
                boxSizing: "border-box",
                width: "100%",
                height: 28,
                paddingInline: 8,
                borderRadius: "calc(var(--radius-control) - 2px)",
                boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
                opacity: busy ? 0.6 : 1,
                ...text(13),
              }}
            />
          )}
        </Row>
      ) : null}

      <Row
        label={tr("providers.grokDualAuth.privateInferenceLabel")}
        actions={(
          <Toggle
            on={privateInferenceOn}
            label={tr("providers.grokDualAuth.privateInferenceLabel")}
            disabled={busy}
            onChange={(on) =>
              void patchConfig("grok-private-inference", {
                grokPrivateInference: on ? "true" : "false",
              })
            }
          />
        )}
      >
        <span style={text(12, FAINT)}>{tr("providers.grokDualAuth.privateInferenceHint")}</span>
      </Row>

      {ocxDetected ? (
        <div
          data-grok-ocx-detected=""
          style={{
            alignItems: "center",
            backgroundColor: "var(--goat2-banner-info-bg, #F4F7FE)",
            borderRadius: "calc(var(--radius-control) - 2px)",
            display: "flex",
            gap: 8,
            paddingBlock: 8,
            paddingInline: 12,
          }}
        >
          <DotMark dot="blue" />
          <span style={text(12, MUTED)}>{tr("providers.grokDualAuth.ocxDetected")}</span>
        </div>
      ) : null}

      <ErrorLine error={act.error} />
    </Section>
  );
}
