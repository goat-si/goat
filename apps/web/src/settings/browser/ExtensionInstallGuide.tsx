// The steps to load the extension from a folder: where it was saved, what to press in the browser, and the ID that connects it.
import { useId, useState, type ReactNode } from "react";
import { DIALOG_ALERT, DIALOG_NOTE, DIALOG_TEXT, RecoveryDialog } from "../../auth/RecoveryDialog.tsx";
import { useCopyFeedback, writeClipboardText } from "../../bot-home/useCopyFeedback.ts";
import { useWebT } from "../../i18n/index.ts";
import { MONO_TEXT, SUBTLE_BOX_STYLE } from "../projects/styles.tsx";
import { EXTENSION_ZIP_NAME, type ExtensionDownload, type SavedExtension } from "./extensionDownload.ts";
import { ExtensionIdForm } from "./ExtensionIdForm.tsx";

const EXTENSIONS_PAGE = "chrome://extensions";
const ACTIONS = { display: "flex", flexWrap: "wrap", gap: 8 } as const;

export interface ExtensionInstallGuideProps {
  readonly download: ExtensionDownload;
  /** The extension was saved on another machine. */
  readonly remote: boolean;
  /** null: nothing was connected yet; otherwise whether the extension has answered since. */
  readonly connected: boolean | null;
  readonly busy: boolean;
  readonly error: string | null;
  readonly extensionId: string;
  readonly onExtensionIdChange: (value: string) => void;
  readonly onConnect: () => void;
  readonly onRetry: () => void;
  readonly onZip: () => void;
  readonly onClose: () => void;
}

export function ExtensionInstallGuide(props: ExtensionInstallGuideProps) {
  const { download, connected, busy, error } = props;
  const t = useWebT();
  const inputId = useId();
  const saved = download.kind === "folder" || download.kind === "zip";
  return (
    <RecoveryDialog
      name="install-extension"
      title={t("settings.browser.extensionGuide.title")}
      onClose={props.onClose}
      footer={
        <button type="button" className="goat2-modal-btn" data-variant={connected === null ? undefined : "primary"} data-extension-guide-close="" onClick={props.onClose}>
          {t(connected === null ? "settings.browser.extensionGuide.close" : "settings.browser.extensionGuide.done")}
        </button>
      }
    >
      <DownloadResult {...props} />
      {saved && connected === null ? (
        <ol style={{ listStyle: "none", margin: 0, padding: 0, display: "flex", flexDirection: "column", gap: 18 }}>
          <Step number={1} title={t("settings.browser.extensionGuide.openPage")} hint={t("settings.browser.extensionGuide.openPageHint")}>
            <div style={ACTIONS}>
              <CopyButton value={EXTENSIONS_PAGE} label={t("settings.browser.extensionGuide.copyAddress", { address: EXTENSIONS_PAGE })} />
            </div>
          </Step>
          <Step
            number={2}
            title={t("settings.browser.extensionGuide.load")}
            hint={t(download.kind === "zip" ? "settings.browser.extensionGuide.loadUnzippedHint" : "settings.browser.extensionGuide.loadHint")}
          />
          <Step number={3} title={t("settings.browser.extensionGuide.connectTitle")} hint={t("settings.browser.extensionGuide.connectHint")}>
            <ExtensionIdForm inputId={inputId} value={props.extensionId} placeholder="" disabled={busy} onChange={props.onExtensionIdChange} onSubmit={props.onConnect}>
              <button type="submit" className="goat2-modal-btn" data-variant="primary" data-extension-guide-connect="" disabled={busy || props.extensionId.trim() === ""}>
                {t(busy ? "settings.browser.bridge.actionInstalling" : "settings.browser.extensionGuide.connect")}
              </button>
            </ExtensionIdForm>
            {error !== null ? <p role="alert" style={{ ...DIALOG_NOTE, color: "var(--goat2-danger-text)" }}>{error}</p> : null}
          </Step>
        </ol>
      ) : null}
      {connected !== null ? (
        <p role="status" data-extension-guide-connected={String(connected)} style={{ ...DIALOG_TEXT, fontWeight: connected ? 600 : 400 }}>
          {t(connected ? "settings.browser.extensionGuide.connected" : "settings.browser.extensionGuide.waiting")}
        </p>
      ) : null}
    </RecoveryDialog>
  );
}

function DownloadResult({ download, remote, connected, onRetry, onZip }: ExtensionInstallGuideProps) {
  const t = useWebT();
  if (connected !== null) return null;
  switch (download.kind) {
    case "saving":
      return <p role="status" style={DIALOG_TEXT}>{t("settings.browser.extensionGuide.saving")}</p>;
    case "folder":
      return <SavedFolder saved={download.saved} remote={remote} onZip={onZip} />;
    case "zip":
      return <p role="status" data-extension-guide-zip="" style={DIALOG_TEXT}>{t("settings.browser.extensionGuide.zipReady", { file: EXTENSION_ZIP_NAME })}</p>;
    case "failed":
      return (
        <>
          <div role="alert" data-extension-guide-failed={download.code} style={DIALOG_ALERT}>
            {t(download.code === "remote_outdated" ? "settings.browser.bridge.errorRemoteOutdated" : "settings.browser.extensionGuide.failed")}
            {download.message !== null && download.code !== "remote_outdated" ? <div style={{ ...DIALOG_NOTE, overflowWrap: "anywhere" }}>{download.message}</div> : null}
          </div>
          <div style={ACTIONS}>
            <button type="button" className="goat2-modal-btn" data-variant="primary" onClick={onRetry}>{t("settings.browser.extensionGuide.retry")}</button>
            <button type="button" className="goat2-modal-btn" data-extension-guide-zip-instead="" onClick={onZip}>{t("settings.browser.extensionGuide.zipInstead")}</button>
          </div>
        </>
      );
  }
}

function SavedFolder({ saved, remote, onZip }: { readonly saved: SavedExtension; readonly remote: boolean; readonly onZip: () => void }) {
  const t = useWebT();
  const [openFailed, setOpenFailed] = useState(false);
  const reveal = remote ? undefined : window.goat2Desktop?.revealInFinder;
  return (
    <div data-extension-guide-folder="" style={SUBTLE_BOX_STYLE}>
      <div>
        <p role="status" style={DIALOG_NOTE}>{t(remote ? "settings.browser.extensionGuide.savedRemote" : "settings.browser.extensionGuide.saved")}</p>
        <p style={{ ...DIALOG_TEXT, ...MONO_TEXT, fontSize: 12, userSelect: "all" }}>{saved.displayPath}</p>
      </div>
      <div style={ACTIONS}>
        {reveal !== undefined ? (
          <button
            type="button"
            className="goat2-modal-btn"
            data-extension-guide-open-folder=""
            onClick={() => {
              setOpenFailed(false);
              reveal(saved.path).catch(() => setOpenFailed(true));
            }}
          >
            {t("settings.browser.extensionGuide.openFolder")}
          </button>
        ) : null}
        <CopyButton value={saved.path} label={t("settings.browser.extensionGuide.copyPath")} />
        {remote ? <button type="button" className="goat2-modal-btn" data-variant="ghost" onClick={onZip}>{t("settings.browser.extensionGuide.zipHere")}</button> : null}
      </div>
      {openFailed ? <p role="alert" style={{ ...DIALOG_NOTE, color: "var(--goat2-danger-text)" }}>{t("settings.browser.extensionGuide.openFailed")}</p> : null}
    </div>
  );
}

function Step({ number, title, hint, children }: { readonly number: number; readonly title: string; readonly hint: string; readonly children?: ReactNode }) {
  return (
    <li style={{ display: "flex", gap: 10, alignItems: "flex-start" }}>
      <span
        aria-hidden="true"
        style={{
          width: 20, height: 20, flexShrink: 0, boxSizing: "border-box", display: "inline-flex", alignItems: "center", justifyContent: "center", borderRadius: "50%",
          fontSize: 12, fontVariantNumeric: "tabular-nums", color: DIALOG_TEXT.color, border: "1px solid var(--goat2-border-strong)",
        }}
      >
        {number}
      </span>
      <div style={{ display: "flex", flexDirection: "column", gap: 8, flex: 1, minWidth: 0 }}>
        <div>
          <h3 style={{ ...DIALOG_TEXT, fontWeight: 600 }}>{title}</h3>
          <p style={DIALOG_NOTE}>{hint}</p>
        </div>
        {children}
      </div>
    </li>
  );
}

function CopyButton({ value, label }: { readonly value: string; readonly label: string }) {
  const t = useWebT();
  const copy = useCopyFeedback();
  return (
    <button type="button" className="goat2-modal-btn" aria-live="polite" data-extension-guide-copy={value} onClick={() => copy.run(() => writeClipboardText(value))}>
      {copy.state === "copied" ? t("settings.browser.extensionGuide.copied") : copy.state === "failed" ? t("settings.browser.extensionGuide.copyFailed") : label}
    </button>
  );
}
