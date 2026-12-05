import type { DevicePlatform, DeviceServiceState, EnvironmentId } from "@goat/contracts";
import { useEffect, useId, useRef, useState } from "react";
import { useWebT } from "../../../../i18n/index.ts";
import { CheckIcon, CircleAlertIcon, SmartphoneIcon } from "../../../components/solar";
import { Button } from "../../../components/ui/button";
import { Input } from "../../../components/ui/input";
import { Dialog, DialogPopup, DialogHeader, DialogTitle, DialogDescription, DialogPanel, DialogFooter } from "../../../components/ui/dialog";
import { Switch } from "../../../components/ui/switch";
import { useAtomCommand } from "../../../state/use-atom-command";
import { deviceEnvironment, readDevicePhysicalMeta, readProjectAgentAccess, type PhysicalIosDeviceInfo } from "../../state/device";

const primary = "bg-foreground text-background hover:bg-foreground/90 border-foreground";
const validAddress = (value: string) => {
  const match = /^(?:\[[^\]\s]+\]|[^\s:]+):(\d{1,5})$/u.exec(value.trim());
  return !!match && Number(match[1]) > 0 && Number(match[1]) <= 65535;
};

type PairedStatus =
  | { readonly kind: "off" }
  | { readonly kind: "apple-enabled"; readonly udid: string }
  | { readonly kind: "apple-unknown" }
  | { readonly kind: "android-enabled" };

type Props = { open: boolean; onOpenChange: (open: boolean) => void; environmentId: EnvironmentId; state: DeviceServiceState; canConfigure: boolean; initialTab?: "apple" | "android" };
export function DeviceAuthModal({ open, onOpenChange, environmentId, state, canConfigure, initialTab = "apple" }: Props) {
  const t = useWebT();
  const headingRef = useRef<HTMLHeadingElement>(null);
  const id = useId();
  const [tab, setTab] = useState(initialTab);
  const [wifi, setWifi] = useState(true);
  const [address, setAddress] = useState("");
  const [connectAddress, setConnectAddress] = useState("");
  const [pairingCode, setPairingCode] = useState("");
  const [pending, setPending] = useState<"wifi" | "pair" | "connect" | "disable-control" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [pairedStatus, setPairedStatus] = useState<PairedStatus | null>(null);
  const [duplicate, setDuplicate] = useState(false);
  const [physicalDevices, setPhysicalDevices] = useState<PhysicalIosDeviceInfo[]>([]);
  const pair = useAtomCommand(deviceEnvironment.adbPair, { reportFailure: false });
  const connect = useAtomCommand(deviceEnvironment.adbConnect, { reportFailure: false });
  const pairWifi = useAtomCommand(deviceEnvironment.physicalPairWifi, { reportFailure: false });
  const controlMode = useAtomCommand(deviceEnvironment.physicalControlMode, { reportFailure: false });
  const physicalList = useAtomCommand(deviceEnvironment.physicalList, { reportFailure: false });
  const listedApple = physicalDevices.find((device) => device.transport === "usb");
  const fallbackApple = state.devices.find((device) => device.platform === "ios" && device.physical && readDevicePhysicalMeta(device).transport === "usb" && !physicalDevices.some((item) => item.udid === device.id && item.transport === "wifi"));
  const apple = listedApple
    ? { id: listedApple.udid, name: listedApple.name, allowControl: listedApple.allowControl }
    : fallbackApple
      ? { id: fallbackApple.id, name: fallbackApple.name, allowControl: readDevicePhysicalMeta(fallbackApple).allowControl }
      : undefined;
  // oxlint-disable-next-line goat/react-effect-budget -- Refresh physical USB discovery while the Apple dialog is open and discard stale responses.
  useEffect(() => {
    if (!open || tab !== "apple" || state.hostStatus !== "ready") { setPhysicalDevices([]); return; }
    let active = true;
    void physicalList({ environmentId, input: {} }).then((result) => { if (active && result._tag === "Success") setPhysicalDevices(result.value); });
    return () => { active = false; };
  }, [open, tab, state.hostStatus, environmentId]);
  useEffect(() => { if (!open) setPairingCode(""); }, [open]);
  useEffect(() => () => { setPairingCode(""); }, []);
  const resetFeedback = () => { setError(null); setPairedStatus(null); setDuplicate(false); };
  const close = (next: boolean) => { if (!next) { setPairingCode(""); resetFeedback(); } onOpenChange(next); };
  const doPair = async () => {
    if (!validAddress(address)) { setError(t("deviceAuth.invalidAddress")); return; }
    if (!/^\d{6}$/u.test(pairingCode)) { setError(t("deviceAuth.invalidCode")); return; }
    setPending("pair"); setError(null); setPairedStatus(null);
    try {
      const result = await pair({ environmentId, input: { address: address.trim(), pairingCode } });
      if (result._tag === "Failure") { setError(t("deviceAuth.pairFailed")); return; }
      setPairingCode("");
      const anyProjectGrant = Object.values(readProjectAgentAccess(state)).some(Boolean);
      setPairedStatus(!state.agentAccessEnabled && !anyProjectGrant ? { kind: "off" } : { kind: "android-enabled" });
    } finally { setPending(null); }
  };
  const doConnect = async () => {
    if (!validAddress(connectAddress)) { setError(t("deviceAuth.invalidAddress")); return; }
    setPending("connect"); setError(null);
    try {
      const result = await connect({ environmentId, input: { address: connectAddress.trim() } });
      if (result._tag === "Failure") setError(t("deviceAuth.connectFailed"));
      else setDuplicate(result.value.duplicateTransport === true);
    } finally { setPending(null); }
  };
  const doWifi = async () => {
    if (!apple) return;
    setPending("wifi"); setError(null); setPairedStatus(null);
    try {
      const result = await pairWifi({ environmentId, input: { udid: apple.id, enabled: wifi } });
      if (result._tag === "Failure") { setError(t("deviceAuth.pairFailed")); return; }
      if (!wifi) return;
      let confirmedAllowControl: boolean | null = null;
      const refreshed = await physicalList({ environmentId, input: {} });
      if (refreshed._tag === "Success") {
        setPhysicalDevices(refreshed.value);
        const matched = refreshed.value.find((item) => item.udid === apple.id);
        if (matched) confirmedAllowControl = matched.allowControl;
      }
      if (confirmedAllowControl === false) setPairedStatus({ kind: "off" });
      else if (confirmedAllowControl === true) setPairedStatus({ kind: "apple-enabled", udid: apple.id });
      else setPairedStatus({ kind: "apple-unknown" });
    } finally { setPending(null); }
  };
  const doDisableAppleControl = async (udid: string) => {
    setPending("disable-control"); setError(null);
    try {
      const result = await controlMode({ environmentId, input: { udid, allowControl: false } });
      if (result._tag === "Failure") { setError(t("deviceAuth.pairFailed")); return; }
      const refreshed = await physicalList({ environmentId, input: {} });
      if (refreshed._tag === "Success") {
        setPhysicalDevices(refreshed.value);
        const matched = refreshed.value.find((item) => item.udid === udid);
        setPairedStatus(matched?.allowControl === false ? { kind: "off" } : { kind: "apple-unknown" });
      } else {
        setPairedStatus({ kind: "apple-unknown" });
      }
    } finally { setPending(null); }
  };
  return <Dialog open={open} onOpenChange={close}>
    <DialogPopup initialFocus={headingRef} showCloseButton={false}>
      <DialogHeader><DialogTitle ref={headingRef} tabIndex={-1}>{t("deviceAuth.title")}</DialogTitle><DialogDescription>{t("deviceAuth.description")}</DialogDescription></DialogHeader>
      <DialogPanel>
        <div role="tablist" className="flex gap-2 border-b">{(["apple", "android"] as const).map((name) => <button key={name} type="button" role="tab" id={`${id}-${name}`} aria-controls={`${id}-${name}-panel`} aria-selected={tab === name} tabIndex={tab === name ? 0 : -1} onKeyDown={(event) => { if (event.key === "ArrowRight" || event.key === "ArrowLeft") { event.preventDefault(); const next = name === "apple" ? "android" : "apple"; setTab(next); resetFeedback(); document.getElementById(`${id}-${next}`)?.focus(); } }} onClick={() => { setTab(name); resetFeedback(); }} className="px-3 py-2 text-sm aria-selected:border-b-2 aria-selected:border-foreground">{t(name === "apple" ? "deviceAuth.apple" : "deviceAuth.android")}</button>)}</div>
        <div role="tabpanel" id={`${id}-${tab}-panel`} aria-labelledby={`${id}-${tab}`} className="space-y-4 text-sm">
          {tab === "apple" ? <ol className="space-y-4">
            <li><strong>1. {t("deviceAuth.usbTitle")}</strong><p className="text-muted-foreground">{apple ? t("deviceAuth.usbFound", { name: apple.name }) : t("deviceAuth.usbPrompt")}</p></li>
            <li><strong>2. {t("deviceAuth.trustTitle")}</strong><p className="text-muted-foreground">{t("deviceAuth.trustHint")}</p></li>
            <li className="space-y-2"><div className="flex items-center justify-between gap-3"><strong>3. {t("deviceAuth.wifiTitle")}</strong><Switch aria-label={t("deviceAuth.wifiTitle")} checked={wifi} onCheckedChange={setWifi} disabled={!canConfigure || pending !== null} /></div><p className="text-muted-foreground">{t("deviceAuth.lanHint")}</p><p className="text-muted-foreground">{t("deviceAuth.penHint")}</p><Button className={primary} disabled={!apple || !canConfigure || pending !== null} onClick={() => void doWifi()}>{pending === "wifi" ? t("deviceAuth.saving") : t("deviceAuth.saveWifi")}</Button></li>
          </ol> : <div className="space-y-4">
            <p>{t("deviceAuth.androidUsb")}</p><p>{t("deviceAuth.twoPorts")}</p>
            <div className="space-y-2"><label className="block">{t("deviceAuth.pairAddress")}<Input className="mt-1" font="mono" value={address} placeholder="IP:PAIR_PORT" onChange={(e) => setAddress(e.target.value)} /></label><label className="block">{t("deviceAuth.code")}<Input className="mt-1" font="mono" value={pairingCode} onChange={(e) => setPairingCode(e.target.value)} inputMode="numeric" maxLength={6} autoComplete="one-time-code" placeholder="123456" /></label><Button className={primary} disabled={!canConfigure || pending !== null} onClick={() => void doPair()}>{pending === "pair" ? t("deviceAuth.pairing") : t("deviceAuth.pair")}</Button></div>
            <div className="space-y-2"><label className="block">{t("deviceAuth.connectAddress")}<Input className="mt-1" font="mono" value={connectAddress} placeholder="IP:CONNECT_PORT" onChange={(e) => setConnectAddress(e.target.value)} /></label><Button variant="outline" disabled={!canConfigure || pending !== null} onClick={() => void doConnect()}>{pending === "connect" ? t("deviceAuth.connecting") : t("deviceAuth.connect")}</Button>{duplicate && <p role="status">{t("deviceAuth.duplicate")}</p>}</div>
          </div>}
          <p className="text-muted-foreground">{t("deviceAuth.readOnly")}</p>
          {pairedStatus?.kind === "off" && <p role="status" className="flex items-center gap-2"><CheckIcon className="size-4 shrink-0" />{t("deviceAuth.pairedAgentControlOff")}</p>}
          {pairedStatus?.kind === "apple-enabled" && <div role="status" className="space-y-2"><p className="flex items-center gap-2"><CircleAlertIcon className="size-4 shrink-0" />{t("deviceAuth.pairedControlEnabled")}</p><Button size="sm" variant="outline" disabled={!canConfigure || pending !== null} onClick={() => void doDisableAppleControl(pairedStatus.udid)}>{t("deviceAuth.turnOffDeviceControl")}</Button></div>}
          {pairedStatus?.kind === "apple-unknown" && <p role="status" className="flex items-center gap-2"><CircleAlertIcon className="size-4 shrink-0" />{t("deviceAuth.pairedCheckSettings")}</p>}
          {pairedStatus?.kind === "android-enabled" && <p role="status" className="flex items-center gap-2"><CircleAlertIcon className="size-4 shrink-0" />{t("deviceAuth.pairedAndroidAgentOn")}</p>}
          {error && <p role="alert" className="flex items-center gap-2 text-destructive"><CircleAlertIcon className="size-4 shrink-0" />{error}</p>}
        </div>
      </DialogPanel><DialogFooter><Button variant="outline" onClick={() => close(false)}>{t("deviceAuth.close")}</Button></DialogFooter>
    </DialogPopup>
  </Dialog>;
}

type RuntimeProps = { deviceName: string; platform: DevicePlatform; transport?: "usb" | "wifi" | null; threadLabel?: string; reason: string; canOperate: boolean; pendingAction?: "resume" | "takeover" | "stop" | null; error?: string | null; onResume: () => void | Promise<void>; onTakeOver: () => void | Promise<void>; onStop: () => void | Promise<void>; onDismiss?: () => void };
export function DeviceRuntimeAuthCard(props: RuntimeProps) {
  const t = useWebT();
  const id = useId();
  const headingRef = useRef<HTMLHeadingElement>(null);
  // oxlint-disable-next-line goat/react-effect-budget -- Focus the runtime auth dialog heading on mount and restore prior focus on unmount.
  useEffect(() => {
    const previous = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    headingRef.current?.focus();
    return () => {
      if (previous?.isConnected) previous.focus();
    };
  }, []);
  return <div role="dialog" aria-labelledby={`${id}-title`} aria-describedby={`${id}-description`} onKeyDown={(e) => { if (e.key === "Escape" && props.onDismiss) { e.stopPropagation(); props.onDismiss(); } }} className="space-y-3 rounded-lg border p-4">
    <h3 ref={headingRef} id={`${id}-title`} tabIndex={-1} className="font-semibold">{t("deviceAuth.runtimeTitle", { device: props.deviceName })}</h3>
    <p id={`${id}-description`}>{t("deviceAuth.runtimeDescription")}</p>
    <p className="flex items-center gap-2 text-sm"><SmartphoneIcon className="size-4 shrink-0" />{props.platform === "ios" ? "iOS" : "Android"}{props.transport ? ` · ${props.transport === "usb" ? "USB" : "Wi-Fi"}` : null}</p>
    {props.threadLabel && <p>{t("deviceAuth.thread", { threadId: props.threadLabel })}</p>}
    <p><strong>{t("deviceAuth.reason")}</strong> {props.reason}</p><p>{t("deviceAuth.takeoverNotice")}</p>
    {props.error && <p role="alert" className="text-destructive">{props.error}</p>}
    <div className="flex flex-wrap gap-2"><Button className={primary} disabled={!props.canOperate || props.pendingAction != null} onClick={() => void props.onResume()}>{props.pendingAction === "resume" ? t("deviceAuth.resuming") : t("deviceAuth.resume")}</Button><Button variant="outline" disabled={props.pendingAction != null} onClick={() => void props.onTakeOver()}>{t("deviceAuth.takeover")}</Button><Button variant="ghost" disabled={props.pendingAction != null} onClick={() => void props.onStop()}>{t("deviceAuth.stop")}</Button></div>
  </div>;
}
