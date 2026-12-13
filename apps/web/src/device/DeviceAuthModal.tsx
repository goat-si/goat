import type { DevicePlatform, DeviceServiceState, EnvironmentId } from "@goat2/contracts";
import type * as Cause from "effect/Cause";
import { useEffect, useId, useRef, useState, useSyncExternalStore } from "react";
import { subscribeWebLocale, useWebT } from "../i18n/index.ts";
import { CheckIcon, CircleAlertIcon, SmartphoneIcon, XIcon } from "../components/solar";
import { Button } from "../components/ui/button";
import { Input } from "../components/ui/input";
import { Dialog, DialogPopup, DialogHeader, DialogTitle, DialogDescription, DialogPanel, DialogFooter } from "../components/ui/dialog";
import { Switch } from "../components/ui/switch";
import { formatEnvironmentQueryError } from "../state/query";
import { physicalIosRecoveryOf } from "../state/deviceRequestError";
import { useAtomCommand } from "../state/use-atom-command";
import { deviceEnvironment, readDevicePhysicalMeta, readProjectAgentAccess, type PhysicalIosDeviceInfo } from "../state/device";
import { runThenCleanup } from "../lib/runThenCleanup.ts";
import { visibleInterval } from "../lib/visibleInterval.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";

const primary = "bg-foreground text-background hover:bg-foreground/90 border-foreground";
const validAddress = (value: string) => {
  const match = /^(?:\[[^\]\s]+\]|[^\s:]+):(\d{1,5})$/u.exec(value.trim());
  return !!match && Number(match[1]) > 0 && Number(match[1]) <= 65535;
};

function extractSafeError(cause: Cause.Cause<unknown>, fallback: string, secret?: string): string {
  const raw = formatEnvironmentQueryError(cause).trim();
  if (!raw) return fallback;
  const trimmedSecret = secret?.trim();
  if (trimmedSecret) {
    const sanitized = raw.split(trimmedSecret).join("[redacted]");
    if (!sanitized || sanitized.includes(trimmedSecret)) return fallback;
    return sanitized;
  }
  return raw;
}

/** A failed physical scan: the usbmuxd step when this machine's host names it (issue 5564), else the safe message. */
function physicalScanError(cause: Cause.Cause<unknown>, usbmuxdStep: string, fallback: string): string {
  return physicalIosRecoveryOf(cause) === "usbmuxd_unreachable" ? usbmuxdStep : extractSafeError(cause, fallback);
}

const readDocumentLanguage = () => (typeof document === "undefined" ? "" : document.documentElement.lang);
const NO_DOCUMENT_LANGUAGE = () => "";

function phoneSetupGuideUrl(tab: "apple" | "android", documentLanguage: string): string {
  const isKorean = documentLanguage.toLowerCase().startsWith("ko");
  const base = isKorean ? "https://trygoat.ai/ko/phone/" : "https://trygoat.ai/phone/";
  return `${base}${tab === "apple" ? "#ios-pairing" : "#android-usb-debugging"}`;
}

type PairedStatus =
  | { readonly kind: "off" }
  | { readonly kind: "apple-enabled"; readonly udid: string }
  | { readonly kind: "apple-unknown" }
  | { readonly kind: "android-enabled" };

type Props = { open: boolean; onOpenChange: (open: boolean) => void; environmentId: EnvironmentId; state: DeviceServiceState; canConfigure: boolean; initialTab?: "apple" | "android"; initialDeviceId?: string };
export function DeviceAuthModal({ open, onOpenChange, environmentId, state, canConfigure, initialTab = "apple", initialDeviceId }: Props) {
  const t = useWebT();
  const headingRef = useRef<HTMLHeadingElement>(null);
  const id = useId();
  const [tab, setTab] = useState(initialTab);
  const [wifi, setWifi] = useState(true);
  const [address, setAddress] = useState("");
  const [connectAddress, setConnectAddress] = useState("");
  const connectAddressEdited = useRef(false);
  const [pairingCode, setPairingCode] = useState("");
  const [selectedAppleId, setSelectedAppleId] = useState<string | null>(initialDeviceId ?? null);
  const [confirmWifiOff, setConfirmWifiOff] = useState(false);
  const [pending, setPending] = useState<"wifi" | "pair" | "connect" | "disable-control" | "refresh" | null>(null);
  const [error, setError] = useState<string | null>(null);
  /** The message the last failed scan showed, so a scan that later reads the list can retire it. */
  const scanErrorRef = useRef<string | null>(null);
  const [invalidField, setInvalidField] = useState<"address" | "code" | "connect" | null>(null);
  const [pairedStatus, setPairedStatus] = useState<PairedStatus | null>(null);
  const [duplicate, setDuplicate] = useState(false);
  const [physicalDevices, setPhysicalDevices] = useState<PhysicalIosDeviceInfo[]>([]);
  const pair = useAtomCommand(deviceEnvironment.adbPair, { reportFailure: false });
  const connect = useAtomCommand(deviceEnvironment.adbConnect, { reportFailure: false });
  const pairWifi = useAtomCommand(deviceEnvironment.physicalPairWifi, { reportFailure: false });
  const controlMode = useAtomCommand(deviceEnvironment.physicalControlMode, { reportFailure: false });
  const physicalList = useAtomCommand(deviceEnvironment.physicalList, { reportFailure: false });
  const listedApples = physicalDevices
    .filter((device) => device.transport === "usb" || (device.transport === "wifi" && device.pairedWifi))
    .map((device) => ({ id: device.udid, name: device.name, allowControl: device.allowControl, transport: device.transport }));
  const fallbackApples = state.devices
    .filter(
      (device) =>
        device.platform === "ios" &&
        device.physical &&
        (readDevicePhysicalMeta(device).transport === "usb" || readDevicePhysicalMeta(device).transport === "wifi") &&
        !physicalDevices.some((item) => item.udid === device.id),
    )
    .map((device) => ({
      id: device.id,
      name: device.name,
      allowControl: readDevicePhysicalMeta(device).allowControl,
      transport: readDevicePhysicalMeta(device).transport,
    }));
  const availableApples = [...listedApples, ...fallbackApples];
  const apple = selectedAppleId ? availableApples.find((device) => device.id === selectedAppleId) : availableApples[0];
  // oxlint-disable-next-line goat/react-effect-budget -- Refresh physical USB discovery while the Apple dialog is open and discard stale responses.
  useEffect(() => {
    if (!open || tab !== "apple" || state.hostStatus !== "ready") { setPhysicalDevices([]); return; }
    let active = true;
    let inFlight = false;
    // A scan asked for while one runs is dropped (no overlap), except the catch-up when the window shows again: it runs
    // right after the running one, whose list may predate the hidden time.
    let rescan = false;
    const refresh = async (queueIfBusy = false) => {
      if (inFlight) {
        if (queueIfBusy) rescan = true;
        return;
      }
      inFlight = true;
      await runThenCleanup(async () => {
        const result = await physicalList({ environmentId, input: {} });
        if (!active) return;
        if (result._tag === "Success") {
          setPhysicalDevices(result.value);
          // A later scan that reads the list retires the scan's own message (say, the usbmuxd step once usbmuxd runs),
          // never a pairing or save error the person still has to read.
          const scanError = scanErrorRef.current;
          scanErrorRef.current = null;
          if (scanError !== null) setError((current) => (current === scanError ? null : current));
        } else {
          const message = physicalScanError(result.cause, t("settings.deviceSettings.physicalRecoveryUsbmuxd"), t("settings.deviceSettings.physicalScanUnavailable"));
          scanErrorRef.current = message;
          setError(message);
        }
      }, () => { inFlight = false; });
      if (rescan && active) {
        rescan = false;
        void refresh();
      }
    };
    void refresh();
    // PR-059: no device scans while the window is hidden; one runs when it shows again.
    const stopRefreshing = visibleInterval(() => void refresh(), 10_000, { onShow: () => void refresh(true) });
    return () => { active = false; stopRefreshing(); };
  }, [open, tab, state.hostStatus, environmentId]);
  // A closed dialog holds no pairing code, however it was closed (the code dies with the dialog's state on unmount).
  if (!open && pairingCode !== "") setPairingCode("");
  const resetFeedback = () => { setConfirmWifiOff(false); setError(null); scanErrorRef.current = null; setInvalidField(null); setPairedStatus(null); setDuplicate(false); };
  // The guide link follows the document language; subscribeWebLocale watches its lang attribute.
  const documentLanguage = useSyncExternalStore(subscribeWebLocale, readDocumentLanguage, NO_DOCUMENT_LANGUAGE);
  const guideUrl = phoneSetupGuideUrl(tab, documentLanguage);
  const close = (next: boolean) => { if (!next) { setPairingCode(""); resetFeedback(); } onOpenChange(next); };
  const doRefreshPhysical = async () => {
    if (pending !== null || state.hostStatus !== "ready") return;
    setPending("refresh");
    setError(null);
    scanErrorRef.current = null;
    await runThenCleanup(async () => {
      const result = await physicalList({ environmentId, input: {} });
      if (result._tag === "Success") {
        setPhysicalDevices(result.value);
      } else {
        const message = physicalScanError(result.cause, t("settings.deviceSettings.physicalRecoveryUsbmuxd"), t("settings.deviceSettings.physicalScanUnavailable"));
        scanErrorRef.current = message;
        setError(message);
      }
    }, () => setPending(null));
  };
  const doPair = async () => {
    if (!validAddress(address)) { setInvalidField("address"); setError(t("deviceAuth.invalidAddress")); return; }
    if (!/^\d{6}$/u.test(pairingCode)) { setInvalidField("code"); setError(t("deviceAuth.invalidCode")); return; }
    setInvalidField(null);
    setPending("pair"); setError(null); setPairedStatus(null);
    await runThenCleanup(async () => {
      const result = await pair({ environmentId, input: { address: address.trim(), pairingCode } });
      if (result._tag === "Failure") {
        setError(extractSafeError(result.cause, t("deviceAuth.pairFailed"), pairingCode));
        return;
      }
      setPairingCode("");
      const anyProjectGrant = Object.values(readProjectAgentAccess(state)).some(Boolean);
      setPairedStatus(!state.agentAccessEnabled && !anyProjectGrant ? { kind: "off" } : { kind: "android-enabled" });
    }, () => setPending(null));
  };
  const doConnect = async () => {
    if (!validAddress(connectAddress)) { setInvalidField("connect"); setError(t("deviceAuth.invalidAddress")); return; }
    setInvalidField(null);
    setPending("connect"); setError(null);
    await runThenCleanup(async () => {
      const result = await connect({ environmentId, input: { address: connectAddress.trim() } });
      if (result._tag === "Failure") setError(extractSafeError(result.cause, t("deviceAuth.connectFailed")));
      else setDuplicate(result.value.duplicateTransport === true);
    }, () => setPending(null));
  };
  const doWifi = async () => {
    if (!apple) return;
    setPending("wifi"); setError(null); setPairedStatus(null);
    await runThenCleanup(async () => {
      const result = await pairWifi({ environmentId, input: { udid: apple.id, enabled: wifi } });
      if (result._tag === "Failure") {
        setError(extractSafeError(result.cause, t("deviceAuth.pairFailed")));
        return;
      }
      if (!wifi) {
        const refreshed = await physicalList({ environmentId, input: {} });
        if (refreshed._tag === "Success") setPhysicalDevices(refreshed.value);
        return;
      }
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
    }, () => setPending(null));
  };
  const doAppleControl = async (udid: string, allowControl: boolean) => {
    setPending("disable-control"); setError(null);
    await runThenCleanup(async () => {
      const result = await controlMode({ environmentId, input: { udid, allowControl } });
      if (result._tag === "Failure") {
        setError(extractSafeError(result.cause, t("deviceAuth.pairFailed")));
        return;
      }
      const refreshed = await physicalList({ environmentId, input: {} });
      if (refreshed._tag === "Success") {
        setPhysicalDevices(refreshed.value);
        const matched = refreshed.value.find((item) => item.udid === udid);
        setPairedStatus(matched?.allowControl === false ? { kind: "off" } : matched?.allowControl === true ? { kind: "apple-enabled", udid } : { kind: "apple-unknown" });
      } else {
        setPairedStatus({ kind: "apple-unknown" });
      }
    }, () => setPending(null));
  };
  return <Dialog open={open} onOpenChange={close}>
    <DialogPopup initialFocus={headingRef} showCloseButton={false}>
      <DialogHeader><DialogTitle ref={headingRef} tabIndex={-1} className="rounded-sm focus:outline-none focus-visible:ring-2 focus-visible:ring-ring">{t("deviceAuth.title")}</DialogTitle><DialogDescription>{t("deviceAuth.description")}</DialogDescription></DialogHeader>
      <DialogPanel className="[html:lang(ko)_&]:break-keep">
        <div role="tablist" className="grid grid-cols-2 gap-0.5 rounded-[8px] bg-[var(--surface-code-well)] p-0.5">
          {(["apple", "android"] as const).map((name) => (
            <button
              key={name}
              type="button"
              role="tab"
              id={`${id}-${name}`}
              aria-controls={`${id}-${name}-panel`}
              aria-selected={tab === name}
              tabIndex={tab === name ? 0 : -1}
              onKeyDown={(event) => {
                if (isImeComposingEvent(event)) return;
                if (event.key === "ArrowRight" || event.key === "ArrowLeft") {
                  event.preventDefault();
                  const next = name === "apple" ? "android" : "apple";
                  setTab(next);
                  resetFeedback();
                  document.getElementById(`${id}-${next}`)?.focus();
                } else if (event.key === "Home" || event.key === "End") {
                  event.preventDefault();
                  const next = event.key === "Home" ? "apple" : "android";
                  setTab(next);
                  resetFeedback();
                  document.getElementById(`${id}-${next}`)?.focus();
                }
              }}
              onClick={() => { setTab(name); resetFeedback(); }}
              className="cursor-pointer rounded-[6px] border border-transparent px-3 py-1.5 text-sm font-medium text-muted-foreground transition-colors duration-[90ms] ease-out hover:duration-0 hover:text-foreground motion-reduce:transition-none focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring aria-selected:border-[var(--border-bevel-inner)] aria-selected:bg-[var(--surface-bevel-inner)] aria-selected:font-semibold aria-selected:text-foreground"
            >
              {t(name === "apple" ? "deviceAuth.apple" : "deviceAuth.android")}
            </button>
          ))}
        </div>
        <div role="tabpanel" id={`${id}-${tab}-panel`} aria-labelledby={`${id}-${tab}`} className="space-y-4 text-sm">
          {tab === "apple" ? <ol className="space-y-4">
            <li className="space-y-1.5">
              <div className="flex items-center justify-between gap-2">
                <span className="font-semibold">1. {t("deviceAuth.usbTitle")}</span>
                <Button
                  size="xs"
                  variant="outline"
                  disabled={state.hostStatus !== "ready" || pending !== null}
                  onClick={() => void doRefreshPhysical()}
                >
                  {pending === "refresh"
                    ? t("settings.deviceSettings.checking")
                    : t("settings.deviceSettings.refresh")}
                </Button>
              </div>
              <p className="text-muted-foreground">{apple?.transport === "usb" ? t("deviceAuth.usbFound", { name: apple.name }) : t("deviceAuth.usbPrompt")}</p>
              {apple && availableApples.length === 1 && apple.transport !== "usb" ? <p>{apple.name}</p> : null}
              {availableApples.length > 1 ? (
                <select
                  aria-label={t("deviceAuth.selectDevice")}
                  value={apple?.id ?? ""}
                  disabled={pending !== null}
                  onChange={(event) => { setSelectedAppleId(event.target.value); setConfirmWifiOff(false); setPairedStatus(null); }}
                  className="goat2-select h-8 w-full appearance-none rounded-md border border-input bg-[var(--surface-code-well)] pl-2.5 pr-7 text-xs text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                >
                  {availableApples.map((device) => (
                    <option key={device.id} value={device.id}>
                      {device.name}
                    </option>
                  ))}
                </select>
              ) : null}
            </li>
            {apple && apple.allowControl !== null && <li><Button variant="outline" size="sm" disabled={!canConfigure || pending !== null} onClick={() => void doAppleControl(apple.id, !apple.allowControl)}>{t(apple.allowControl ? "deviceUi.controlOn" : "deviceUi.controlOff")}</Button></li>}
            <li><span className="font-semibold">2. {t("deviceAuth.trustTitle")}</span><p className="text-muted-foreground">{t("deviceAuth.trustHint")}</p></li>
            <li className="space-y-2"><div className="flex items-center justify-between gap-3"><span className="font-semibold">3. {t("deviceAuth.wifiTitle")}</span><Switch className="relative before:absolute before:inset-1/2 before:size-6 before:-translate-x-1/2 before:-translate-y-1/2" aria-label={t("deviceAuth.wifiTitle")} checked={wifi} onCheckedChange={(checked) => { setWifi(checked); setConfirmWifiOff(false); }} disabled={!canConfigure || pending !== null} /></div><p className="text-muted-foreground">{t("deviceAuth.lanHint")}</p><p className="text-muted-foreground">{t("deviceAuth.penHint")}</p><Button className={primary} disabled={!apple || (wifi && apple.transport !== "usb") || !canConfigure || pending !== null} onClick={() => { if (!wifi) setConfirmWifiOff(true); else void doWifi(); }}>{pending === "wifi" ? t("deviceAuth.saving") : t("deviceAuth.saveWifi")}</Button></li>
          </ol> : <div className="space-y-4">
            <p>{t("deviceAuth.androidUsb")}</p><p>{t("deviceAuth.twoPorts")}</p>
            <div className="space-y-2"><label className="block">{t("deviceAuth.pairAddress")}<Input className="mt-1" font="mono" value={address} aria-invalid={invalidField === "address"} aria-describedby={invalidField === "address" ? `${id}-field-error` : undefined} placeholder="192.168.1.42:37123" onChange={(e) => { const value = e.target.value; setAddress(value); if (!connectAddressEdited.current && validAddress(value)) setConnectAddress(value.trim().replace(/:\d+$/u, ":")); }} /></label>{invalidField === "address" && <p id={`${id}-field-error`} role="alert" className="text-xs text-[var(--signal-danger-text)]">{error}</p>}<label className="block">{t("deviceAuth.code")}<Input className="mt-1" font="mono" value={pairingCode} aria-invalid={invalidField === "code"} aria-describedby={invalidField === "code" ? `${id}-field-error` : undefined} onChange={(e) => setPairingCode(e.target.value)} inputMode="numeric" maxLength={6} autoComplete="one-time-code" placeholder="123456" /></label>{invalidField === "code" && <p id={`${id}-field-error`} role="alert" className="text-xs text-[var(--signal-danger-text)]">{error}</p>}<Button className={primary} disabled={!canConfigure || pending !== null} onClick={() => void doPair()}>{pending === "pair" ? t("deviceAuth.pairing") : t("deviceAuth.pair")}</Button></div>
            <div className="space-y-2"><label className="block">{t("deviceAuth.connectAddress")}<Input className="mt-1" font="mono" value={connectAddress} aria-invalid={invalidField === "connect"} aria-describedby={invalidField === "connect" ? `${id}-field-error` : undefined} placeholder="192.168.1.42:40123" onChange={(e) => { connectAddressEdited.current = true; setConnectAddress(e.target.value); }} /></label>{invalidField === "connect" && <p id={`${id}-field-error`} role="alert" className="text-xs text-[var(--signal-danger-text)]">{error}</p>}<Button variant="outline" disabled={!canConfigure || pending !== null} onClick={() => void doConnect()}>{pending === "connect" ? t("deviceAuth.connecting") : t("deviceAuth.connect")}</Button>{duplicate && <p role="status">{t("deviceAuth.duplicate")}</p>}</div>
          </div>}
          {confirmWifiOff && tab === "apple" && <div role="alert" className="space-y-2"><p>{t("deviceAuth.confirmWifiOff")}</p><div className="flex gap-2"><Button variant="outline" onClick={() => setConfirmWifiOff(false)}>{t("confirmDialog.cancel")}</Button><Button variant="outline" onClick={() => { setConfirmWifiOff(false); void doWifi(); }}>{t("confirmDialog.confirm")}</Button></div></div>}
          <p className="text-muted-foreground">{t("deviceAuth.readOnly")}</p>
          {pairedStatus?.kind === "off" && <p role="status" className="flex items-center gap-2"><CheckIcon aria-hidden="true" className="size-4 shrink-0" />{t("deviceAuth.pairedAgentControlOff")}</p>}
          {pairedStatus?.kind === "apple-enabled" && <div role="status" className="space-y-2"><p className="flex items-center gap-2"><CircleAlertIcon aria-hidden="true" className="size-4 shrink-0" />{t("deviceAuth.pairedControlEnabled")}</p><Button size="sm" variant="outline" disabled={!canConfigure || pending !== null} onClick={() => void doAppleControl(pairedStatus.udid, false)}>{t("deviceAuth.turnOffDeviceControl")}</Button></div>}
          {pairedStatus?.kind === "apple-unknown" && <p role="status" className="flex items-center gap-2"><CircleAlertIcon aria-hidden="true" className="size-4 shrink-0" />{t("deviceAuth.pairedCheckSettings")}</p>}
          {pairedStatus?.kind === "android-enabled" && <p role="status" className="flex items-center gap-2"><CircleAlertIcon aria-hidden="true" className="size-4 shrink-0" />{t("deviceAuth.pairedAndroidAgentOn")}</p>}
          {error && !invalidField && <p role="alert" className="flex items-center gap-2 text-xs text-[var(--signal-danger-text)]"><CircleAlertIcon aria-hidden="true" className="size-4 shrink-0" />{error}</p>}
        </div>
      </DialogPanel><DialogFooter className="items-center sm:justify-between"><a href={guideUrl} target="_blank" rel="noopener noreferrer" className="rounded-sm text-xs text-[var(--signal-needs)] underline decoration-current/40 underline-offset-2 hover:decoration-current focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring">{t("deviceAuth.setupGuide")}</a><Button variant="outline" size="sm" onClick={() => close(false)}>{t("deviceAuth.close")}</Button></DialogFooter>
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
  return <div role="dialog" aria-modal="true" aria-labelledby={`${id}-title`} aria-describedby={`${id}-description`} onKeyDown={(e) => { if (isImeComposingEvent(e)) return; if (e.key === "Escape" && props.onDismiss) { e.preventDefault(); e.stopPropagation(); props.onDismiss(); } }} className="space-y-3 rounded-[14px] border border-[var(--goat2-overlay-border-dialog)] bg-[var(--goat2-overlay-dialog-surface)] p-4 text-popover-foreground shadow-[var(--goat2-overlay-shadow)]">
    <div className="flex items-start justify-between gap-2"><h3 ref={headingRef} id={`${id}-title`} tabIndex={-1} className="rounded-sm text-base font-semibold focus:outline-none focus-visible:ring-2 focus-visible:ring-ring">{t("deviceAuth.runtimeTitle", { device: props.deviceName })}</h3>{props.onDismiss && <Button variant="ghost" size="icon-sm" aria-label={t("deviceAuth.close")} onClick={props.onDismiss}><XIcon aria-hidden="true" /></Button>}</div>
    <p id={`${id}-description`} className="text-sm text-muted-foreground">{t("deviceAuth.runtimeDescription")}</p>
    <p className="flex items-center gap-2 text-sm"><SmartphoneIcon aria-hidden="true" className="size-4 shrink-0" />{props.platform === "ios" ? t("deviceAuth.ios") : t("deviceAuth.android")}{props.transport ? ` · ${props.transport === "usb" ? "USB" : "Wi-Fi"}` : null}</p>
    {props.threadLabel && !props.threadLabel.startsWith("thr_") && <p className="text-sm">{t("deviceAuth.thread", { threadId: props.threadLabel })}</p>}
    <p className="text-sm"><span className="font-semibold">{t("deviceAuth.reason")}</span> {props.reason}</p><p className="text-sm text-muted-foreground">{t("deviceAuth.takeoverNotice")}</p>
    {props.error && <p role="alert" className="flex items-center gap-2 text-xs text-[var(--signal-danger-text)]"><CircleAlertIcon aria-hidden="true" className="size-4 shrink-0" />{props.error}</p>}
    <div className="flex flex-wrap gap-2"><Button className={primary} disabled={!props.canOperate || props.pendingAction != null} onClick={() => void props.onResume()}>{props.pendingAction === "resume" ? t("deviceAuth.resuming") : t("deviceAuth.resume")}</Button><Button variant="outline" disabled={props.pendingAction != null} onClick={() => void props.onTakeOver()}>{t("deviceAuth.takeover")}</Button><Button variant="ghost" disabled={props.pendingAction != null} onClick={() => void props.onStop()}>{t("deviceAuth.stop")}</Button></div>
  </div>;
}
