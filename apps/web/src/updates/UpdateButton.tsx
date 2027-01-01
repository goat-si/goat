import type { ReadyUpdateTarget, UpdateMenuResult } from "../env.d.ts";
import { useRef, useState, useSyncExternalStore } from "react";
import { isReadyDesktopUpdateStatus, sharedDesktopUpdatesStore, useDesktopUpdates, type DesktopUpdatesStore } from "../desktop/desktopUpdates.ts";
import { useAppliedUpdate } from "../desktop/ConfirmUpdateWorkspace.tsx";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { useWebT } from "../i18n/index.ts";
import { CircleArrowUpIcon } from "../components/solar";
import { Button } from "../components/ui/button";
import { Popover, PopoverPopup, PopoverTitle, PopoverTrigger } from "../components/ui/popover";
import { HintTooltip } from "../HintTooltip.tsx";
import { railFooterButton, railFooterIconSize } from "../shell/railFooter.ts";
import { cn } from "../lib/utils";
import { updateReadySnooze } from "./updateReadySnooze.ts";

function readyVersion(state: ReturnType<DesktopUpdatesStore["getSnapshot"]>) {
  if (!state?.enabled || !isReadyDesktopUpdateStatus(state.status) || state.pendingRestartReason ||
    state.lastInstallFailure || state.notAppliedVersion || state.errorContext ||
    state.installPolicy === "paused" || state.hostCore) return null;
  return state.stagedVersion ?? state.downloadedVersion;
}

type Notice = Omit<UpdateMenuResult, "acknowledge" | "deadline"> & {
  warningState?: ReturnType<DesktopUpdatesStore["getSnapshot"]>;
  prompt?: { state: ReturnType<DesktopUpdatesStore["getSnapshot"]>; snooze: ReturnType<typeof updateReadySnooze.getSnapshot>; armed(): boolean };
  mounted?: (element: HTMLElement | null) => void;
  seen?: () => void;
};

function isStale(menu: Notice | null, state: ReturnType<DesktopUpdatesStore["getSnapshot"]>, snooze: ReturnType<typeof updateReadySnooze.getSnapshot>) {
  if (menu?.warningState) return menu.warningState !== state;
  return menu?.prompt && (menu.prompt.state !== state || menu.prompt.snooze !== snooze);
}

function coreWarningFor(state: ReturnType<DesktopUpdatesStore["getSnapshot"]>, t: ReturnType<typeof useWebT>): Notice | null {
  const core = state?.hostCore;
  if (!core || !isReadyDesktopUpdateStatus(state.status)) return null;
  const app = state.stagedVersion ?? state.downloadedVersion;
  return {
    warning: true, warningState: state, title: t("desktop.updates.hostCoreTitle"),
    message: t("desktop.updates.hostCoreVersions", { running: core.runningVersion, shipped: core.shippedVersion }),
    detail: app ? t("desktop.updateReadyVersion", { name: "GOAT", version: app }) : t("desktop.updateReadyGeneric", { name: "GOAT" }),
  };
}

function watchPresentation(store: DesktopUpdatesStore, content: Notice, result: UpdateMenuResult | null, discard: (notice: Notice) => void, nowMs: () => number): Notice {
  const deadline = result?.deadline ?? Infinity;
  let since = Infinity;
  let delivered = !result;
  let frame = 0;
  let reported = false;
  let title: HTMLElement | null = null;
  const visible = () => !document.hidden && title?.isConnected &&
    title.checkVisibility?.({ opacityProperty: true, visibilityProperty: true }) === true;
  const seen = () => {
    if (reported || !visible() || Date.now() >= deadline) return;
    reported = true;
    cancelAnimationFrame(frame);
    since = nowMs();
    void result?.acknowledge("shown").catch(() => false).then((accepted) => {
      delivered = accepted;
      if (!accepted) discard(notice);
    });
  };
  const notice: Notice = {
    ...content,
    ...(!result || content.ready ? { prompt: {
      state: store.getSnapshot(), snooze: updateReadySnooze.getSnapshot(),
      armed: () => delivered && nowMs() - since >= 500 && !!visible(),
    } } : {}),
    seen,
    mounted(element) {
      cancelAnimationFrame(frame);
      title = element;
      if (!element || reported) return;
      // Base UI hides the positioner until layout. Leave a paint between two visible frames.
      let previous = false;
      const observe = () => {
        if (Date.now() >= deadline) { discard(notice); return; }
        const showing = !!visible();
        if (previous && showing) { seen(); return; }
        previous = showing;
        frame = requestAnimationFrame(observe);
      };
      frame = requestAnimationFrame(observe);
    },
  };
  return notice;
}

function useUpdateNotice(inRail: boolean, store: DesktopUpdatesStore, nowMs: () => number, focus: () => void) {
  const t = useWebT();
  const [menu, setMenu] = useState<Notice | null>(null);
  const show = (content: Notice, result: UpdateMenuResult | null) => {
    const discard = (notice: Notice) => setMenu(current => current === notice ? null : current);
    setMenu(watchPresentation(store, content, result, discard, nowMs));
  };
  const showButtonPrompt = (version: string | null) => {
    const state = store.getSnapshot();
    if (!inRail) {
      const warning = coreWarningFor(state, t);
      if (warning) { setMenu(warning); return; }
    }
    if (!version) return;
    if (readyVersion(state) !== version) return;
    const target = state?.epoch && state.seq !== undefined ? { version, epoch: state.epoch, seq: state.seq } : null;
    show({ title: t("desktop.updates.installAction"), message: version, warning: false, ...(target ? { ready: target } : {}) }, null);
  };
  const attach = (button: HTMLButtonElement | null) => {
    if (!inRail || !button) return;
    const unsubscribe = window.goat2Desktop?.onUpdateMenu?.((result) => {
      if (!button.isConnected || button.closest("[inert]") || document.hidden || button.checkVisibility?.() === false) return;
      void result.acknowledge("claim").then((accepted) => {
        if (!accepted || !button.isConnected || Date.now() >= result.deadline) return;
        const { ready, ...content } = result;
        const state = store.getSnapshot();
        const snooze = updateReadySnooze.getSnapshot();
        const matches = ready && state?.epoch && state.epoch === ready.epoch && state.seq === ready.seq &&
          readyVersion(state) === ready.version && snooze !== undefined &&
          !(snooze?.version === ready.version && snooze.untilMs > nowMs());
        show(matches ? result : content, result);
      }).catch(() => { /* Main still owns delivery. */ });
    });
    return unsubscribe;
  };
  const dismiss = () => {
    menu?.seen?.();
    setMenu(null);
    requestAnimationFrame(focus);
  };
  const failure = (reason?: string | null): Notice => ({
    title: t("desktop.updateInstallFailed"), message: t("desktop.updateInstallFailedMessage"),
    detail: reason ?? t("desktop.updateTryLater"), warning: true,
  });
  const restart = async (expectedReady?: ReadyUpdateTarget) => {
    dismiss();
    const result = await store.installUpdate(expectedReady ? { expectedReady } : undefined);
    if (!result?.accepted || (!result.completed && (result.state.errorContext === "install" || result.state.errorContext === "download"))) {
      const notice = failure(result?.state.message ?? store.getStoreSnapshot().actionError);
      setMenu((current) => current ?? notice);
    }
  };
  const download = async () => {
    if (!menu?.download) return;
    menu.seen?.();
    const pending = { title: t("desktop.updateDownloading"), message: t("desktop.updates.downloadingAction"), warning: false };
    setMenu(pending);
    const result = await store.downloadUpdate();
    const next = result?.completed ? null : failure(result?.state.message ?? result?.state.installationNotice ?? store.getStoreSnapshot().actionError);
    setMenu((current) => current === pending ? next : current);
  };
  return { attach, menu, dismiss, restart, download, showButtonPrompt, invalidate: () => setMenu(null) };
}

function MenuContent({ notice, state, store }: {
  notice: ReturnType<typeof useUpdateNotice>;
  state: ReturnType<DesktopUpdatesStore["getSnapshot"]>;
  store: DesktopUpdatesStore;
}) {
  const { menu, dismiss, download } = notice;
  const t = useWebT();
  if (!menu) return null;
  const offer = menu.download;
  const canDownload = offer && state?.epoch === offer.epoch && state.seq === offer.seq && state.status === "available";
  return <>
    <PopoverTitle ref={node => menu.mounted?.(node)}>{menu.title}</PopoverTitle>
    <div role={menu.warning ? "alert" : "status"} className="mt-1 text-xs leading-relaxed text-muted-foreground [overflow-wrap:anywhere]">
      <p>{menu.message}</p>
      {menu.detail && <p className="mt-1 whitespace-pre-line">{menu.detail}</p>}
    </div>
    <div className="mt-3 flex flex-wrap justify-end gap-2">
      <Button type="button" size="sm" variant={canDownload ? "outline" : "default"} onClick={dismiss}>
        {t(canDownload ? "desktop.later" : "desktop.ok")}
      </Button>
      {canDownload && <Button type="button" size="sm" onClick={() => { if (store.getSnapshot() === state) void download(); }}>{t("desktop.download")}</Button>}
    </div>
  </>;
}

interface UpdateButtonProps {
  readonly fleet?: { label: string; count: number | null; open(): void; prefetch(): void; className?: string | undefined };
  readonly side?: "right" | "bottom";
  readonly store?: DesktopUpdatesStore;
  readonly nowMs?: () => number;
}

function useUpdateControl(fleet: UpdateButtonProps["fleet"], store: DesktopUpdatesStore, nowMs: () => number) {
  const desktop = useDesktopUpdates(store);
  const state = desktop.state;
  const t = useWebT();
  const applied = useAppliedUpdate();
  const snooze = useSyncExternalStore(updateReadySnooze.subscribe, updateReadySnooze.getSnapshot, updateReadySnooze.getSnapshot);
  const version = readyVersion(state);
  const muted = snooze && snooze.version === version && snooze.untilMs > nowMs();
  const ready = version && snooze !== undefined && !muted;
  const changed = !ready && !state?.hostCore && applied.open;
  const coreWarning = fleet ? null : coreWarningFor(state, t);
  const label = coreWarning ? coreWarning.title : ready ? t("desktop.updates.installAction") : changed ? t("desktop.updates.whatsChanged") : fleet?.label;
  const count = fleet ? (fleet.count ?? 0) - (muted ? 1 : 0) : 1;
  const activate = () => {
    if (changed) {
      changed();
      useAppliedUpdate.setState({ open: null });
      void desktop.dismissPostUpdateNotice();
    } else fleet?.open();
  };
  return { desktop, state, snooze, coreWarning, ready: ready ? version : null, changed, count, label, activate };
}

export function UpdateButton({ fleet, side = "right", store = sharedDesktopUpdatesStore, nowMs = Date.now }: UpdateButtonProps) {
  const t = useWebT();
  const { desktop, state, snooze, coreWarning, ready: version, changed, count, label, activate } = useUpdateControl(fleet, store, nowMs);
  const ready = !!version;
  const trigger = useRef<HTMLButtonElement>(null);
  const notice = useUpdateNotice(!!fleet, store, nowMs, () => trigger.current?.focus({ preventScroll: true }));
  const { menu, dismiss } = notice;
  const prompt = menu?.prompt;
  if (isStale(menu, state, snooze)) notice.invalidate();
  const usesPopover = ready || coreWarning || menu;
  if (!usesPopover && !fleet) return null;
  const prefetch = usesPopover || changed ? undefined : fleet?.prefetch;
  const button = (
    <button
      type="button"
      ref={(button) => { trigger.current = button; return notice.attach(button); }}
      aria-label={label}
      aria-live="polite"
      aria-haspopup={changed ? undefined : "dialog"}
      {...railFooterButton}
      className={cn("relative flex shrink-0 cursor-pointer items-center justify-center rounded-lg data-popup-open:bg-accent", fleet?.className)}
      style={{ ...railFooterButton.style, color: "var(--goat2-muted)" }}
      onClick={usesPopover ? undefined : activate}
      onPointerEnter={prefetch}
      onFocus={prefetch}
      data-fleet-update-trigger={fleet ? "sidebar" : "standalone"}
    >
      <CircleArrowUpIcon size={railFooterIconSize} aria-hidden />
      {changed ? <span aria-hidden data-update-applied="" className="absolute right-0 top-0 size-2 rounded-full bg-foreground" /> : count > 0 ? (
        <span aria-hidden data-rail-count={count > 9 ? "wide" : ""}
          style={{ backgroundColor: "var(--goat2-status-info)", color: "var(--goat2-primary-ink)" }}>
          {count > 99 ? "99+" : count}
        </span>
      ) : null}
    </button>
  );
  if (!usesPopover) return <HintTooltip label={label} side={side}>{button}</HintTooltip>;
  return (
    <Popover modal={false} open={!!menu} onOpenChange={(open, details) => {
      if (!open) { dismiss(); return; }
      if (details.reason === "trigger-press") notice.showButtonPrompt(version);
    }}>
      <HintTooltip label={menu ? null : label} side={side}>
        <PopoverTrigger render={button} />
      </HintTooltip>
      <PopoverPopup side={side} align="end" width="sm" contentGrows finalFocus={trigger}
        data-update-ready-popover={prompt ? "" : undefined} data-update-menu-popover={prompt ? undefined : ""}>
        {prompt && ready && menu ? <>
          <PopoverTitle ref={node => menu.mounted?.(node)}>{label}</PopoverTitle>
          <p className="mt-1 text-xs leading-relaxed text-muted-foreground">
            {t(state?.installPolicy === "install-on-quit" ? "desktop.readySnooze.quit" : "desktop.readySnooze.idle", { version })}
          </p>
          <div className="mt-3 flex flex-wrap justify-end gap-2">
            <Button type="button" size="sm" variant="outline" onClick={() => {
              if (store.getSnapshot() !== state || updateReadySnooze.getSnapshot() !== snooze) return;
              dismiss();
              void updateReadySnooze.snooze(version);
            }}>
              {t("desktop.readySnooze.later")}
            </Button>
            <Button type="button" size="sm" data-update-ready-restart="" disabled={desktop.restartingPending}
              onKeyDown={event => {
                if (event.key !== " " && event.key !== "Enter") return;
                if (isImeComposingEvent(event) || event.repeat || !prompt.armed()) event.preventDefault();
              }} onClick={() => {
                if (!prompt.armed() || store.getSnapshot() !== state || updateReadySnooze.getSnapshot() !== snooze) return;
                void notice.restart(menu.ready);
              }}>{t("desktop.readySnooze.restart")}</Button>
          </div>
        </> : <MenuContent notice={notice} state={state} store={store} />}
      </PopoverPopup>
    </Popover>
  );
}
