// What GOAT's own window can do with the pages of apps. A port cannot go through the context bridge, so it comes as a message.
import type { IpcRenderer } from "electron";
import { appPageViewsEnabled, APP_PAGE_CLOSE, APP_PAGE_EVENT, APP_PAGE_FINISH, APP_PAGE_OPEN, APP_PAGE_PLACE, APP_PAGE_PORT, APP_PAGE_SCHEME, APP_PAGE_TAB_IN, APP_PAGE_TAB_ON } from "./channels.ts";

export interface AppPageRequest {
  readonly page: string;
  readonly app: string;
  readonly name: string;
  /** The thread whose agent may use the page, as environment and thread. Null: no agent may. */
  readonly thread: string | null;
  readonly url: string;
  readonly allowForms: boolean;
  /** Whether GOAT is dark when the page opens. */
  readonly dark: boolean;
}
export interface AppPagePlace {
  readonly page: string;
  readonly rect: { readonly x: number; readonly y: number; readonly width: number; readonly height: number };
  /** GOAT draws nothing over the rectangle. Main shows the page only for a moment after it last heard this. */
  readonly free: boolean;
  /** Something of GOAT waits for the keyboard, or the page is no longer on screen: whoever types there types in GOAT now. */
  readonly keyboard: boolean;
  /** The person was in the page before something of GOAT took the keyboard, which is done now. */
  readonly back?: boolean;
}
/** An agent's step in the page that can change something, and that the person came in between. */
type AgentStep = "stepStarts" | "stepEnds" | "personActs";
export type AppPageEvent = { readonly page: string } & ({ readonly type: "load" | "focus" | "gone" | AgentStep } | { readonly type: "tabOut"; readonly backward: boolean } | { readonly type: "picture"; readonly picture: string | null });
export interface AppPagesBridge {
  readonly open: (request: AppPageRequest) => Promise<boolean>;
  readonly close: (page: string) => void;
  readonly place: (place: AppPagePlace) => void;
  readonly finish: (page: string, finishing: boolean) => void;
  readonly scheme: (page: string, dark: boolean) => void;
  /** Moves the person from the slot into the page, and on from the slot to what comes after it. */
  readonly tabIn: (page: string, backward: boolean) => void;
  readonly tabOn: (page: string, backward: boolean) => void;
  readonly onEvent: (listener: (event: AppPageEvent) => void) => () => void;
}

export function appPagesBridge(ipc: Pick<IpcRenderer, "invoke" | "send" | "on" | "removeListener">): { readonly appPages?: AppPagesBridge } {
  if (!appPageViewsEnabled(process.env)) return {};
  ipc.on(APP_PAGE_PORT, (event, hello: { readonly page: string; readonly bridges: readonly string[] }) => {
    window.postMessage({ type: APP_PAGE_PORT, ...hello }, window.location.origin, [...event.ports]);
  });
  return {
    appPages: Object.freeze({
      open: (request: AppPageRequest) => ipc.invoke(APP_PAGE_OPEN, request) as Promise<boolean>,
      close: (page: string) => ipc.send(APP_PAGE_CLOSE, page),
      place: (place: AppPagePlace) => ipc.send(APP_PAGE_PLACE, place),
      finish: (page: string, finishing: boolean) => ipc.send(APP_PAGE_FINISH, page, finishing),
      scheme: (page: string, dark: boolean) => ipc.send(APP_PAGE_SCHEME, page, dark),
      tabIn: (page: string, backward: boolean) => ipc.send(APP_PAGE_TAB_IN, page, backward),
      tabOn: (page: string, backward: boolean) => ipc.send(APP_PAGE_TAB_ON, page, backward),
      onEvent: (listener: (event: AppPageEvent) => void) => {
        const heard = (_event: unknown, event: AppPageEvent) => listener(event);
        ipc.on(APP_PAGE_EVENT, heard);
        return () => void ipc.removeListener(APP_PAGE_EVENT, heard);
      },
    }),
  };
}
