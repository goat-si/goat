// The app window's side of the login offers, bundled into preload.cjs.
import type { DesktopPreviewLoginOfferEvent, DesktopPreviewLoginOffersBridge } from "./previewContracts.ts";

type EventListener = (event: unknown, offerEvent: DesktopPreviewLoginOfferEvent) => void;
interface LoginOfferIpc {
  invoke(channel: string, payload?: unknown): Promise<unknown>;
  on(channel: string, listener: EventListener): unknown;
  removeListener(channel: string, listener: EventListener): unknown;
}

const EVENT_CHANNEL = "goat2:login-offer-event";

export const loginOfferBridge = (ipc: LoginOfferIpc): DesktopPreviewLoginOffersBridge =>
  Object.freeze({
    list: () => ipc.invoke("goat2:login-offer-list") as ReturnType<DesktopPreviewLoginOffersBridge["list"]>,
    respond: (offerId, response) =>
      ipc.invoke("goat2:login-offer-respond", { offerId, response }) as ReturnType<DesktopPreviewLoginOffersBridge["respond"]>,
    unlock: (reason) => ipc.invoke("goat2:login-offer-unlock", reason) as ReturnType<DesktopPreviewLoginOffersBridge["unlock"]>,
    onEvent: (listener) => {
      const wrapped: EventListener = (_event, offerEvent) => listener(offerEvent);
      ipc.on(EVENT_CHANNEL, wrapped);
      return () => ipc.removeListener(EVENT_CHANNEL, wrapped);
    },
  } satisfies DesktopPreviewLoginOffersBridge);
