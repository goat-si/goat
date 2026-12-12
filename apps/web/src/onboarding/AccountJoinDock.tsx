// Local desktop dock for approving or denying a new machine signing into the same GOAT account on
// a locked Pen 2 mesh (`host_status.accountJoinApprovals` -> `account_join_answer`).
// Zero useEffects: uses `useSyncExternalStore` over `client.watchHostStatus`.
import { useState, useSyncExternalStore } from "react";
import type { AccountJoinApprovalRequest } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client";
import { useOptionalHostClient } from "../host/HostProvider";
import { useWebT } from "../i18n/index.ts";
import { HomeAdmissionCard } from "./HomeAdmissionCard.tsx";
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

  const answer = async (id: string, accept: boolean) => {
    if (client === null) return;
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
    }
  };

  const answerPhoneAdmit = async (id: string, accept: boolean) => {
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
    (visibleRequests.length === 0 && visiblePhoneAdmits.length === 0 && visibleSignKeyBinds.length === 0)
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
          onAllow={(id) => void answer(id, true)}
          onDeny={(id) => void answer(id, false)}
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
          onAllow={(id) => void answerPhoneAdmit(id, true)}
          onDeny={(id) => void answerPhoneAdmit(id, false)}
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
