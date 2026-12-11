import { DiffFilePathCopyButton } from "../DiffFilePathCopyButton";
import { DiffFileStatus } from "./DiffFileStatus";
import { useWebT } from "~/timeline/webI18n";

export function DiffFileHeaderSuffix({
  filePath,
  hasStat,
  error,
  truncated,
  unknownChangeType,
  onRetry,
}: {
  filePath: string;
  hasStat: boolean;
  error: boolean;
  truncated?: boolean;
  unknownChangeType?: boolean;
  onRetry: (path: string) => void;
}) {
  const t = useWebT();
  return (
    <>
      {unknownChangeType ? <span>{t("changes.panel.unknownChangeType")}</span> : null}
      <span data-diff-copy-path className="inline-flex">
        <DiffFilePathCopyButton filePath={filePath} />
      </span>
      {hasStat ? (
        <DiffFileStatus error={error} truncated={truncated} retry={() => onRetry(filePath)} />
      ) : null}
    </>
  );
}
