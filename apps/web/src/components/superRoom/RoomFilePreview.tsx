import { Tooltip, TooltipTrigger, TooltipPopup } from "../ui/tooltip";
import { roomErrorText } from "./roomText";
import type { EnvironmentId } from "@goat/contracts";
import { useGT } from "gt-react";
import { useFileLineReveal } from "../files/FilePreviewPanel";
import { useProjectFileQuery } from "../files/projectFilesQueryState";
import ReadOnlySourcePreview from "../files/ReadOnlySourcePreview";
import { Button } from "../ui/button";
import { XIcon } from "../solar";

export default function RoomFilePreview({
  environmentId,
  cwd,
  path,
  line,
  revision,
  onClose,
}: {
  environmentId: EnvironmentId;
  cwd: string;
  path: string;
  line?: number | undefined;
  revision: number;
  onClose: () => void;
}) {
  const gt = useGT();
  const file = useProjectFileQuery(environmentId, cwd, path);
  const reveal = useFileLineReveal(path, line ?? null, revision);
  return (
    <aside
      aria-label={path}
      className="flex min-h-0 flex-1 flex-col"
      onKeyDown={(e) => {
        if (e.key === "Escape") onClose();
      }}
    >
      <header className="flex items-center gap-2 border-b border-border px-3 py-2">
        <Tooltip>
          <TooltipTrigger render={<h2 className="min-w-0 flex-1 truncate font-mono text-xs" />}>
            {path}
          </TooltipTrigger>
          <TooltipPopup>{path}</TooltipPopup>
        </Tooltip>
        {line && <span className="text-xs text-muted-foreground">L{line}</span>}
        <Button
          autoFocus
          size="xs"
          variant="ghost-muted"
          aria-label={gt("Close")}
          onClick={onClose}
        >
          <XIcon />
        </Button>
      </header>
      {file.data ? (
        <ReadOnlySourcePreview name={path} text={file.data.contents} onPostRender={reveal} />
      ) : file.error ? (
        <p role="alert" className="break-words p-3 text-sm text-destructive">
          {roomErrorText(gt, file.error)}
        </p>
      ) : (
        <p role="status" className="p-3 text-sm">
          {gt("Loading…")}
        </p>
      )}
    </aside>
  );
}
