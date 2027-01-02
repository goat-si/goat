// Required by the main process and by the two preloads.
/** Off until all of it is proven. Without it apps stay in iframes, as they do on Windows, where none of it was tried yet. */
export const appPageViewsEnabled = (env: NodeJS.ProcessEnv, platform: NodeJS.Platform = process.platform): boolean => platform !== "win32" && env["GOAT2_APP_PAGE_VIEWS"] === "1";

export const APP_PAGE_OPEN = "goat2:app-page-open";
export const APP_PAGE_CLOSE = "goat2:app-page-close";
export const APP_PAGE_PLACE = "goat2:app-page-place";
/** GOAT's window ends a page and only waits for what it still stores, or keeps it after all. */
export const APP_PAGE_FINISH = "goat2:app-page-finish";
/** GOAT is light or dark, which the system need not be. To main, and from there to the page around an app. */
export const APP_PAGE_SCHEME = "goat2:app-page-scheme";
/** From the page around an app to main: the two ports that the page made for GOAT, its bridge and what it says of the keyboard. */
export const APP_PAGE_HELLO = "goat2:app-page-hello";
/** Tab reached the slot of a page in GOAT's window, or Tab goes on there from the slot. */
export const APP_PAGE_TAB_IN = "goat2:app-page-tab-in";
export const APP_PAGE_TAB_ON = "goat2:app-page-tab-on";
/** From the page around an app to main: Tab stands at one of its two edges, on its way in or out. */
export const APP_PAGE_EDGE = "goat2:app-page-edge";
/** From main to GOAT's window. */
export const APP_PAGE_PORT = "goat2:app-page-port";
export const APP_PAGE_EVENT = "goat2:app-page-event";
