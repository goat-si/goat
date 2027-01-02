// Puts the pages of apps together: the views that show them, and the tab code of the browser that lets an agent work in them.
import { join } from "node:path";
import { ipcMain, session, WebContentsView } from "electron";
import { createPreviewManager, type PreviewManager } from "../preview/Manager.ts";
import type { PreviewPort } from "../preview/previewPort.ts";
import { APP_PAGES_PARTITION, createAppPageViews, type AppPageViewsDeps } from "./AppPageViews.ts";
import { appPageViewsEnabled } from "./channels.ts";
import { joinAutomation } from "./joinAutomation.ts";

type Options = NonNullable<Parameters<typeof createPreviewManager>[1]>;

/** The browser's manager, which serves the pages of apps as well when this desktop shows them in views of their own. */
export function withAppPages(browser: PreviewManager, deps: Pick<AppPageViewsDeps, "applicationUrl" | "windowOf" | "trustedInvoke" | "log"> & Pick<Options, "backgroundThrottling"> & {
  /** The folder of the built main process. */
  readonly dist: string;
  readonly port: PreviewPort;
}): PreviewManager {
  if (!appPageViewsEnabled(process.env)) return browser;
  let apps: PreviewManager | undefined;
  const { stepStarts } = createAppPageViews({
    ...deps,
    session: session.fromPartition(APP_PAGES_PARTITION),
    ipcMain,
    preload: join(deps.dist, "appPages", "appPagePreload.cjs"),
    makeView: (options) => new WebContentsView(options),
    manage: (guestOf) => (apps = createPreviewManager({ ...deps.port, fromId: guestOf }, {
      ...(deps.backgroundThrottling === undefined ? {} : { backgroundThrottling: deps.backgroundThrottling }),
      staysAwake: true,
      // The address of an app is no name on any network, and its session lets nothing else through.
      egress: { dnsCheck: false },
      // Agents may use what lies in a kept partition. Whether they may use this app is asked on the host before each step.
      browserPartitions: { partitionOf: () => "persist:" + APP_PAGES_PARTITION, has: () => false },
    })),
  });
  if (apps === undefined) throw new Error("The pages of apps have no manager.");
  const { automation, setForwardedShortcuts } = apps;
  return {
    ...browser,
    automation: joinAutomation(browser.automation, automation, stepStarts),
    setForwardedShortcuts: (shortcuts) => [browser.setForwardedShortcuts, setForwardedShortcuts].forEach((set) => set(shortcuts)),
  };
}
