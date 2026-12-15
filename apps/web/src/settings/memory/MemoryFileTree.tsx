import { projectRow, projectTree } from "./projectTree";
import { useState, type FormEvent } from "react";
import type { MemoryFileEntry } from "../../host/memory.ts";
import { useWebT, type WebTranslationKey } from "../../i18n/index.ts";
import { Button, Chevron, FAINT, INK, LINE, MUTED, text } from "../../providers/ui.tsx";
import { FileTextIcon, PlusIcon } from "./memoryIcons.tsx";
import {
  NEW_PAGE_FOLDER_OPTIONS,
  buildNewPageTemplate,
  formatMemoryBytes,
  groupEpisodicByMonth,
  groupMemoryFiles,
  memoryFileRowLabel,
  type MemoryOverviewScopeFilter,
} from "./memoryViewModel.ts";
import { buildMemoryPageSlug } from "./memoryPageSlug.ts";
import "./memoryStyles.css";
import { HintTooltip } from "../../HintTooltip.tsx";
import { useImeSafeFormProps } from "../../ui-state/imeForm.ts";

export interface MemoryFileTreeProps {
  readonly files: readonly MemoryFileEntry[];
  readonly selectedPath: string | null;
  readonly loading: boolean;
  /** The file list could not be loaded (its error shows above the tree): no "No memory files yet" then (#5736). */
  readonly failed?: boolean | undefined;
  readonly truncated?: boolean | undefined;
  readonly scopeFilter?: MemoryOverviewScopeFilter | undefined;
  readonly botNames?: ReadonlyMap<string, string> | undefined;
  readonly creatingPage?: boolean | undefined;
  readonly nowIso?: string | undefined;
  readonly expandedFolders: ReadonlySet<string>;
  readonly onToggleFolder: (folderKey: string) => void;
  readonly onSelectFile: (path: string) => void;
  readonly onCreatePage?: ((path: string, initialContent: string) => void) | undefined;
  readonly onResetScope?: (() => void) | undefined;
}

const GROUP_LABEL_KEYS: Readonly<Record<string, WebTranslationKey>> = {
  core: "settings.memory.v3.me",
  conflicts: "settings.memory.tree.group.conflicts",
  projects: "settings.memory.v3.workProjects",
  entities: "settings.memory.v3.entities",
  work: "settings.memory.v3.work",
  playbooks: "settings.memory.v3.playbooks",
  tasks: "settings.memory.v3.tasks",
  external: "settings.memory.v3.external",
  machines: "settings.memory.tree.group.machines",
  companies: "settings.memory.tree.group.companies",
  people: "settings.memory.v3.people",
  concepts: "settings.memory.tree.group.concepts",
  sites: "settings.memory.tree.group.sites",
  agent: "settings.memory.tree.group.agent",
  bots: "settings.memory.tree.group.bots",
  episodic: "settings.memory.v3.journal",
  threads: "settings.memory.tree.group.threads",
  other: "settings.memory.tree.group.other",
};

function displayFileName(path: string, prefix: string | null): string {
  if (prefix !== null && prefix.length > 0 && path.startsWith(prefix)) {
    const rest = path.slice(prefix.length);
    if (rest.length > 0) return rest;
  }
  return path;
}

function buildNewPagePath(prefix: string, rawName: string): {
  readonly fullPath: string;
  readonly title: string;
} | null {
  const trimmed = rawName.trim().replace(/^\/+/, "");
  if (trimmed.length === 0) return null;
  const cleanTitle = trimmed.replace(/\.md$/i, "").replace(/[-_/]+/g, " ").trim() || trimmed;
  if (prefix === "bots/") {
    const segments = trimmed
      .replace(/\.md$/i, "")
      .split("/")
      .filter((segment) => segment.trim().length > 0);
    if (segments.length === 0) return null;
    const slugs = segments.map((segment) => buildMemoryPageSlug(segment));
    if (slugs.some((segment) => segment === null)) return null;
    const joined = slugs.join("/");
    const normalized =
      /\.md$/i.test(trimmed) || segments.length > 1 ? `${joined}.md` : `${joined}/MEMORY.md`;
    return { fullPath: `${prefix}${normalized}`, title: cleanTitle };
  }
  const slug = buildMemoryPageSlug(trimmed);
  if (slug === null) return null;
  return { fullPath: `${prefix}${slug}.md`, title: cleanTitle };
}

export function MemoryFileTree({
  files,
  selectedPath,
  loading,
  failed,
  truncated,
  scopeFilter,
  botNames,
  creatingPage,
  nowIso,
  expandedFolders,
  onToggleFolder,
  onSelectFile,
  onCreatePage,
  onResetScope,
}: MemoryFileTreeProps) {
  const imeForm = useImeSafeFormProps();
  const webT = useWebT();
  const [newPageOpen, setNewPageOpen] = useState(false);
  const [newPageFolder, setNewPageFolder] = useState<string>(
    NEW_PAGE_FOLDER_OPTIONS[0]?.prefix ?? "projects/",
  );
  const [newPageName, setNewPageName] = useState("");
  const [entityKind, setEntityKind] = useState<string>("all");
  const [filter, setFilter] = useState("");
  const query = filter.trim().toLowerCase();

  const groups = groupMemoryFiles(files, scopeFilter ?? "all");

  const { projects, loose } = projectTree(groups.find((group) => group.id === "projects")?.files ?? []);
  const matches = query
    ? groups.flatMap((group) => group.files).filter((file) =>
        [file.title, file.subtitle, file.summary, file.path, projectRow(file, nowIso)?.primary]
          .some((value) => value?.toLowerCase().includes(query)),
      )
    : [];

  const resolveGroupLabel = (groupId: string, fallback: string): string => {
    const key = GROUP_LABEL_KEYS[groupId];
    return key ? webT(key) : fallback;
  };

  const resolveNowIso = (): string => nowIso ?? new Date().toISOString();

  const handleCreateUserMd = () => {
    if (!onCreatePage || creatingPage) return;
    onCreatePage(
      "USER.md",
      buildNewPageTemplate("USER.md", webT("settings.memory.fileTree.userPreferences"), resolveNowIso()),
    );
  };

  const handleNewPageSubmit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (!onCreatePage || creatingPage) return;
    const built = buildNewPagePath(newPageFolder, newPageName);
    if (!built) return;
    onCreatePage(built.fullPath, buildNewPageTemplate(built.fullPath, built.title, resolveNowIso()));
    setNewPageName("");
    setNewPageOpen(false);
  };

  const renderFileRow = (file: MemoryFileEntry, prefix: string | null) => {
    const isSelected = selectedPath === file.path;
    const isTaxonomy = file.path === "TAXONOMY.md";
    const project = projectRow(file, nowIso);
    const label = { ...memoryFileRowLabel(file, displayFileName(file.path, prefix)), ...project };
    return (
      <HintTooltip key={file.path} label={label.tooltip} side="right" describe>
        <button
          type="button"
          className="memory-tree-btn"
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
            backgroundColor: isSelected ? "var(--goat2-surface-muted, #F3F3F3)" : "transparent",
          }}
        >
          <span
            style={{
              display: "inline-flex",
              flexDirection: "column",
              alignItems: "flex-start",
              gap: 1,
              minWidth: 0,
              overflow: "hidden",
            }}
          >
            <span
              style={{
                display: "inline-flex",
                alignItems: "center",
                gap: 6,
                minWidth: 0,
                maxWidth: "100%",
                overflow: "hidden",
              }}
            >
            <span
              data-memory-file-label={label.titled ? "title" : "path"}
              style={{
                ...text(12, isSelected ? INK : MUTED, isSelected ? 600 : undefined),
                ...(label.titled ? {} : { fontFamily: "var(--font-mono, ui-monospace, monospace)" }),
                overflow: "hidden",
                textOverflow: "ellipsis",
                whiteSpace: "nowrap",
                minWidth: 0,
              }}
            >
              {label.primary}
            </span>
            {isTaxonomy ? (
              <span
                data-memory-filing-tag=""
                style={{
                  ...text(12, FAINT),
                  backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
                  border: "1px solid var(--goat2-border, #ECECEC)",
                  borderRadius: 999,
                  padding: "0 5px",
                  whiteSpace: "nowrap",
                  flexShrink: 0,
                }}
              >
                ({webT("settings.memory.tree.filingTag")})
              </span>
            ) : null}
            </span>
            {label.secondary !== null ? (
              <span
                data-memory-file-secondary=""
                style={{
                  ...text(12, FAINT),
                  fontFamily: project ? "inherit" : "var(--font-mono, ui-monospace, monospace)",
                  overflow: "hidden",
                  textOverflow: "ellipsis",
                  whiteSpace: "nowrap",
                  maxWidth: "100%",
                }}
              >
                {label.secondary}
              </span>
            ) : null}
          </span>
          <span style={{ display: "inline-flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
            {file.hasConflict ? (
              <span
                aria-label={webT("settings.memory.tree.hasConflict")}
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
            <span
              style={{
                ...text(12, FAINT),
                whiteSpace: "nowrap",
                fontVariantNumeric: "tabular-nums",
              }}
            >
              <span className={project ? "memory-project-size" : undefined}>{formatMemoryBytes(file.bytes)}</span>
            </span>
          </span>
        </button>
      </HintTooltip>
    );
  };

  return (
    <nav
      aria-label={webT("settings.memory.tree.aria")}
      data-memory-file-tree=""
      style={{
        display: "flex",
        flexDirection: "column",
        gap: 10,
        minWidth: 0,
      }}
    >
      {files.length > 0 ? (
        <input type="search" className="memory-tree-filter" value={filter}
          aria-label={webT("settings.memory.tree.filter")} placeholder={webT("settings.memory.tree.filter")}
          onChange={(event) => setFilter(event.currentTarget.value)}
          onKeyDown={(event) => {
            if (event.key === "Escape" && filter && !event.nativeEvent.isComposing) {
              event.stopPropagation();
              setFilter("");
            }
          }}
        />
      ) : null}
      {files.length === 0 ? (
        loading ? (
          <div
            data-memory-tree-loading=""
            style={{ display: "flex", flexDirection: "column", gap: 8, padding: "6px 8px" }}
          >
            <div className="memory-skeleton" style={{ height: 14, width: "60%" }} />
            <div className="memory-skeleton" style={{ height: 26, width: "100%" }} />
            <div className="memory-skeleton" style={{ height: 26, width: "92%" }} />
            <div className="memory-skeleton" style={{ height: 26, width: "84%" }} />
            <span style={text(12, MUTED)}>{webT("settings.memory.tree.loading")}</span>
          </div>
        ) : failed ? null : (
          <div
            data-memory-tree-empty=""
            style={{
              padding: "14px 10px",
              borderRadius: 10,
              border: "1px solid var(--goat2-border, #ECECEC)",
              backgroundColor: "var(--goat2-surface, #FFFFFF)",
              display: "flex",
              flexDirection: "column",
              gap: 8,
            }}
          >
            <div style={{ display: "inline-flex", alignItems: "center", gap: 6, color: MUTED }}>
              <FileTextIcon size={15} />
              <span style={text(13, INK, 600)}>{webT("settings.memory.tree.emptyTitle")}</span>
            </div>
            <p style={{ ...text(12, MUTED), margin: 0, lineHeight: 1.5 }}>
              {webT("settings.memory.tree.emptyDescription")}
            </p>
            {onCreatePage ? (
              <div>
                <button
                  type="button"
                  data-memory-create-user-md=""
                  disabled={creatingPage}
                  onClick={handleCreateUserMd}
                  style={{
                    all: "unset",
                    boxSizing: "border-box",
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 6,
                    height: 28,
                    paddingInline: 10,
                    borderRadius: 8,
                    backgroundColor: INK,
                    color: "var(--goat2-primary-ink, #FFFFFF)",
                    cursor: creatingPage ? "default" : "pointer",
                    opacity: creatingPage ? 0.55 : 1,
                  }}
                >
                  <PlusIcon size={13} />
                  <span style={{ ...text(12, "var(--goat2-primary-ink, #FFFFFF)", 500), whiteSpace: "nowrap" }}>
                    {webT("settings.memory.tree.createUserMd")}
                  </span>
                </button>
              </div>
            ) : null}
          </div>
        )
      ) : query ? (
        <div className="memory-project-files">
          {matches.length ? matches.map((file) => renderFileRow(file, null))
            : <span style={text(12, MUTED)}>{webT("settings.memory.search.empty")}</span>}
        </div>
      ) : groups.length === 0 ? (
        <div
          data-memory-tree-scope-empty=""
          style={{
            padding: "12px 8px",
            display: "flex",
            flexDirection: "column",
            alignItems: "flex-start",
            gap: 8,
            ...text(12, MUTED),
          }}
        >
          <span>{webT("settings.memory.tree.emptyTitle")}</span>
          {onResetScope ? (
            <Button onClick={onResetScope}>{webT("settings.memory.fileTree.showAllScopes")}</Button>
          ) : null}
        </div>
      ) : (
        groups.map((group) => {
          const isTopLevel = group.prefix === null;
          const folderKey = group.prefix ?? group.id;
          const isOpen = isTopLevel || expandedFolders.has(group.id) || expandedFolders.has(folderKey);
          const hasConflicts = group.isConflictGroup && group.files.length > 0;
          const groupLabel = resolveGroupLabel(group.id, group.label);
          const entityKinds = ["person", "org", "school", "course", "service", "place", "other"] as const;
          const presentKinds = entityKinds.filter((kind) => group.files.some((file) => file.entityKind === kind));
          const shownFiles = group.id === "people" && entityKind !== "all" ? group.files.filter((file) => file.entityKind === entityKind) : group.files;
          const episodicMonths = group.id === "episodic" ? groupEpisodicByMonth(group.files) : null;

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
              {group.id === "external" && group.files.length === 0 ? (
                <button
                  type="button"
                  className="memory-tree-btn"
                  data-memory-external-jump=""
                  onClick={() =>
                    document.getElementById("memory-external-sources")?.scrollIntoView({ block: "start" })
                  }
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
                    <Chevron />
                    <span style={{ ...text(12, INK, 500), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                      {groupLabel}
                    </span>
                  </span>
                  <span style={{ ...text(12, FAINT) }}>{webT("settings.memory.v3.readOnly")}</span>
                </button>
              ) : isTopLevel ? (
                <div
                  style={{
                    padding: "2px 8px 4px",
                    ...text(12, FAINT, 600),
                    letterSpacing: "0.02em",
                    textTransform: "uppercase",
                  }}
                >
                  {groupLabel}
                </div>
              ) : (
                <button
                  type="button"
                  className="memory-tree-btn"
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
                      {groupLabel}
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
                          ...text(12, "var(--goat2-status-warn, #C27A0E)", 600),
                          fontVariantNumeric: "tabular-nums",
                        }}
                      >
                        {group.files.length}
                      </span>
                    ) : (
                      <span style={{ ...text(12, FAINT), fontVariantNumeric: "tabular-nums" }}>
                        {group.files.length}
                      </span>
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
                  {group.id === "people" && presentKinds.length > 0 ? (
                    <div role="group" aria-label={webT("settings.memory.v3.people")} style={{ display: "flex", flexWrap: "wrap", gap: 4, padding: "2px 4px 4px" }}>
                      {(["all", ...presentKinds] as const).map((kind) => (
                        <button key={kind} type="button" className="memory-tree-btn memory-entity-pill" aria-pressed={entityKind === kind} onClick={() => setEntityKind(kind)}>
                          {webT(`settings.memory.v3.${kind}`)}
                        </button>
                      ))}
                    </div>
                  ) : null}
                  {episodicMonths !== null ? (
                    episodicMonths.map((month) => {
                      const monthToggleKey = `episodic-month:${month.monthKey}`;
                      const isMonthOpen = expandedFolders.has(monthToggleKey);
                      const handleToggleMonth = () => onToggleFolder(monthToggleKey);
                      return (
                        <div
                          key={month.monthKey}
                          data-memory-episodic-month={month.monthKey}
                          style={{ display: "flex", flexDirection: "column", gap: 2 }}
                        >
                          <button
                            type="button"
                            className="memory-tree-btn"
                            aria-expanded={isMonthOpen}
                            data-memory-folder-toggle={monthToggleKey}
                            onClick={handleToggleMonth}
                            style={{
                              appearance: "none",
                              border: "none",
                              boxSizing: "border-box",
                              display: "flex",
                              alignItems: "center",
                              justifyContent: "space-between",
                              gap: 6,
                              margin: 0,
                              padding: "4px 8px",
                              borderRadius: 6,
                              cursor: "pointer",
                              textAlign: "left",
                              width: "100%",
                            }}
                          >
                            <span style={{ display: "inline-flex", alignItems: "center", gap: 5, minWidth: 0 }}>
                              <Chevron open={isMonthOpen} />
                              <span style={{ ...text(12, MUTED, 500), fontVariantNumeric: "tabular-nums" }}>
                                {month.label}
                              </span>
                            </span>
                            <span style={{ ...text(12, FAINT), fontVariantNumeric: "tabular-nums" }}>
                              {month.files.length}
                            </span>
                          </button>
                          {isMonthOpen ? (
                            <div style={{ display: "flex", flexDirection: "column", gap: 2, paddingLeft: 10 }}>
                              {month.files.map((file) => renderFileRow(file, group.prefix))}
                            </div>
                          ) : null}
                        </div>
                      );
                    })
                  ) : group.id === "projects" ? (
                    <>
                      {projects.map(({ prefix, name, members }) => {
                        const open = expandedFolders.has(prefix);
                        return (
                          <div key={prefix} data-memory-project={prefix}>
                            <button type="button" className="memory-tree-btn memory-project-toggle"
                              aria-expanded={open} data-memory-folder-toggle={prefix}
                              onClick={() => onToggleFolder(prefix)}>
                              <Chevron open={open} />
                              <span style={text(12, INK, 600)}>{name}</span>
                              <span style={text(12, MUTED)}>{members.length}</span>
                            </button>
                            {open ? (
                              <div className="memory-project-files">
                                {members.map((file) => renderFileRow(file, prefix))}
                              </div>
                            ) : null}
                          </div>
                        );
                      })}
                      {loose.map((file) => renderFileRow(file, group.prefix))}
                    </>
                  ) : group.id === "bots" ? (
                    Array.from(new Set(group.files.map((file) => file.path.split("/")[1]).filter((id): id is string => Boolean(id)))).map((botId) => {
                      const botPrefix = `bots/${botId}/`;
                      const botFiles = group.files.filter((file) => file.path.startsWith(botPrefix));
                      const open = expandedFolders.has(botPrefix);
                      const botLabel = botNames?.get(botId)?.trim() || botId;
                      return (
                        <div key={botId} data-memory-bot-group={botId} style={{ display: "flex", flexDirection: "column", gap: 2 }}>
                          <button
                            type="button"
                            className="memory-tree-btn"
                            aria-expanded={open}
                            onClick={() => onToggleFolder(botPrefix)}
                            style={{
                              appearance: "none",
                              border: "none",
                              boxSizing: "border-box",
                              display: "flex",
                              alignItems: "center",
                              justifyContent: "space-between",
                              gap: 6,
                              margin: 0,
                              padding: "4px 8px",
                              borderRadius: 6,
                              cursor: "pointer",
                              textAlign: "left",
                              width: "100%",
                            }}
                          >
                            <span style={{ display: "inline-flex", alignItems: "center", gap: 5, minWidth: 0 }}>
                              <Chevron open={open} />
                              <span style={{ ...text(12, MUTED, 500), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                                {botLabel}
                              </span>
                            </span>
                            <span style={{ ...text(12, FAINT), fontVariantNumeric: "tabular-nums" }}>
                              {botFiles.length}
                            </span>
                          </button>
                          {open ? (
                            <div style={{ display: "flex", flexDirection: "column", gap: 2, paddingLeft: 10 }}>
                              {botFiles.map((file) => renderFileRow(file, botPrefix))}
                            </div>
                          ) : null}
                        </div>
                      );
                    })
                  ) : (
                    shownFiles.map((file) => renderFileRow(file, group.prefix))
                  )}
                </div>
              ) : null}
            </div>
          );
        })
      )}

      {onCreatePage ? (
        <div
          style={{
            paddingTop: 8,
            borderTop: `1px solid ${LINE}`,
            display: "flex",
            flexDirection: "column",
            gap: 8,
          }}
        >
          <button
            type="button"
            className="memory-tree-btn"
            aria-expanded={newPageOpen}
            data-memory-new-page-trigger=""
            disabled={creatingPage}
            onClick={() => setNewPageOpen((open) => !open)}
            style={{
              all: "unset",
              boxSizing: "border-box",
              display: "flex",
              alignItems: "center",
              gap: 6,
              padding: "6px 8px",
              borderRadius: 7,
              cursor: creatingPage ? "default" : "pointer",
              color: MUTED,
              opacity: creatingPage ? 0.55 : 1,
            }}
          >
            <PlusIcon size={14} />
            <span style={text(12, INK, 500)}>{webT("settings.memory.tree.newPageIn")}</span>
          </button>

          {newPageOpen ? (
            <form {...imeForm}
              data-memory-new-page-form=""
              onSubmit={handleNewPageSubmit}
              style={{
                display: "flex",
                flexDirection: "column",
                gap: 6,
                padding: "8px",
                borderRadius: 8,
                border: "1px solid var(--goat2-border, #ECECEC)",
                backgroundColor: "var(--goat2-surface, #FFFFFF)",
              }}
            >
              <select
                className="goat2-select"
                aria-label={webT("settings.memory.tree.newPageIn")}
                data-memory-new-page-folder=""
                value={newPageFolder}
                disabled={creatingPage}
                onChange={(event) => setNewPageFolder(event.target.value)}
                style={{
                  boxSizing: "border-box",
                  height: 28,
                  padding: "0 28px 0 8px",
                  borderRadius: 7,
                  border: "1px solid var(--goat2-input-border, #D8DADF)",
                  backgroundColor: "var(--goat2-surface-subtle, #F7F7F8)",
                  ...text(12, INK, 500),
                }}
              >
                {NEW_PAGE_FOLDER_OPTIONS.map((option) => {
                  const id = option.prefix.slice(0, -1);
                  return (
                    <option key={option.prefix} value={option.prefix}>
                      {resolveGroupLabel(id, option.label)}
                    </option>
                  );
                })}
              </select>
              <input
                type="text"
                aria-label={webT("settings.memory.tree.newPageNamePlaceholder")}
                data-memory-new-page-name=""
                placeholder={webT("settings.memory.tree.newPageNamePlaceholder")}
                value={newPageName}
                disabled={creatingPage}
                onChange={(event) => setNewPageName(event.target.value)}
                style={{
                  boxSizing: "border-box",
                  height: 28,
                  padding: "0 8px",
                  borderRadius: 6,
                  border: "1px solid var(--goat2-border-strong, #DADADA)",
                  backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
                  ...text(12, INK),
                  fontFamily: "var(--font-mono, ui-monospace, monospace)",
                }}
              />
              <div style={{ display: "flex", alignItems: "center", justifyContent: "flex-end", gap: 6 }}>
                <Button
                  disabled={Boolean(creatingPage)}
                  onClick={() => {
                    setNewPageOpen(false);
                    setNewPageName("");
                  }}
                >
                  {webT("settings.memory.tree.cancel")}
                </Button>
                <button
                  type="submit"
                  data-memory-new-page-submit=""
                  disabled={creatingPage || newPageName.trim().length === 0}
                  style={{
                    all: "unset",
                    boxSizing: "border-box",
                    display: "inline-flex",
                    alignItems: "center",
                    height: 28,
                    paddingInline: 10,
                    borderRadius: 8,
                    backgroundColor: INK,
                    cursor: creatingPage || newPageName.trim().length === 0 ? "default" : "pointer",
                    opacity: creatingPage || newPageName.trim().length === 0 ? 0.5 : 1,
                  }}
                >
                  <span style={{ ...text(12, "var(--goat2-primary-ink, #FFFFFF)", 500), whiteSpace: "nowrap" }}>
                    {webT("settings.memory.tree.create")}
                  </span>
                </button>
              </div>
            </form>
          ) : null}
        </div>
      ) : null}

      {truncated ? (
        <div
          style={{
            padding: "8px 8px 0",
            borderTop: `1px solid ${LINE}`,
            ...text(12, FAINT),
          }}
        >
          {webT("settings.memory.tree.truncated")}
        </div>
      ) : null}
    </nav>
  );
}
