// The page of an app as the tab code of the browser gets it. It answers with the name of the app where the real page has the
// address of the host, and takes none of what would loosen the rules the page was made with (AppPageViews.ts).
import { maskDebugger, type AddressMask } from "./appPageAddress.ts";

const made = new WeakSet<object>();
export const isAppContents = (contents: object): boolean => made.has(contents);

export function appPageContents(real: Electron.WebContents, as: { readonly owner: Electron.WebContents; readonly url: string; readonly title: string; readonly mask: AddressMask }): Electron.WebContents {
  const nothing = (): void => undefined;
  const replaced = new Map<string | symbol, unknown>(Object.entries({
    debugger: maskDebugger(real.debugger, as.mask),
    hostWebContents: as.owner,
    getURL: () => as.url,
    getTitle: () => as.title,
    // No cookies, no requests and no rules to change.
    session: { isPersistent: () => false },
    // It opens no window and goes nowhere. An app that loads again would lose what it has open, and GOAT has a button for it.
    setWindowOpenHandler: nothing,
    loadURL: async (): Promise<void> => undefined,
    reload: nothing,
    reloadIgnoringCache: nothing,
  }));
  const shown = new Proxy(real, {
    get(target, name) {
      if (replaced.has(name)) return replaced.get(name);
      const value: unknown = Reflect.get(target, name, target);
      return typeof value === "function" ? value.bind(target) : value;
    },
  });
  made.add(shown);
  return shown;
}
