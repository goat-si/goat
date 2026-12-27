import { useWebT } from "../../i18n/index.ts";
import { Button, text } from "../../providers/ui.tsx";

/** Names the files whose save failed while the person was somewhere else. The reason stands with each file. */
export function MemoryNotSavedNotice({ files, onOpen }: { readonly files: readonly string[]; readonly onOpen: (path: string) => void }) {
  const webT = useWebT();
  return files.map((path) => (
    <div
      key={path}
      role="alert"
      data-memory-not-saved={path}
      style={{
        display: "flex",
        alignItems: "center",
        justifyContent: "space-between",
        gap: 12,
        flexWrap: "wrap",
        backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
        border: "1px solid var(--goat2-status-warn, #C27A0E)",
        borderRadius: "var(--radius-control)",
        padding: "10px 14px",
      }}
    >
      <span style={{ ...text(12, "var(--goat2-status-warn, #C27A0E)", 500), overflowWrap: "anywhere" }}>{webT("settings.memory.notSaved", { path })}</span>
      <Button onClick={() => onOpen(path)}>{webT("chat.openFile")}</Button>
    </div>
  ));
}
