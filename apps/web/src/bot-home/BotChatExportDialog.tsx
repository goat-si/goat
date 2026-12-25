// Export of one bot chat as Markdown: reads the whole chat (botChatHistory.ts), then offers the file and a copy. A read
// that did not reach the start of the chat offers neither. Its own chunk, loaded with the first export.
import "../i18n/groups/botChatTools.ts";
import { useRef, useState } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import { Button } from "../components/ui/button";
import { Dialog, DialogAction, DialogDescription, DialogFooter, DialogHeader, DialogPopup, DialogTitle } from "../components/ui/dialog";
import { Spinner } from "../components/ui/spinner";
import { useClient, useHostContext } from "../host/HostProvider.tsx";
import { threadKey } from "../host/threadIdentity.ts";
import { useWebT } from "../i18n/index.ts";
import { useStableCallback } from "../lib/useLatest.ts";
import type { ChatExportFile } from "./botChatExport.ts";
import { ChatHistoryError, readWholeChat, type ChatHistoryFailure } from "./botChatHistory.ts";
import { useCopyFeedback, writeClipboardText } from "./useCopyFeedback.ts";

export interface BotChatExportTarget {
  readonly threadId: string;
  readonly machine: MachineRef | null;
  readonly botId: string;
  readonly botName: string;
}

export interface BotChatExportDialogProps {
  readonly target: BotChatExportTarget | null;
  readonly onClose: () => void;
}

type Progress =
  | { readonly kind: "reading"; readonly lines: number }
  | { readonly kind: "ready"; readonly file: ChatExportFile }
  | { readonly kind: "failed"; readonly reason: Exclude<ChatHistoryFailure, "cancelled"> };

/** The file's builder comes from the bot chat's own chunk, on screen already: see app/BotChat.tsx. */
const loadBuilder = () => import("../app/BotChat.tsx");

const READING: Progress = { kind: "reading", lines: 0 };

export function BotChatExportDialog({ target, onClose }: BotChatExportDialogProps) {
  const t = useWebT();
  // The last chat stays while the dialog fades out.
  const [shown, setShown] = useState(target);
  if (target !== null && target !== shown) setShown(target);
  return (
    <Dialog open={target !== null} onOpenChange={(open) => { if (!open) onClose(); }}>
      <DialogPopup data-chat-export="">
        <DialogHeader><DialogTitle>{t("botChatTools.export.title")}</DialogTitle></DialogHeader>
        {shown ? <ExportBody key={threadKey(shown.threadId, shown.machine ?? undefined)} target={shown} /> : null}
      </DialogPopup>
    </Dialog>
  );
}

function ExportBody({ target }: { readonly target: BotChatExportTarget }) {
  const t = useWebT();
  const client = useClient();
  const { now } = useHostContext();
  const [progress, setProgress] = useState<Progress>(READING);
  const copy = useCopyFeedback();
  const { threadId, machine } = target;

  const reading = useRef<AbortController | null>(null);
  const read = () => {
    const abort = new AbortController();
    reading.current?.abort();
    reading.current = abort;
    setProgress(READING);
    const chatKey = threadKey(threadId, machine ?? undefined);
    const exportedAt = now().toISOString();
    readWholeChat(client, chatKey, {
      signal: abort.signal,
      ...(machine ? { owner: machine } : {}),
      onProgress: (lines) => { if (!abort.signal.aborted) setProgress({ kind: "reading", lines }); },
    }).then(async (lines) => {
      const { chatExportFile } = await loadBuilder();
      return { kind: "ready", file: chatExportFile(client.getSnapshot().state, { ...target, lines, exportedAt }) } as const;
    }).then(
      (ready) => { if (!abort.signal.aborted) setProgress(ready); },
      (error: unknown) => {
        const reason = error instanceof ChatHistoryError ? error.reason : "failed";
        if (!abort.signal.aborted && reason !== "cancelled") setProgress({ kind: "failed", reason });
      },
    );
  };
  // Reads while the dialog's body is up: a ref callback with cleanup, so closing stops the read.
  const readWhileShown = useStableCallback((node: HTMLDivElement | null) => {
    if (!node) return undefined;
    read();
    return () => reading.current?.abort();
  });

  const ready = progress.kind === "ready" ? progress : null;
  const empty = ready !== null && ready.file.messages === 0;
  return (
    <>
      <div ref={readWhileShown} className="px-5 pb-5 text-sm">
        {progress.kind === "reading" ? (
          <DialogDescription className="flex items-center gap-2"><Spinner size="sm" aria-hidden="true" />{t("botChatTools.export.reading", { count: progress.lines })}</DialogDescription>
        ) : null}
        {/* The result is read out, the running count is not. */}
        <div aria-live="polite">
        {progress.kind === "reading" ? null : progress.kind === "failed" ? (
          <DialogDescription role="alert">{t(`botChatTools.export.${progress.reason}`)}</DialogDescription>
        ) : (
          <DialogDescription>{empty ? t("botChatTools.export.empty") : t("botChatTools.export.ready", { count: progress.file.messages })}</DialogDescription>
        )}
        </div>
        {ready?.file.forked ? <p className="mt-2 text-muted-foreground">{t("botChatTools.export.forked")}</p> : null}
        {copy.state === "failed" ? <p role="alert" className="mt-2">{t("botChatTools.export.copyFailed")}</p> : null}
      </div>
      <DialogFooter>
        {progress.kind === "failed" ? (
          <DialogAction onClick={read}>{t("status.action.retry")}</DialogAction>
        ) : (
          <>
            <Button variant="outline" data-export-copy="" disabled={ready === null || empty} onClick={() => { if (ready) copy.run(() => writeClipboardText(ready.file.text)); }}>
              {copy.state === "copied" ? t("botChatTools.export.copied") : t("botChatTools.export.copy")}
            </Button>
            <DialogAction data-export-download="" disabled={ready === null || empty} onClick={() => { if (ready) ready.file.save(); }}>{t("botChatTools.export.download")}</DialogAction>
          </>
        )}
      </DialogFooter>
    </>
  );
}
