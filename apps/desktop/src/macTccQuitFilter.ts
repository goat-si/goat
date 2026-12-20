import { execFileSync } from "node:child_process";

const SPID_FOURCC = 0x73706964;
const TCC_BUNDLES = new Set([
  "com.apple.systempreferences",
  "com.apple.systemsettings",
  "com.apple.settings.privacysecurity.extension",
  "com.apple.preference.security",
  "com.apple.tccd",
  "com.apple.universalaccessd",
]);
const TCC_PREFIXES = [
  "/system/applications/system settings.app/",
  "/system/applications/system preferences.app/",
  "/system/library/extensionkit/extensions/privacyandsecuritysettingsextension.appex/",
  "/system/library/extensionkit/extensions/securitysettings.appex/",
] as const;
const TCC_PATHS = new Set([
  "/system/library/privateframeworks/tcc.framework/support/tccd",
  "/system/library/privateframeworks/tcc.framework/versions/a/resources/tccd",
  "/system/library/privateframeworks/universalaccess.framework/versions/a/resources/universalaccessd",
]);
const TCC_REASONS = new Set([
  "tcc", "tcc-restart", "tcc-permission-toggle",
  "system-settings-tcc", "system-settings-restart", "spid-tcc",
]);

export interface MacQuitSenderIdentity { readonly bundleId?: string | null; readonly processPath?: string | null; }
export interface MacQuitEventMetadata {
  readonly reason?: string | null;
  readonly spid?: number | null;
  readonly senderBundleId?: string | null;
  readonly senderProcessPath?: string | null;
}
export interface MacTccQuitClassification {
  readonly isTccQuit: boolean;
  readonly source: "spid" | "reason" | "permission-guide-background" | "none";
  readonly cause?: string;
}
export interface MacTccQuitFilterOptions {
  readonly platform: NodeJS.Platform;
  readonly ownPid?: number;
  readonly inspectMacQuitEvent?: (event: unknown) => MacQuitEventMetadata | null;
  readonly resolveProcessIdentity?: (pid: number) => MacQuitSenderIdentity | null;
  readonly permissionGuideOpen?: boolean;
  readonly appFocused?: boolean;
}

const rec = (v: unknown): Record<string, unknown> | null =>
  typeof v === "object" && v !== null ? (v as Record<string, unknown>) : null;
const str = (v: unknown): string | null =>
  typeof v === "string" && v.trim().length > 0 ? v.trim() : null;

function pidOf(v: unknown): number | null {
  if (typeof v === "number" && Number.isInteger(v) && v > 0) return v;
  if (typeof v === "string" && /^\d+$/.test(v.trim())) {
    const n = Number.parseInt(v.trim(), 10);
    return Number.isSafeInteger(n) && n > 0 ? n : null;
  }
  const o = rec(v);
  return o ? pidOf(o.int32Value ?? o.pid ?? o.value) : null;
}

function spidOf(ae: Record<string, unknown>): number | null {
  const d = pidOf(ae.spid ?? ae.senderPid ?? ae.keySenderPIDAttr ?? ae[String(SPID_FOURCC)]);
  if (d !== null) return d;
  const fn = typeof ae.attributeDescriptorForKeyword === "function"
    ? (ae.attributeDescriptorForKeyword as (k: string | number) => unknown)
    : typeof ae.getAttribute === "function"
      ? (ae.getAttribute as (k: string | number) => unknown)
      : null;
  if (!fn) return null;
  for (const k of ["spid", SPID_FOURCC] as const) {
    try { const p = pidOf(fn.call(ae, k)); if (p !== null) return p; } catch { /* ignore */ }
  }
  return null;
}

function defaultResolve(pid: number): MacQuitSenderIdentity | null {
  if (!Number.isInteger(pid) || pid <= 1) return null;
  try {
    const out = execFileSync("/bin/ps", ["-o", "comm=", "-p", String(pid)], {
      encoding: "utf8", timeout: 250, stdio: ["ignore", "pipe", "ignore"], windowsHide: true,
    }).trim();
    return out ? { processPath: out } : null;
  } catch { return null; }
}

function matchSender(id: MacQuitSenderIdentity | null): string | null {
  if (!id) return null;
  const b = str(id.bundleId)?.toLowerCase();
  if (b && TCC_BUNDLES.has(b)) return b;
  const p = str(id.processPath)?.toLowerCase();
  if (p) {
    if (TCC_PATHS.has(p)) return p;
    for (const pre of TCC_PREFIXES) if (p.startsWith(pre)) return pre;
  }
  return null;
}

export function classifyMacTccQuitEvent(event: unknown, opts: MacTccQuitFilterOptions): MacTccQuitClassification {
  if (opts.platform !== "darwin") return { isTccQuit: false, source: "none" };
  const inj = opts.inspectMacQuitEvent?.(event);
  const r = rec(event);
  const ae = r ? rec(r.appleEvent) : null;
  const reason = str(inj?.reason ?? r?.reason ?? r?.quitReason ?? ae?.reason);
  if (reason !== null) {
    const low = reason.toLowerCase();
    return TCC_REASONS.has(low) ? { isTccQuit: true, source: "reason", cause: low } : { isTccQuit: false, source: "none" };
  }
  const spid = pidOf(inj?.spid ?? r?.spid ?? r?.senderPid ?? r?.keySenderPIDAttr ?? r?.[String(SPID_FOURCC)]) ?? (ae ? spidOf(ae) : null);
  const bundleId = str(inj?.senderBundleId ?? r?.senderBundleId ?? r?.bundleId ?? ae?.senderBundleId ?? ae?.bundleId);
  const processPath = str(inj?.senderProcessPath ?? r?.senderProcessPath ?? r?.processPath ?? ae?.senderProcessPath ?? ae?.processPath);
  if (spid !== null || bundleId !== null || processPath !== null) {
    if (spid !== null && (spid <= 1 || spid === (opts.ownPid ?? process.pid))) return { isTccQuit: false, source: "none" };
    const direct = matchSender({ bundleId, processPath });
    if (direct !== null) return { isTccQuit: true, source: "spid", cause: direct };
    if (spid !== null) {
      const m = matchSender((opts.resolveProcessIdentity ?? defaultResolve)(spid));
      if (m !== null) return { isTccQuit: true, source: "spid", cause: `${m}:pid=${spid}` };
    }
    return { isTccQuit: false, source: "none" };
  }
  if (opts.permissionGuideOpen === true && opts.appFocused === false) {
    return { isTccQuit: true, source: "permission-guide-background", cause: "system-settings-permission-guide" };
  }
  return { isTccQuit: false, source: "none" };
}
