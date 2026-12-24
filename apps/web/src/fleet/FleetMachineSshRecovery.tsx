import { useEffect, useId, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useWebLocale, useWebT } from "../i18n/index.ts";
import { useLatestRef } from "../lib/useLatest.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { v1PortalRoot } from "../popup/base-ui/portalRoot.ts";
import { attachModalFocusTrap } from "../settings/memory/memoryPageHelpers.ts";
import { getClientSettings } from "../hooks/useSettings";
import { formatFullTimestamp } from "../timestampFormat.ts";

const commands = ["ssh <user>@<address>", "goat2-host service status", "goat2-host service restart"] as const;

export function FleetMachineSshRecovery({ name, lastSeen, onClose }: { readonly name: string; readonly lastSeen: string | null; readonly onClose: () => void }) {
  const t = useWebT();
  const locale = useWebLocale();
  const title = useId();
  const ref = useRef<HTMLDivElement>(null);
  const [feedback, setFeedback] = useState<"copied" | "failed" | null>(null);
  // The table passes a new onClose on every fleet update; the trap attaches once, so focus stays where the reader put it.
  const close = useLatestRef(onClose);
  // oxlint-disable-next-line goat/react-effect-budget -- modal keyboard handling and focus containment
  useEffect(() => {
    const detach = ref.current ? attachModalFocusTrap(ref.current) : undefined;
    const key = (event: KeyboardEvent) => { if (event.key === "Escape" && !isImeComposingEvent(event)) close.current(); };
    document.addEventListener("keydown", key);
    return () => { detach?.(); document.removeEventListener("keydown", key); };
  }, [close]);
  const lastSeenDate = lastSeen === null ? null : new Date(lastSeen);
  const lastSeenText = lastSeenDate === null || Number.isNaN(lastSeenDate.getTime()) ? t("fleet.recovery.unknown") : formatFullTimestamp(lastSeenDate.toISOString(), getClientSettings().timestampFormat, locale);
  const command = (value: string) => <div className="flex items-center justify-between gap-3"><code className="break-all">{value}</code><button type="button" data-fleet-copy-recovery="" className="rounded-sm border border-[var(--border-subtle)] px-2 py-1 hover:bg-[var(--surface-row-hover)]" onClick={() => { void Promise.resolve().then(() => navigator.clipboard.writeText(value)).then(() => setFeedback("copied"), () => setFeedback("failed")); }}>{t("fleet.recovery.copy")}</button></div>;
  return createPortal(<div style={{ backgroundColor: "var(--goat2-backdrop-scrim)" }} className="fixed inset-0 z-[1000] flex items-center justify-center p-5" onClick={(event) => { if (event.target === event.currentTarget) onClose(); }}>
    <div ref={ref} tabIndex={-1} role="dialog" aria-modal="true" aria-labelledby={title} style={{ backgroundColor: "var(--surface-well)", color: "var(--fg-primary)" }} className="flex max-h-[90vh] w-full max-w-lg flex-col gap-4 overflow-auto rounded-xl border border-[var(--border-subtle)] bg-[var(--surface-well)] p-5 text-[var(--fg-primary)] shadow-lg">
      <h2 id={title} className="text-base font-semibold">{t("fleet.recovery.title", { name })}</h2>
      <p>{t("fleet.recovery.lastSeen", { time: lastSeenText })}</p>
      <p>{t("fleet.recovery.guidance")}</p>
      {command(commands[0])}
      <section className="flex flex-col gap-2"><h3 className="font-semibold">{t("fleet.recovery.appTitle")}</h3><p>{t("fleet.recovery.appBody")}</p></section>
      <section className="flex flex-col gap-2"><h3 className="font-semibold">{t("fleet.recovery.serviceTitle")}</h3><p>{t("fleet.recovery.serviceBody")}</p>{command(commands[1])}{command(commands[2])}</section>
      <div role="status" aria-live="polite">{feedback === null ? null : t(feedback === "copied" ? "fleet.recovery.copied" : "fleet.recovery.failed")}</div>
      <button type="button" className="self-end rounded-sm border border-[var(--border-subtle)] px-3 py-1 hover:bg-[var(--surface-row-hover)]" onClick={onClose}>{t("fleet.recovery.close")}</button>
    </div>
  </div>, v1PortalRoot());
}
