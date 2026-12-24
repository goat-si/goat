import { CheckIcon, CopyIcon } from "~/components/solar";
import { useRef } from "react";
import { useCopyToClipboard } from "../hooks/useCopyToClipboard";
import { cn } from "../lib/utils";
import { ANCHORED_COPY_TOAST_TIMEOUT_MS, showAnchoredCopyErrorToast } from "./ui/anchoredCopyToast";
import { Button } from "./ui/button";
import { Tooltip, TooltipPopup, TooltipTrigger } from "./ui/tooltip";
import "../i18n/groups/fileView.ts";
import { useWebT } from "../i18n/index.ts";

export function DiffFilePathCopyButton({ filePath }: { filePath: string }) {
  const t = useWebT();
  const ref = useRef<HTMLButtonElement>(null);
  const { copyToClipboard, isCopied } = useCopyToClipboard<void>({
    onError: (error) => showAnchoredCopyErrorToast(ref, error),
    timeout: ANCHORED_COPY_TOAST_TIMEOUT_MS,
  });

  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <Button
            ref={ref}
            size="icon-micro"
            variant="ghost-muted"
            aria-label={t("fileView.copy.filePath")}
            onClick={() => copyToClipboard(filePath, undefined)}
          />
        }
      >
        {isCopied ? (
          <CheckIcon className={cn("size-3", isCopied && "text-success")} />
        ) : (
          <CopyIcon className={cn("size-3", isCopied && "text-success")} />
        )}
      </TooltipTrigger>
      <TooltipPopup>
        <p>{isCopied ? t("files.preview.copied") : t("mediaGen.card.copyPath")}</p>
      </TooltipPopup>
    </Tooltip>
  );
}
