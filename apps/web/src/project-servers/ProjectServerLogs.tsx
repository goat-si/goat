// The output of one project server in a side sheet. It follows the end until the reader scrolls up.
import { useState, useSyncExternalStore } from "react";
import type { ProjectServer } from "@goat2/contracts-rs";
import { TERMINAL_PALETTES, terminalOutputPlainText, terminalOutputSpans } from "../lib/terminalOutput.ts";
import { Button } from "../components/ui/button.tsx";
import { Sheet, SheetDescription, SheetHeader, SheetPopup, SheetTitle } from "../components/ui/sheet.tsx";
import { useCopyToClipboard } from "../hooks/useCopyToClipboard.ts";
import { useTheme } from "../hooks/useTheme.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { useWebT } from "../i18n/index.ts";
import { projectSettingsToast } from "../surfaces.ts";
import { createProjectServerLog, type ProjectServersClient } from "./projectServersStore.ts";
import { addressText } from "./serverText.ts";
import "../i18n/groups/projectServers.ts";

/** Closer to the end than this still counts as the end. */
const FOLLOW_SLACK_PX = 24;

function Output({ text }: { readonly text: string }) {
  const t = useWebT();
  const { resolvedTheme } = useTheme();
  const [isFollowing, setFollowing] = useState(true);
  // React hands the element over again whenever the text or isFollowing changes, after the new text is laid out.
  const followEnd = (element: HTMLPreElement | null) => {
    if (element && isFollowing && text !== "") element.scrollTop = element.scrollHeight;
  };
  return (
    <div className="relative flex min-h-0 flex-1 flex-col">
      <pre ref={followEnd} data-project-server-output="" data-following={isFollowing} tabIndex={0} role="log" aria-live="off" aria-label={t("projectServers.logs")}
        onScroll={(event) => { const { scrollHeight, scrollTop, clientHeight } = event.currentTarget; setFollowing(scrollHeight - scrollTop - clientHeight <= FOLLOW_SLACK_PX); }}
        className="m-0 min-h-0 flex-1 overflow-auto bg-(--surface-code-well) px-5 py-3 font-mono text-xs leading-[1.6] whitespace-pre-wrap wrap-anywhere text-foreground outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring">
        {terminalOutputSpans(text, TERMINAL_PALETTES[resolvedTheme]).map((span, index) => (span.style === null ? span.text
          // Spans never reorder and are rebuilt on each update.
          // oxlint-disable-next-line react/no-array-index-key
          : <span key={index} style={span.style}>{span.text}</span>))}
      </pre>
      {isFollowing ? null : (
        <Button size="sm" data-project-server-latest="" className="absolute bottom-3 left-1/2 -translate-x-1/2" onClick={() => setFollowing(true)}>{t("projectServers.latest")}</Button>
      )}
    </div>
  );
}

function Logs({ client, server }: { readonly client: ProjectServersClient; readonly server: ProjectServer }) {
  const t = useWebT();
  const [log] = useState(() => createProjectServerLog(client, server.projectId, server.serverId));
  const { text, loaded, error } = useSyncExternalStore(log.subscribe, log.read, log.read);
  const [reading, setReading] = useState(false);
  const { copyToClipboard, isCopied } = useCopyToClipboard({ onError: (cause) => projectSettingsToast("error", cause.message) });
  const refresh = () => { setReading(true); void log.refresh().then(() => setReading(false)); };
  return (
    <>
      <SheetHeader className="pe-14">
        <SheetTitle>{t("projectServers.logsOf", { name: server.name })}</SheetTitle>
        <SheetDescription className="text-xs">{addressText(server.url)} · {t("projectServers.logsHint")}</SheetDescription>
        <code className="font-mono text-xs wrap-anywhere text-muted-foreground">{server.command}</code>
        <div className="flex gap-2 pt-1">
          <Button size="sm" variant="outline" data-project-server-copy="" disabled={text === ""} onClick={() => copyToClipboard(terminalOutputPlainText(text), undefined)}>{t(isCopied ? "projectServers.copied" : "projectServers.copy")}</Button>
          <Button size="sm" variant="outline" data-project-server-refresh="" disabled={reading} onClick={refresh}>{t("projectServers.refresh")}</Button>
        </div>
      </SheetHeader>
      {error === null ? null : <p role="alert" className="mx-5 mt-0 mb-3 text-xs text-destructive-foreground">{t("projectServers.logsFailed")} {localizeHostError(error)}</p>}
      {text === "" ? (
        <p role="status" className="m-0 flex-1 bg-(--surface-code-well) px-5 py-3 text-xs text-muted-foreground">{error === null ? t(loaded ? "projectServers.logsEmpty" : "projectServers.logsLoading") : null}</p>
      ) : <Output text={text} />}
    </>
  );
}

/** server null: closed. */
export function ProjectServerLogs({ client, server, onClose }: { readonly client: ProjectServersClient; readonly server: ProjectServer | null; readonly onClose: () => void }) {
  return (
    <Sheet open={server !== null} onOpenChange={(open) => { if (!open) onClose(); }}>
      <SheetPopup data-project-server-logs-sheet="" className="max-w-2xl max-sm:w-full">
        {server ? <Logs key={server.serverId} client={client} server={server} /> : null}
      </SheetPopup>
    </Sheet>
  );
}
