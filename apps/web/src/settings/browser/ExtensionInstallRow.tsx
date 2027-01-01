// How a person gets the extension: from the Chrome Web Store, or as a folder with a guide for browsers without the store.
import { useRef, useState } from "react";
import { useWebT } from "../../i18n/index.ts";
import { INK, MUTED, text } from "../../providers/ui.tsx";
import type { ChromeBridgeStatusPayload } from "../chromeBridgeStore.ts";
import { PRIMARY_BUTTON, SECONDARY_BUTTON, disabledStyle } from "../projects/styles.tsx";
import { openSafeExternalUrl } from "../safeExternalUrl.ts";
import { downloadExtensionZip, saveExtensionFolder, windowIsOnHostComputer, type ExtensionDownload } from "./extensionDownload.ts";
import { ExtensionInstallGuide } from "./ExtensionInstallGuide.tsx";

export interface ExtensionInstallRowProps {
  readonly data: ChromeBridgeStatusPayload;
  readonly remoteMachineId: string | null;
  /** The next step is to get the extension, so its button leads. */
  readonly leads: boolean;
  readonly disabled: boolean;
  readonly busy: boolean;
  readonly error: string | null;
  /** The words on the card's own bridge button. */
  readonly bridgeAction: string;
  readonly extensionId: string;
  readonly onExtensionIdChange: (value: string) => void;
  readonly onConnect: () => Promise<{ readonly ok: boolean; readonly code?: string }>;
}

export function ExtensionInstallRow(props: ExtensionInstallRowProps) {
  const { data, remoteMachineId, leads, disabled, extensionId } = props;
  const t = useWebT();
  const [download, setDownload] = useState<ExtensionDownload | null>(null);
  const [allowedId, setAllowedId] = useState<string | null>(null);
  const request = useRef(0);
  const storeUrl = data.chromeWebStoreUrl ?? null;

  const get = async (from: typeof saveExtensionFolder) => {
    const current = ++request.current;
    setAllowedId(null);
    setDownload({ kind: "saving" });
    const result = await from(remoteMachineId);
    if (request.current === current) setDownload(result);
  };
  const start = () => void get(remoteMachineId !== null || windowIsOnHostComputer() ? saveExtensionFolder : downloadExtensionZip);
  const close = () => {
    request.current += 1;
    setDownload(null);
  };
  const connect = async () => {
    const id = extensionId.trim();
    const result = await props.onConnect();
    if (result.ok) setAllowedId(id);
    // The card asks whether to take the registration over, and keeps the ID for the answer.
    else if (result.code === "owned_by_other_install") close();
  };

  const hint =
    remoteMachineId !== null
      ? t("settings.browser.extensionInstall.remoteHint")
      : storeUrl !== null
        ? t("settings.browser.extensionInstall.storeHint", { action: props.bridgeAction })
        : t("settings.browser.extensionInstall.localHint");
  const style = (primary: boolean) => ({ ...(primary ? PRIMARY_BUTTON : SECONDARY_BUTTON), ...disabledStyle(disabled) });

  return (
    <div data-extension-install="" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
      <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
        <span style={text(13, INK, 500)}>{t("settings.browser.extensionInstall.title")}</span>
        <span style={{ ...text(12, MUTED), maxWidth: "62ch" }}>{hint}</span>
      </div>
      <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
        {storeUrl !== null ? (
          <button type="button" data-extension-store="" disabled={disabled} onClick={() => openSafeExternalUrl(storeUrl)} style={style(leads)}>
            {t("settings.browser.extensionInstall.store")}
          </button>
        ) : null}
        <button type="button" data-extension-download="" aria-haspopup="dialog" disabled={disabled} onClick={start} style={style(leads && storeUrl === null)}>
          {t(storeUrl !== null ? "settings.browser.extensionInstall.download" : "settings.browser.extensionInstall.local")}
        </button>
      </div>
      {download !== null ? (
        <ExtensionInstallGuide
          download={download}
          remote={remoteMachineId !== null}
          connected={allowedId === null ? null : data.connectedProfiles.some((profile) => profile.extensionId === allowedId)}
          busy={props.busy}
          error={props.error}
          extensionId={extensionId}
          onExtensionIdChange={props.onExtensionIdChange}
          onConnect={() => void connect()}
          onRetry={start}
          onZip={() => void get(downloadExtensionZip)}
          onClose={() => {
            // The card's own button would otherwise send what was left in the closed guide.
            props.onExtensionIdChange("");
            close();
          }}
        />
      ) : null}
    </div>
  );
}
