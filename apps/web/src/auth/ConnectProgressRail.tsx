// Recessed Precision 3-step progress rail (Sign in -> Connect -> Ready) and post-join Ready panel
// for CloudAuthGate. Pure monochrome ink (FE-COLOR-RESTRAINT-01), 12px floor, 400/500/600 weights.
import type { MachineRef } from "@goat2/contracts-rs";
import { CheckIcon } from "../solarEntry.ts";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import {
  FONT,
  INK,
  MUTED,
  PRIMARY_BTN,
  SECONDARY_BTN,
  SUCCESS_BOX,
} from "./authGateStyles.ts";

const UPCOMING_TRACK = "color-mix(in srgb, var(--onb-fg-muted) 28%, transparent)";

export type ConnectRailStep = 1 | 2 | 3;

const RAIL_STEPS: ReadonlyArray<{ readonly step: ConnectRailStep; readonly labelKey: WebTranslationKey }> = [
  { step: 1, labelKey: "authGate.rail.signIn" },
  { step: 2, labelKey: "authGate.rail.connect" },
  { step: 3, labelKey: "authGate.rail.ready" },
];

export function ConnectProgressRail({ step }: { readonly step: ConnectRailStep }) {
  const tr = useWebT();
  return (
    <nav
      aria-label={tr("authGate.rail.ariaLabel")}
      data-connect-progress-rail={String(step)}
      style={{
        display: "grid",
        gridTemplateColumns: "repeat(3, minmax(0, 1fr))",
        gap: 8,
      }}
    >
      {RAIL_STEPS.map((item) => {
        const done = item.step < step;
        const active = item.step === step;
        return (
          <div
            key={item.step}
            aria-current={active ? "step" : undefined}
            data-connect-rail-step={String(item.step)}
            data-connect-rail-state={done ? "done" : active ? "active" : "upcoming"}
            style={{
              display: "flex",
              flexDirection: "column",
              gap: 6,
              minWidth: 0,
            }}
          >
            <div
              aria-hidden="true"
              style={{
                height: 2,
                borderRadius: 999,
                backgroundColor: active || done ? INK : UPCOMING_TRACK,
                opacity: done ? 0.65 : 1,
              }}
            />
            <span
              style={{
                display: "inline-flex",
                alignItems: "center",
                gap: 4,
                fontFamily: FONT,
                fontSize: 12,
                lineHeight: "16px",
                fontWeight: active ? 600 : done ? 500 : 400,
                color: active || done ? INK : MUTED,
                opacity: done ? 0.8 : 1,
                whiteSpace: "nowrap",
                overflow: "hidden",
                textOverflow: "ellipsis",
              }}
            >
              <span style={{ overflow: "hidden", textOverflow: "ellipsis" }}>
                {tr(item.labelKey)}
              </span>
              {done ? <CheckIcon size={12} style={{ flexShrink: 0 }} /> : null}
            </span>
          </div>
        );
      })}
    </nav>
  );
}

export function MeshJoinReadyCard({
  remoteMachine,
  onDispatch,
  onContinue,
}: {
  readonly remoteMachine: MachineRef | null;
  readonly onDispatch: (machine: MachineRef) => void;
  readonly onContinue: () => void;
}) {
  const tr = useWebT();
  return (
    <div
      data-auth-gate-mesh-ready=""
      style={{ display: "flex", flexDirection: "column", gap: 12 }}
    >
      <div role="status" className="goat2-onb-copy" style={SUCCESS_BOX}>
        {remoteMachine
          ? tr("authGate.meshJoinReadyWithMachine", { machine: remoteMachine.name || remoteMachine.nodeId })
          : tr("authGate.meshJoinJoined")}
      </div>
      {remoteMachine ? (
        <>
          <button
            type="button"
            className="goat2-onb-btn-primary"
            data-auth-gate-dispatch={remoteMachine.nodeId}
            onClick={() => onDispatch(remoteMachine)}
            style={PRIMARY_BTN}
          >
            {tr("fleet.add.startThreadOn", { name: remoteMachine.name || remoteMachine.nodeId })}
          </button>
          <button
            type="button"
            className="goat2-onb-btn-secondary"
            data-auth-gate-continue=""
            onClick={onContinue}
            style={SECONDARY_BTN}
          >
            {tr("authGate.continueToApp")}
          </button>
        </>
      ) : (
        <button
          type="button"
          className="goat2-onb-btn-primary"
          data-auth-gate-continue=""
          onClick={onContinue}
          style={PRIMARY_BTN}
        >
          {tr("authGate.startFirstThread")}
        </button>
      )}
    </div>
  );
}
