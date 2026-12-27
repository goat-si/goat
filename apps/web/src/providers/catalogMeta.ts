// What the provider screens say about each driver kind (boards 1PBB-2, 1QAN-2, 2LET-2). Kinds and cloud counterparts
// come from v1 providerDriverMeta.ts (goat 916b5ccc1b2); presets are v1's local presets, read from the lifted file.
import { ACP_LOCAL_PRESETS } from "@goat2/client/provider-meta";
import { webT } from "../i18n/index.ts";

export interface DriverMeta { label: string; blurb: string; cloud?: string }

/** The local kinds GOAT 2 lists (v1 providerDriverMeta.ts order) with the catalog line and the cloud counterpart.
 *  Lines are getters, so they are read from the catalog in the language shown when they are read. */
export const DRIVERS: Readonly<Record<string, DriverMeta>> = {
  codex: { label: "Codex", get blurb() { return webT("providers.driver.codex.blurb"); } },
  claudeAgent: { label: "Claude", get blurb() { return webT("providers.driver.claudeAgent.blurb"); }, cloud: "claudeCloud" },
  grok: { label: "Grok", get blurb() { return webT("providers.driver.grok.blurb"); } },
  fx: { label: "fx", get blurb() { return webT("providers.driver.fx.blurb"); } },
  antigravity: { label: "Antigravity", get blurb() { return webT("providers.driver.antigravity.blurb"); } },
  aside: { label: "Aside", get blurb() { return webT("providers.driver.aside.blurb"); } },
  opencode: { label: "OpenCode", get blurb() { return webT("providers.driver.opencode.blurb"); } },
  cursor: { label: "Cursor", get blurb() { return webT("providers.driver.cursor.blurb"); }, cloud: "cursorCloud" },
  muse: { label: "Muse Code", get blurb() { return webT("providers.driver.muse.blurb"); } },
  pi: { label: "Pi", get blurb() { return webT("providers.driver.pi.blurb"); } },
  omo: { label: "OmO", get blurb() { return webT("providers.driver.omo.blurb"); } },
  mhc: { label: "mhc", get blurb() { return webT("providers.driver.mhc.blurb"); } },
  acpRegistry: { get label() { return webT("providers.driver.acpRegistry.label"); }, get blurb() { return webT("providers.driver.acpRegistry.blurb"); } },
};

/** Cloud counterparts and platforms (v1 providerDriverMeta.ts). GOAT 2 runs cloud work in a later part. */
export const CLOUD: Readonly<Record<string, DriverMeta & { platform: boolean; blurbOptIn: string }>> = {
  claudeCloud: { label: "Claude Cloud", platform: false, get blurb() { return webT("providers.cloud.claudeCloud.blurb"); },
    get blurbOptIn() { return webT("providers.cloud.claudeCloud.optIn"); } },
  cursorCloud: { label: "Cursor Cloud", platform: false, get blurb() { return webT("providers.cloud.cursorCloud.blurb"); },
    get blurbOptIn() { return webT("providers.cloud.cursorCloud.optIn"); } },
  devinCloud: { label: "Devin Cloud", platform: true, get blurb() { return webT("providers.cloud.devinCloud.blurb"); }, blurbOptIn: "" },
};

export const PRESETS = ACP_LOCAL_PRESETS.map((p) => ({ id: p.id, label: p.label, iconUrl: p.iconUrl, installHint: p.installHint, docsUrl: p.docsUrl }));

export const driverLabel = (driver: string) => DRIVERS[driver]?.label ?? CLOUD[driver]?.label ?? driver;

