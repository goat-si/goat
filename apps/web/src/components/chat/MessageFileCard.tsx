// A file of a message as a card: its name, type and size, open and save. The save button is shared with the
// person's own file rows.
import { useState } from "react";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import { useWebT } from "../../i18n/index.ts";
import { mintThreadAssetUrl } from "../../timeline/assetUrl.ts";
import { useTimelineThreadId } from "../../timeline/threadContext.ts";
import type { ChatFileAttachment } from "../../types";
import { DownloadIcon, RotateCwIcon } from "~/components/solar";
import { formatAttachmentSize } from "~/lib/attachmentUpload.ts";
import { saveFile } from "~/timeline/saveFile";
import { Button } from "../ui/button";
import { Spinner } from "../ui/spinner";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";
import { PierreEntryIcon } from "./PierreEntryIcon";
import "../../i18n/groups/threadView.ts";

export type FileSaveState = "idle" | "saving" | "failed" | "gone";

/** The host's reasons for a file it no longer holds; every other failure may pass, so it offers a retry. */
const GONE_REASONS = new Set(["attachment_not_found", "asset_not_found"]);

export function useSaveMessageFile(file: Pick<ChatFileAttachment, "id" | "name">) {
  const client = useOptionalHostClient();
  const threadId = useTimelineThreadId();
  const [state, setState] = useState<FileSaveState>("idle");
  const save = async () => {
    if (state === "saving") return;
    setState("saving");
    let next: FileSaveState = "failed";
    try {
      const minted =
        client && threadId
          ? await mintThreadAssetUrl(client, threadId, file.id, (reason) => {
              if (GONE_REASONS.has(reason)) next = "gone";
            })
          : null;
      const response = minted ? await fetch(minted.url) : null;
      if (response?.ok) {
        saveFile(await response.blob(), file.name);
        next = "idle";
      } else if (response?.status === 404 || response?.status === 410) {
        next = "gone";
      }
    } catch {
      // The host or the network went away on the way: the card says so and offers a retry.
      next = "failed";
    }
    setState(next);
  };
  return { state, save };
}

export function FileSaveButton(props: {
  readonly name: string;
  readonly state: FileSaveState;
  readonly onSave: () => void;
}) {
  const t = useWebT();
  const label = t(props.state === "failed" ? "threadView.file.retryNamed" : "threadView.downloadNamed", {
    name: props.name,
  });
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <Button
            size="icon-xs"
            variant="ghost-muted"
            aria-label={label}
            disabled={props.state === "saving"}
            onClick={props.onSave}
          />
        }
      >
        {props.state === "saving" ? <Spinner size="xs" /> : props.state === "failed" ? <RotateCwIcon /> : <DownloadIcon />}
      </TooltipTrigger>
      <TooltipPopup side="top">{label}</TooltipPopup>
    </Tooltip>
  );
}

/** "HWP" for "contract.hwp"; a name without a usable extension has no type. */
function fileTypeLabel(name: string): string | null {
  const extension = /\.([\p{L}\p{N}]{1,8})$/u.exec(name)?.[1];
  return extension ? extension.toUpperCase() : null;
}

export function MessageFileCard(props: {
  readonly file: ChatFileAttachment;
  readonly theme: "light" | "dark";
  readonly onOpen: () => void;
}) {
  const t = useWebT();
  const { file } = props;
  const { state, save } = useSaveMessageFile(file);
  const size = formatAttachmentSize(file.sizeBytes);
  const type = fileTypeLabel(file.name);
  const status =
    state === "saving"
      ? t("threadView.file.saving")
      : state === "failed"
        ? t("threadView.file.failed")
        : state === "gone"
          ? t("threadView.file.gone")
          : null;
  return (
    <div
      data-message-file-card={file.id}
      data-file-state={state}
      className="border-border bg-card flex w-full max-w-sm min-w-0 items-center gap-2 rounded-xl border p-2 pr-3"
    >
      <button
        type="button"
        aria-label={t("composer.preview", { label: file.name })}
        disabled={state === "gone"}
        onClick={props.onOpen}
        className="hover:bg-muted/60 focus-visible:ring-ring/70 flex min-w-0 flex-1 cursor-pointer items-center gap-3 rounded-lg p-1 text-left focus-visible:ring-2 focus-visible:outline-none disabled:cursor-default disabled:opacity-60"
      >
        <span className="bg-muted flex size-10 shrink-0 items-center justify-center rounded-lg">
          <PierreEntryIcon pathValue={file.name} kind="file" theme={props.theme} className="size-5" />
        </span>
        <span className="flex min-w-0 flex-1 flex-col gap-0.5">
          <span className="line-clamp-2 text-sm font-medium [overflow-wrap:anywhere]">{file.name}</span>
          <span role={status ? "status" : undefined} className="text-muted-foreground text-xs tabular-nums">
            {status ?? (type ? type + " · " + size : size)}
          </span>
        </span>
      </button>
      {state === "gone" || file.downloadable === false ? null : (
        <FileSaveButton name={file.name} state={state} onSave={() => void save()} />
      )}
    </div>
  );
}
