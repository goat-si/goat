// Settings > Devices Phone Use setup checklist: the phone runtime, a connected phone or simulator, and
// agent phone access. It reads only this machine's device service and the phone-use skill switch: Phone
// Use never needs Computer Use, the desktop helper or macOS privacy grants.
import { useEffect, useState } from "react";
import {
  derivePhoneUseSetupChecklist,
  isBuiltInSkillDisabled,
  nextDisabledBuiltInSkills,
  type PhoneSetupDeviceState,
  type SetupRow,
  type SetupRowAction,
} from "@goat2/client";
import type { HostSettings } from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";
import { useWebT, type WebTranslationKey } from "../../i18n/index.ts";
import { SetupChecklistDialog, type SetupChecklistRowView } from "./SetupChecklistDialog.tsx";

/** While open, the checklist rereads the device state this often (a phone plugged in turns its row ready). */
export const PHONE_SETUP_POLL_MS = 3_000;

const ACTION_LABEL: Readonly<Partial<Record<SetupRowAction, WebTranslationKey>>> = {
  turn_on_device_support: "settings.devices.phoneSetup.turnOn",
  check_again: "settings.devices.phoneSetup.checkAgain",
  allow_phone_use: "settings.devices.phoneSetup.allow",
};

type DeviceClient = Pick<HostClient, "command" | "updateSettings" | "watchSettings">;

function readDeviceState(value: unknown): PhoneSetupDeviceState | null {
  if (typeof value !== "object" || value === null) return null;
  const v = value as Record<string, unknown>;
  if (typeof v["hostStatus"] !== "string" || !Array.isArray(v["devices"])) return null;
  const devices = v["devices"].flatMap((d: unknown) => {
    if (typeof d !== "object" || d === null) return [];
    const r = d as Record<string, unknown>;
    return typeof r["name"] === "string"
      ? [{ name: r["name"], booted: r["booted"] === true, physical: r["physical"] === true }]
      : [];
  });
  return { hostStatus: v["hostStatus"], agentAccessEnabled: v["agentAccessEnabled"] === true, devices };
}

export function PhoneUseSetupDialog({
  open,
  onClose,
  client,
}: {
  readonly open: boolean;
  readonly onClose: () => void;
  readonly client: DeviceClient;
}) {
  const t = useWebT();
  const [state, setState] = useState<PhoneSetupDeviceState | null>(null);
  const [settings, setSettings] = useState<HostSettings | null>(null);
  const [busyRow, setBusyRow] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [readNonce, setReadNonce] = useState(0);

  const send = async (request: Record<string, unknown>): Promise<unknown> => {
    const result = await client.command({ type: "device_settings", request } as never);
    if (!result.ok) throw new Error(result.error?.message ?? t("settings.devices.phoneSetup.error"));
    return (result.value as { deviceSettings?: unknown } | undefined)?.deviceSettings;
  };

  // oxlint-disable-next-line goat/react-effect-budget -- While open: read this machine's device state now and every few seconds, and follow the host settings feed for the phone-use skill switch.
  useEffect(() => {
    if (!open) return;
    let live = true;
    const read = () => {
      void send({ kind: "state" })
        .then((value) => {
          if (!live) return;
          const next = readDeviceState(value);
          if (next) {
            setState(next);
            setError(null);
          }
        })
        .catch(() => {
          if (live) setError(t("settings.devices.phoneSetup.error"));
        });
    };
    read();
    const timer = setInterval(() => {
      if (typeof document === "undefined" || document.visibilityState === "visible") read();
    }, PHONE_SETUP_POLL_MS);
    const stopSettings = client.watchSettings((next) => {
      if (live && next) setSettings(next);
    });
    return () => {
      live = false;
      clearInterval(timer);
      stopSettings();
    };
  }, [open, client, readNonce]);

  const phoneSkillDisabled = settings ? isBuiltInSkillDisabled(settings, "phone-use") : false;
  const list = derivePhoneUseSetupChecklist({ deviceState: state, phoneSkillDisabled }, (key, vars) => t(key, vars));

  const run = (row: SetupRow) => {
    if (!row.action || busyRow !== null) return;
    setBusyRow(row.id);
    setError(null);
    const step = async () => {
      if (row.action === "turn_on_device_support") await send({ kind: "configure", enableDeviceSupport: true });
      else if (row.action === "check_again") await send({ kind: "list" });
      else if (row.action === "allow_phone_use") {
        if (state?.agentAccessEnabled !== true) await send({ kind: "configure", enableAgentDeviceAccess: true });
        if (settings && phoneSkillDisabled) {
          const result = await client.updateSettings({
            disabledBuiltInSkills: nextDisabledBuiltInSkills(settings.disabledBuiltInSkills, "phone-use", true),
          });
          if (!result.ok) throw new Error(result.error?.message ?? t("settings.devices.phoneSetup.error"));
        }
      }
    };
    void step()
      .catch((err: unknown) => setError(err instanceof Error ? err.message : t("settings.devices.phoneSetup.error")))
      .finally(() => {
        setBusyRow(null);
        setReadNonce((n) => n + 1);
      });
  };

  const rows: SetupChecklistRowView[] = list.rows.map((row) => {
    const label = row.action ? ACTION_LABEL[row.action] : undefined;
    return {
      id: row.id,
      status: row.status,
      title: row.title,
      detail: row.detail,
      statusLabel: row.status === "waiting" ? t("settings.devices.phoneSetup.waiting") : "",
      actionLabel: label ? t(label) : null,
      actionBusy: busyRow === row.id,
    };
  });

  return (
    <SetupChecklistDialog
      open={open}
      kind="phone-use"
      title={t("settings.devices.phoneSetup.title")}
      subtitle={t("settings.devices.phoneSetup.subtitle")}
      progressLabel={t("settings.devices.phoneSetup.progress", { ready: list.readyCount, total: list.requiredCount })}
      complete={list.complete}
      rows={rows}
      readyLabel={t("settings.devices.phoneSetup.ready")}
      allSetLabel={t("settings.devices.phoneSetup.allSet")}
      doneLabel={t("settings.devices.phoneSetup.done")}
      laterLabel={t("settings.devices.phoneSetup.later")}
      closeLabel={t("settings.devices.phoneSetup.close")}
      error={error}
      onAction={(rowId) => {
        const row = list.rows.find((r) => r.id === rowId);
        if (row) run(row);
      }}
      onClose={onClose}
    />
  );
}

