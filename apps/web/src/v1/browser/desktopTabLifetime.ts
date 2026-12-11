import { previewBridge } from "~/components/preview/previewBridge";
import type { DesktopPreviewColorScheme } from "@goat2/contracts";

import { browserDefaultTabState, resolveBrowserDefaults } from "./browserDefaults";
import { stopBrowserRecording } from "./browserRecording";
import { type BrowserTabPoster, isBrowserTabPoster, rememberBrowserTabPoster } from "../seam/goat2/browser/browserTabPosters";

interface DesktopTabLease {
  references: number;
  closeTimer: number | null;
  ready: Promise<void>;
  version: number;
  reservation: { id: string; version: number } | null;
  hibernated: boolean;
}

const leases = new Map<string, DesktopTabLease>();
const pendingTabOperations = new Map<string, Promise<void>>();
const hibernatedDefaults = new Map<string, { zoomFactor: number; audioMuted: boolean; colorScheme: DesktopPreviewColorScheme }>();

export function forgetHibernatedTabDefaults(tabId: string): void {
  hibernatedDefaults.delete(tabId);
}

const createDesktopTab = async (tabId: string, serverTab?: { readonly threadId: string; readonly tabId: string }) => {
  const bridge = previewBridge;
  if (!bridge) return;
  const saved = hibernatedDefaults.get(tabId);
  const defaults = saved ?? browserDefaultTabState(await resolveBrowserDefaults());
  await bridge.createTab(tabId, {
    zoomFactor: defaults.zoomFactor,
    colorScheme: defaults.colorScheme,
    ...(serverTab === undefined ? {} : { serverTab }),
  });
  if (saved?.audioMuted) await bridge.setAudioMuted(tabId, true);
  if (hibernatedDefaults.get(tabId) === saved) hibernatedDefaults.delete(tabId);
};

const enqueueDesktopTabOperation = (
  tabId: string,
  operation: () => Promise<void> | void,
): Promise<void> => {
  const previous = pendingTabOperations.get(tabId);
  const pending = previous
    ? previous.catch(() => undefined).then(operation)
    : Promise.resolve(operation());
  pendingTabOperations.set(tabId, pending);
  void pending
    .finally(() => {
      if (pendingTabOperations.get(tabId) === pending) {
        pendingTabOperations.delete(tabId);
      }
    })
    .catch(() => undefined);
  return pending;
};

/** Runs after tab creation and earlier calls. */
export function withDesktopTab(tabId: string, operation: () => Promise<void>): void {
  void enqueueDesktopTabOperation(tabId, operation).catch(() => undefined);
}

/**
 * The hibernation poster step (P4-E): `paint` makes the hidden guest draw behind the app without counting as
 * activity (which would protect the tab and cancel this hibernation) and resolves once it does; the returned
 * function stops that. It resolves null, having stopped, when the window does not paint (minimized, occluded):
 * the tab then sleeps without a poster instead of holding its idle-close reservation.
 */
export interface HibernationPosterStep {
  readonly paint: () => Promise<(() => void) | null>;
}

/** How long the poster step waits for the window to paint before the tab sleeps without a poster. */
export const POSTER_PAINT_TIMEOUT_MS = 500;

export interface AcquiredDesktopTab {
  readonly ready: Promise<void>;
  readonly release: () => void;
  readonly requestWarmth: () => void;
  readonly isHibernated: () => boolean;
  readonly hasReservation: () => boolean;
  readonly hibernate: (
    expectedWebContentsId: number,
    stillEligible?: () => boolean,
    onStaleFinish?: () => void,
    canRemainHibernated?: (version: number) => boolean,
    preservedDefaults?: { zoomFactor: number; audioMuted: boolean; colorScheme: DesktopPreviewColorScheme },
    posterStep?: HibernationPosterStep,
  ) => Promise<boolean>;
}

export function acquireDesktopTab(
  tabId: string,
  serverTab?: { readonly threadId: string; readonly tabId: string },
): AcquiredDesktopTab {
  const current =
    leases.get(tabId) ??
    ({
      references: 0,
      closeTimer: null,
      version: 0,
      reservation: null,
      hibernated: false,
      // Include defaults at creation to avoid painting a frame at 100%/system.
      ready: enqueueDesktopTabOperation(tabId, () => createDesktopTab(tabId, serverTab)),
    } satisfies DesktopTabLease);
  if (current.closeTimer !== null) window.clearTimeout(current.closeTimer);
  current.references += 1;
  current.closeTimer = null;
  leases.set(tabId, current);

  return {
    ready: current.ready,
    requestWarmth: () => {
      current.version += 1;
      if (current.hibernated) {
        current.hibernated = false;
        current.ready = enqueueDesktopTabOperation(tabId, () => createDesktopTab(tabId, serverTab));
      }
      const reservation = current.reservation;
      if (reservation) void previewBridge?.requestIdleTabCloseCancel(tabId, reservation.id, reservation.version);
    },
    isHibernated: () => current.hibernated,
    hasReservation: () => current.reservation !== null,
    hibernate: async (guest, stillEligible = () => true, onStaleFinish = () => undefined, canRemainHibernated = (version) => current.version === version && stillEligible(), preservedDefaults, posterStep) => {
      const version = ++current.version;
      let result = false;
      let committed = false;
      await enqueueDesktopTabOperation(tabId, async () => {
        const bridge = previewBridge;
        if (!bridge || current.version !== version) return;
        const id = await bridge.reserveIdleTabClose(tabId, guest, version);
        if (!id) return;
        if (preservedDefaults) hibernatedDefaults.set(tabId, preservedDefaults);
        current.reservation = { id, version };
        try {
          if (current.version !== version || !(await bridge.beginIdleTabCleanup(tabId, id, version))) return;
          await stopBrowserRecording(tabId);
          if (current.version !== version || !stillEligible()) return;
          // The poster is taken inside the begun close, so no other capture or agent step can reach the tab meanwhile.
          // It is optional continuity: a skipped (sensitive page) or failed poster leaves the tab to sleep without one.
          let poster: BrowserTabPoster | null = null;
          const capturePoster = bridge.captureIdleTabPoster;
          if (posterStep && capturePoster) {
            const stopPainting = await posterStep.paint();
            if (stopPainting) {
              try {
                const answer = await capturePoster(tabId, id, version).catch(() => null);
                poster = isBrowserTabPoster(answer) ? answer : null;
              } finally {
                stopPainting();
              }
            }
            if (current.version !== version || !stillEligible()) return;
          }
          result = await bridge.finishIdleTabClose(tabId, id, version);
          committed = result;
          if (result && !canRemainHibernated(version)) {
            const ready = createDesktopTab(tabId, serverTab);
            current.ready = ready;
            await ready;
            onStaleFinish();
            result = false;
            return;
          }
          if (result) {
            current.hibernated = true;
            if (poster) rememberBrowserTabPoster(tabId, poster);
          }
        } finally {
          if (!committed) {
            hibernatedDefaults.delete(tabId);
            await bridge.cancelIdleTabClose(tabId, id, version);
          }
          current.reservation = null;
        }
      });
      return result;
    },
    release: () => {
      const lease = leases.get(tabId);
      if (!lease) return;
      lease.references = Math.max(0, lease.references - 1);
      if (lease.references > 0) return;
      lease.closeTimer = window.setTimeout(() => {
        const latest = leases.get(tabId);
        if (!latest || latest.references > 0) return;
        leases.delete(tabId);
        if (latest.hibernated) return;
        hibernatedDefaults.delete(tabId);
        void enqueueDesktopTabOperation(tabId, async () => {
          await stopBrowserRecording(tabId).catch(() => null);
          await previewBridge?.closeTab(tabId);
        }).catch(() => undefined);
      }, 0);
    },
  };
}
