import type { MemoryFileEntry } from "../../host/memory.ts";
import { Chevron, FAINT, INK, LINE, MUTED, text } from "../../providers/ui.tsx";
import { formatMemoryBytes, groupMemoryFiles } from "./memoryViewModel.ts";

export interface MemoryFileTreeProps {
  readonly files: readonly MemoryFileEntry[];
  readonly selectedPath: string | null;
  readonly loading: boolean;
  readonly truncated?: boolean | undefined;
  readonly expandedFolders: ReadonlySet<string>;
  readonly onToggleFolder: (folderKey: string) => void;
  readonly onSelectFile: (path: string) => void;
}

function displayFileName(path: string, prefix: string | null): string {
  if (prefix !== null && prefix.length > 0 && path.startsWith(prefix)) {
    const rest = path.slice(prefix.length);
    if (rest.length > 0) return rest;
  }
  return path;
}

export function MemoryFileTree({
  files,
  selectedPath,
  loading,
  truncated,
  expandedFolders,
  onToggleFolder,
  onSelectFile,
}: MemoryFileTreeProps) {
  const groups = groupMemoryFiles(files);

  return (
    <nav
      aria-label="Memory files"
      data-memory-file-tree=""
      style={{
        display: "flex",
        flexDirection: "column",
        gap: 10,
        minWidth: 0,
      }}
    >
      {files.length === 0 ? (
        <div style={{ padding: "12px 10px", ...text(12, MUTED) }}>
          {loading ? "Loading memory files…" : "No memory files yet."}
        </div>
      ) : (
        groups.map((group) => {
          const isTopLevel = group.prefix === null;
          const folderKey = group.prefix ?? group.id;
          const isOpen =
            isTopLevel ||
            expandedFolders.has(group.id) ||
            (group.prefix !== null && expandedFolders.has(group.prefix));
          const hasConflicts = group.isConflictGroup && group.files.length > 0;

          return (
            <div
              key={group.id}
              data-memory-tree-group={group.id}
              style={{
                display: "flex",
                flexDirection: "column",
                gap: 2,
              }}
            >
              {isTopLevel ? (
                <div
                  style={{
                    padding: "2px 8px 4px",
                    ...text(11, FAINT, 600),
                    letterSpacing: "0.02em",
                    textTransform: "uppercase",
                  }}
                >
                  {group.label}
                </div>
              ) : (
                <button
                  type="button"
                  aria-expanded={isOpen}
                  data-memory-folder-toggle={folderKey}
                  onClick={() => onToggleFolder(folderKey)}
                  style={{
                    all: "unset",
                    boxSizing: "border-box",
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: 6,
                    padding: "5px 8px",
                    borderRadius: 6,
                    cursor: "pointer",
                  }}
                >
                  <span style={{ display: "inline-flex", alignItems: "center", gap: 6, minWidth: 0 }}>
                    <Chevron open={isOpen} />
                    <span
                      style={{
                        ...text(12, INK, 500),
                        overflow: "hidden",
                        textOverflow: "ellipsis",
                        whiteSpace: "nowrap",
                      }}
                    >
                      {group.label}
                    </span>
                  </span>
                  <span style={{ display: "inline-flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
                    {hasConflicts ? (
                      <span
                        data-memory-conflict-pill=""
                        style={{
                          backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
                          border: "1px solid var(--goat2-status-warn, #C27A0E)",
                          borderRadius: 999,
                          padding: "0 6px",
                          ...text(11, "var(--goat2-status-warn, #C27A0E)", 600),
                        }}
                      >
                        {group.files.length}
                      </span>
                    ) : (
                      <span style={text(11, FAINT)}>{group.files.length}</span>
                    )}
                  </span>
                </button>
              )}

              {isOpen ? (
                <div
                  style={{
                    display: "flex",
                    flexDirection: "column",
                    gap: 2,
                    paddingLeft: isTopLevel ? 0 : 12,
                  }}
                >
                  {group.files.length === 0 ? (
                    <div style={{ padding: "4px 8px", ...text(11, FAINT) }}>Empty</div>
                  ) : (
                    group.files.map((file) => {
                      const isSelected = selectedPath === file.path;
                      return (
                        <button
                          key={file.path}
                          type="button"
                          aria-current={isSelected ? "true" : undefined}
                          data-memory-file-item={file.path}
                          onClick={() => onSelectFile(file.path)}
                          style={{
                            all: "unset",
                            boxSizing: "border-box",
                            display: "flex",
                            alignItems: "center",
                            justifyContent: "space-between",
                            gap: 8,
                            padding: "6px 8px",
                            borderRadius: 7,
                            cursor: "pointer",
                            backgroundColor: isSelected
                              ? "var(--goat2-surface-muted, #F3F3F3)"
                              : "transparent",
                          }}
                        >
                          <span
                            style={{
                              ...text(12, isSelected ? INK : MUTED, isSelected ? 600 : undefined),
                              fontFamily: "var(--font-mono, ui-monospace, monospace)",
                              overflow: "hidden",
                              textOverflow: "ellipsis",
                              whiteSpace: "nowrap",
                              minWidth: 0,
                            }}
                          >
                            {displayFileName(file.path, group.prefix)}
                          </span>
                          <span style={{ display: "inline-flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
                            {file.hasConflict ? (
                              <span
                                aria-label="Has conflict"
                                data-memory-file-conflict-dot=""
                                style={{
                                  width: 6,
                                  height: 6,
                                  borderRadius: 999,
                                  backgroundColor: "var(--goat2-status-warn, #C27A0E)",
                                  flexShrink: 0,
                                }}
                              />
                            ) : null}
                            <span style={{ ...text(11, FAINT), whiteSpace: "nowrap" }}>
                              {formatMemoryBytes(file.bytes)}
                            </span>
                          </span>
                        </button>
                      );
                    })
                  )}
                </div>
              ) : null}
            </div>
          );
        })
      )}

      {truncated ? (
        <div
          style={{
            padding: "8px 8px 0",
            borderTop: `1px solid ${LINE}`,
            ...text(11, FAINT),
          }}
        >
          Showing the first set of files. Use search to find older pages.
        </div>
      ) : null}
    </nav>
  );
}
