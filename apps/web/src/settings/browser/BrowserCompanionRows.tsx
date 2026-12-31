// The person's own browsers and how far GOAT's extension got in each: Chrome and Aside always, others once found.
import { useWebT } from "../../i18n/index.ts";
import { INK, MUTED, text } from "../../providers/ui.tsx";
import type { ChromeBridgeBrowserItem, ChromeBridgeProfileItem, ChromeBridgeStatusPayload } from "../chromeBridgeStore.ts";
import { FactRow, StatusPill, type PillTone } from "../projects/styles.tsx";

const EXTENSION_HELP_URL = "https://support.google.com/chrome_webstore/answer/2664769";

const ALWAYS_SHOWN: ReadonlyArray<readonly [id: string, name: string]> = [
  ["chrome", "Google Chrome"],
  ["aside", "Aside"],
];

interface CompanionBrowser {
  readonly id: string;
  readonly name: string;
  /** Null when the host has no way to register the bridge in this browser. */
  readonly registration: ChromeBridgeBrowserItem | null;
  readonly profiles: readonly ChromeBridgeProfileItem[];
}

function companionBrowsers(data: ChromeBridgeStatusPayload): readonly CompanionBrowser[] {
  const names = new Map(ALWAYS_SHOWN);
  for (const browser of data.browsers) {
    if (browser.detected || browser.installed) names.set(browser.browserId, browser.displayName);
  }
  for (const { browserFamily } of data.connectedProfiles) {
    if (!names.has(browserFamily)) names.set(browserFamily, browserFamily);
  }
  return [...names].map(([id, name]) => ({
    id,
    name,
    registration: data.browsers.find((browser) => browser.browserId === id) ?? null,
    profiles: data.connectedProfiles.filter((profile) => profile.browserFamily === id),
  }));
}

function browserStatus(
  { name, registration, profiles }: CompanionBrowser,
  t: ReturnType<typeof useWebT>,
): { readonly tone: PillTone; readonly label: string; readonly hint?: string } {
  if (registration?.needsRepair) {
    return { tone: "warn", label: t("settings.browser.bridge.browserNeedsRepair") };
  }
  if (profiles.length > 0) return { tone: "ready", label: t("settings.browser.bridge.browserConnected") };
  if (registration === null) return { tone: "muted", label: t("settings.browser.bridge.browserUnavailable") };
  if (registration.ownedByOtherInstall) {
    return { tone: "warn", label: t("settings.browser.bridge.browserOtherInstall") };
  }
  if (!registration.installed) return { tone: "muted", label: t("settings.browser.bridge.browserNotInstalled") };
  return {
    tone: "needs",
    label: t("settings.browser.bridge.browserWaiting"),
    hint: t("settings.browser.bridge.browserWaitingHint", { browser: name }),
  };
}

export function BrowserCompanionRows({ data }: { readonly data: ChromeBridgeStatusPayload }) {
  const t = useWebT();
  return (
    <ul
      aria-label={t("settings.browser.bridge.browsersTitle")}
      data-chrome-bridge-browsers=""
      style={{ listStyle: "none", margin: 0, padding: 0, display: "flex", flexDirection: "column", gap: 12 }}
    >
      {companionBrowsers(data).map((browser) => {
        const status = browserStatus(browser, t);
        return (
          <li key={browser.id} data-chrome-bridge-browser-row={browser.id} style={{ display: "flex", flexDirection: "column", gap: 2 }}>
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 10 }}>
              <span style={text(13, INK, 500)}>{browser.name}</span>
              <StatusPill dot tone={status.tone} label={status.label} />
            </div>
            {status.hint ? <span style={text(12, MUTED)}>{status.hint}</span> : null}
            {browser.profiles.map((profile) => (
              <FactRow key={profile.profileKey}>
                <span style={{ ...text(12, MUTED), overflowWrap: "anywhere" }}>{profile.profileLabel || profile.profileKey}</span>
                <span style={text(12, MUTED)}>
                  {t("settings.browser.bridge.profileTabsCount", { count: profile.attachedTabCount })}
                </span>
                <span style={text(12, MUTED)}>v{profile.extensionVersion}</span>
                {profile.fileSchemeAccess === undefined ? null : (
                  <span style={text(12, MUTED)}>
                    {t(profile.fileSchemeAccess ? "settings.browser.bridge.profileFilesOn" : "settings.browser.bridge.profileFilesOff")}
                  </span>
                )}
              </FactRow>
            ))}
          </li>
        );
      })}
    </ul>
  );
}

/** Where to turn local files on, until every connected profile says that they are. */
export function LocalFilesHelp({ profiles }: { readonly profiles: readonly ChromeBridgeProfileItem[] }) {
  const t = useWebT();
  if (profiles.length > 0 && profiles.every((profile) => profile.fileSchemeAccess === true)) return null;
  return (
    <div data-chrome-bridge-local-files="" style={{ display: "flex", flexDirection: "column", gap: 2 }}>
      <span style={text(13, INK, 500)}>{t("settings.browser.bridge.localFilesTitle")}</span>
      <span style={text(12, MUTED)}>{t("settings.browser.bridge.localFilesHint")}</span>
      <a
        href={EXTENSION_HELP_URL}
        target="_blank"
        rel="noopener noreferrer"
        style={{ ...text(12, "var(--fg-link)", 500), alignSelf: "flex-start" }}
      >
        {t("settings.browser.bridge.extensionHelpLink")}
      </a>
    </div>
  );
}
