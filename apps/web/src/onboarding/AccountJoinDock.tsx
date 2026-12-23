// Local desktop dock for approving or denying a new machine signing into the same GOAT account on
// a locked Pen 2 mesh (`host_status.accountJoinApprovals` -> `account_join_answer`).
// Zero useEffects: uses `useSyncExternalStore` over `client.watchHostStatus`.
import { useState, useSyncExternalStore } from "react";
import type { AccountJoinApprovalRequest } from "@goat2/contracts-rs";
import type { PhoneAccountAdmitRequest } from "../auth/cloudAccountApi.ts";
import type { HostClient } from "../host/client";
import { useOptionalHostClient } from "../host/HostProvider";
import { getCloudAccountHttpBridge, useCloudAccountStore } from "../auth/cloudAccountClient.ts";
import { clearDeniedJoin, fetchDeniedJoins, isRouteMissing, sameDeniedComputer } from "../auth/cloudAccountRecoveryApi.ts";
import { useDisplacedCornerNotice } from "../auth/FleetResetDisplacedBanner.tsx";
import { useWebT } from "../i18n/index.ts";
import { HomeAdmissionCard } from "./HomeAdmissionCard.tsx";
import { JoinDeniedUndoBar, type DeniedUndo } from "./JoinDeniedUndoBar.tsx";
import {
  disabledStyle,
  dockCardStyle,
  dockHeadingStyle,
  eyebrowStyle,
  headerStackStyle,
  insetPanelStyle,
  primaryButtonStyle,
  secondaryButtonStyle,
  subtitleStyle,
} from "./onboardingStyles.ts";
import { phoneAccountAdmitsStore } from "./phoneAccountAdmitsStore.ts";
import { formatSignPubFingerprint, phoneSignKeyBindsStore } from "./phoneSignKeyBindsStore.ts";

const NO_APPROVALS: ReadonlyArray<AccountJoinApprovalRequest> = [];
type ApprovalsStore = {
  readonly subscribe: (cb: () => void) => () => void;
  readonly get: () => ReadonlyArray<AccountJoinApprovalRequest>;
};
const stores = new WeakMap<HostClient, ApprovalsStore>();
const NONE: ApprovalsStore = { subscribe: () => () => {}, get: () => NO_APPROVALS };

function approvalsStore(client: HostClient): ApprovalsStore {
  let store = stores.get(client);
  if (!store) {
    let requests: ReadonlyArray<AccountJoinApprovalRequest> = NO_APPROVALS;
    store = {
      subscribe: (cb) =>
        client.watchHostStatus((status) => {
          const next = status?.accountJoinApprovals ?? NO_APPROVALS;
          if (JSON.stringify(next) !== JSON.stringify(requests)) {
            requests = next.length === 0 ? NO_APPROVALS : next;
          }
          cb();
        }),
      get: () => requests,
    };
    stores.set(client, store);
  }
  return store;
}

interface DeniedComputer {
  readonly id: string;
  readonly fingerprint: string;
  readonly name: string;
}

/**
 * How long this computer blocks the one just denied. undefined: it cannot be taken back here (an older host or Pen does
 * not list it). null: it can, but the host did not say for how long.
 */
async function blockedFor(computer: DeniedComputer): Promise<number | null | undefined> {
  const { config, fetchImpl } = getCloudAccountHttpBridge();
  if (!config) return undefined;
  try {
    const entry = (await fetchDeniedJoins(config, fetchImpl)).find((denied) => sameDeniedComputer(denied, computer));
    return entry ? entry.deniedUntilMs - Date.now() : undefined;
  } catch (err) {
    return isRouteMissing(err) ? undefined : null;
  }
}

export function AccountJoinDock() {
  const webT = useWebT();
  const client = useOptionalHostClient();
  const store = client ? approvalsStore(client) : NONE;
  const requests = useSyncExternalStore(store.subscribe, store.get, store.get);
  const phoneAdmits = useSyncExternalStore(
    phoneAccountAdmitsStore.subscribe,
    phoneAccountAdmitsStore.getSnapshot,
    phoneAccountAdmitsStore.getSnapshot,
  );
  const signKeyBinds = useSyncExternalStore(
    phoneSignKeyBindsStore.subscribe,
    phoneSignKeyBindsStore.getSnapshot,
    phoneSignKeyBindsStore.getSnapshot,
  );
  const [answered, setAnswered] = useState<Readonly<Record<string, "allow" | "deny">>>({});
  const [absentIds, setAbsentIds] = useState<ReadonlySet<string>>(() => new Set());
  const [undos, setUndos] = useState<ReadonlyArray<DeniedUndo & { readonly computer: DeniedComputer }>>([]);
  // The sign-in gate shows the notice itself; the corner has it for a person who went on without signing in, or signed in.
  const displaced = useCloudAccountStore((s) => (s.skippedLocal === true || s.data?.authenticated === true ? (s.data?.fleetResetDisplaced ?? null) : null), client !== null);
  const displacedNotice = useDisplacedCornerNotice(displaced);

  const setUndoState = (requestId: string, state: DeniedUndo["state"]) =>
    setUndos((prev) => prev.map((undo) => (undo.requestId === requestId ? { ...undo, state } : undo)));
  const closeUndo = (requestId: string) => setUndos((prev) => prev.filter((undo) => undo.requestId !== requestId));
  const offerUndo = async (computer: DeniedComputer) => {
    const blockedForMs = await blockedFor(computer);
    if (blockedForMs === undefined) return;
    setUndos((prev) => [
      ...prev.filter((undo) => undo.requestId !== computer.id),
      { requestId: computer.id, name: computer.name, blockedForMs, state: "offered", computer },
    ]);
  };
  const undoDenial = async (computer: DeniedComputer) => {
    const { config, fetchImpl } = getCloudAccountHttpBridge();
    setUndoState(computer.id, "clearing");
    try {
      if (!config) throw new Error("Not connected to the host.");
      await clearDeniedJoin(config, computer, fetchImpl);
    } catch {
      setUndoState(computer.id, "failed");
      return;
    }
    // The same computer asks again under the same id, so its card must not keep the old answer.
    setAnswered((prev) => {
      const next = { ...prev };
      delete next[computer.id];
      return next;
    });
    setAbsentIds((prev) => {
      const next = new Set(prev);
      next.delete(computer.id);
      return next;
    });
    setUndoState(computer.id, "undone");
  };

  const answer = async (request: AccountJoinApprovalRequest, accept: boolean) => {
    if (client === null) return;
    const id = request.id;
    setAnswered((prev) => ({ ...prev, [id]: accept ? "allow" : "deny" }));
    const result = await client.accountJoinAnswer(id, accept);
    if (!result.ok) {
      setAnswered((prev) => {
        const next = { ...prev };
        delete next[id];
        return next;
      });
    } else if (result.value.state === "absent") {
      setAbsentIds((prev) => {
        const next = new Set(prev);
        next.add(id);
        return next;
      });
    } else if (!accept) {
      await offerUndo({ id, fingerprint: request.fingerprint, name: request.name });
    }
  };

  const answerPhoneAdmit = async (phoneReq: PhoneAccountAdmitRequest, accept: boolean) => {
    const id = phoneReq.id;
    setAnswered((prev) => ({ ...prev, [id]: accept ? "allow" : "deny" }));
    const result = await phoneAccountAdmitsStore.answer(id, accept);
    if (!result.ok) {
      setAnswered((prev) => {
        const next = { ...prev };
        delete next[id];
        return next;
      });
    } else if (result.state === "absent") {
      setAbsentIds((prev) => {
        const next = new Set(prev);
        next.add(id);
        return next;
      });
    } else if (!accept) {
      await offerUndo({ id, fingerprint: phoneReq.fingerprint, name: phoneReq.deviceName });
    }
  };

  const answerSignKeyBind = async (bindId: string, accept: boolean) => {
    const key = `bind:${bindId}`;
    setAnswered((prev) => ({ ...prev, [key]: accept ? "allow" : "deny" }));
    const result = await phoneSignKeyBindsStore.answer(bindId, accept);
    if (!result.ok) {
      setAnswered((prev) => {
        const next = { ...prev };
        delete next[key];
        return next;
      });
    } else {
      setAbsentIds((prev) => {
        const next = new Set(prev);
        next.add(key);
        return next;
      });
    }
  };

  const visibleRequests = requests.filter((request) => !absentIds.has(request.id));
  const visiblePhoneAdmits = phoneAdmits.filter((request) => !absentIds.has(request.id));
  const visibleSignKeyBinds = signKeyBinds.filter((bind) => !absentIds.has(`bind:${bind.bindId}`));
  if (
    client === null ||
    (visibleRequests.length === 0 &&
      visiblePhoneAdmits.length === 0 &&
      visibleSignKeyBinds.length === 0 &&
      undos.length === 0 &&
      displacedNotice === null)
  ) {
    return null;
  }

  return (
    <div
      data-account-join-dock=""
      style={{
        position: "fixed",
        right: 20,
        bottom: 20,
        zIndex: 905,
        display: "flex",
        flexDirection: "column",
        gap: 12,
        maxWidth: 380,
        maxHeight: "calc(100vh - 40px)",
        overflowY: "auto",
      }}
    >
      {displacedNotice}
      {undos.map((undo) => (
        <JoinDeniedUndoBar
          key={"undo-" + undo.requestId}
          undo={undo}
          onUndo={() => void undoDenial(undo.computer)}
          onClose={() => closeUndo(undo.requestId)}
        />
      ))}
      {visibleRequests.map((request) => (
        <HomeAdmissionCard
          key={request.id}
          request={{
            id: request.id,
            machineName: request.name,
            platform: "",
            source: "account",
            sasCode: request.id,
            accountEmail: request.email ?? null,
            fingerprint: request.fingerprint,
          }}
          pendingAction={answered[request.id] ?? null}
          onAllow={() => void answer(request, true)}
          onDeny={() => void answer(request, false)}
        />
      ))}
      {visiblePhoneAdmits.map((phoneReq) => (
        <HomeAdmissionCard
          key={`phone-${phoneReq.id}`}
          request={{
            id: phoneReq.id,
            machineName: phoneReq.deviceName,
            platform: phoneReq.platform,
            source: "account",
            sasCode: phoneReq.code,
            accountEmail: phoneReq.email ?? null,
            fingerprint: phoneReq.fingerprint,
          }}
          pendingAction={answered[phoneReq.id] ?? null}
          onAllow={() => void answerPhoneAdmit(phoneReq, true)}
          onDeny={() => void answerPhoneAdmit(phoneReq, false)}
        />
      ))}
      {visibleSignKeyBinds.map((bind) => {
        const pendingAction = answered[`bind:${bind.bindId}`] ?? null;
        const busy = pendingAction !== null;
        return (
          <section
            key={`sign-key-bind-${bind.bindId}`}
            role="region"
            data-phone-sign-key-bind-card={bind.bindId}
            aria-label={webT("onboarding.signKeyBind.eyebrow")}
            aria-busy={busy}
            style={dockCardStyle}
          >
            <header style={headerStackStyle}>
              <p style={eyebrowStyle}>{webT("onboarding.signKeyBind.eyebrow")}</p>
              <h2 style={dockHeadingStyle}>
                {webT("onboarding.signKeyBind.title", { phoneName: bind.phoneName })}
              </h2>
              <p style={subtitleStyle}>{webT("onboarding.signKeyBind.subtitle")}</p>
            </header>

            <dl
              style={{
                ...insetPanelStyle,
                margin: 0,
                display: "grid",
                gridTemplateColumns: "auto 1fr",
                columnGap: 16,
                rowGap: 6,
                alignItems: "baseline",
              }}
            >
              <dt style={{ fontSize: 12, lineHeight: "16px", color: "var(--goat2-faint)" }}>
                {webT("onboarding.signKeyBind.phoneLabel")}
              </dt>
              <dd
                style={{
                  margin: 0,
                  fontSize: 13,
                  lineHeight: "18px",
                  fontWeight: 500,
                  color: "var(--goat2-ink)",
                  textAlign: "right",
                  overflowWrap: "anywhere",
                }}
              >
                {bind.phoneName}
              </dd>
              <dt style={{ fontSize: 12, lineHeight: "16px", color: "var(--goat2-faint)" }}>
                {webT("onboarding.signKeyBind.keyLabel")}
              </dt>
              <dd
                data-phone-sign-key-fingerprint=""
                style={{
                  margin: 0,
                  fontFamily: "ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace",
                  fontSize: 12,
                  lineHeight: "18px",
                  fontWeight: 500,
                  fontVariantNumeric: "tabular-nums",
                  color: "var(--goat2-ink)",
                  textAlign: "right",
                }}
              >
                {formatSignPubFingerprint(bind.signPub)}
              </dd>
            </dl>

            <div style={{ display: "flex", gap: 10 }}>
              <button
                type="button"
                data-phone-sign-key-deny={bind.bindId}
                disabled={busy}
                onClick={() => void answerSignKeyBind(bind.bindId, false)}
                style={{ ...secondaryButtonStyle, flex: "1 1 0%", ...disabledStyle(busy) }}
              >
                {pendingAction === "deny"
                  ? webT("onboarding.j4.working")
                  : webT("onboarding.signKeyBind.declineAction")}
              </button>
              <button
                type="button"
                data-phone-sign-key-approve={bind.bindId}
                disabled={busy}
                onClick={() => void answerSignKeyBind(bind.bindId, true)}
                style={{ ...primaryButtonStyle, flex: "1 1 0%", ...disabledStyle(busy) }}
              >
                {pendingAction === "allow"
                  ? webT("onboarding.j4.working")
                  : webT("onboarding.signKeyBind.approveAction")}
              </button>
            </div>
          </section>
        );
      })}
    </div>
  );
}
