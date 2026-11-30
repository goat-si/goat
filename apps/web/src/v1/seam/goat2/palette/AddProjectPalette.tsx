// Add-project-only port of CommandPalette.tsx:700-762, 964-985, 1027-1150, 1870-1975, 2270-2309, 2650-2720 @ 916b5ccc1b2.
import { useEffect, useRef, useState } from 'react';
import { ProjectId } from '@goat/contracts';
import { scopeProjectRef } from '@goat/client-runtime/environment';
import type { DirectoryBrowse, Project, ThreadCard } from '@goat2/contracts-rs';
import { getFilesystemBrowsePath } from '@goat/client-runtime/state/filesystem';
import { appendBrowsePathSegment, hasTrailingPathSeparator, resolveProjectPathForDispatch } from '@goat/client-runtime/state/projects';
import { onOpenCommandPalette } from '../../../commandPaletteBus';
import { CommandPaletteDialogFrame } from '../../../components/CommandPaletteDialogFrame';
import { FolderIcon, FolderPlusIcon, FolderGitIcon, LinkIcon } from '../../../components/solar';
import { CommandDialog } from '../../../components/ui/command';
import { stackedThreadToast, toastManager } from '../../../components/ui/toast';
import { addProjectFromFolder } from '../addProject';
import { GOAT2_ENVIRONMENT_ID } from '../environment';
import { targetNewThread } from '../newThreadDraft';
import { browseErrorMessage, browseRequestPath, filterFilesystemBrowseEntries, getFilesystemBrowseTabCompletion } from './browse';

export interface AddProjectPaletteProps {
  readonly browse: (partialPath: string, cwd?: string) => Promise<DirectoryBrowse | { error: { code?: string; reason?: string; message: string } }>;
  readonly openProjectFolder: (workspaceRoot: string) => Promise<{ project: Project; created: boolean } | { error: string }>;
  readonly cards: () => Readonly<Record<string, ThreadCard>>;
  readonly openThread: (threadId: string) => void;
  readonly openNewThread: () => void;
  readonly projectsUnavailable: () => string | null;
  readonly cwd?: string | null;
}

export function AddProjectPalette(props: AddProjectPaletteProps) {
  const [open, setOpen] = useState(false);
  const [view, setView] = useState<'sources' | 'browse'>('sources');
  const [query, setQuery] = useState('~/');
  const [result, setResult] = useState<DirectoryBrowse | null>(null);
  const [error, setError] = useState<string | null>(null);
  // GOAT 2 delta: v1 creates a missing folder (createWorkspaceRootIfMissing); GOAT 2's open_project_folder does not yet.
  const [missing, setMissing] = useState(false);
  const [busy, setBusy] = useState(false);
  const [loading, setLoading] = useState(false);
  const [sourceQuery, setSourceQuery] = useState('');
  const [highlight, setHighlight] = useState(-1);
  const [truncatedDirectory, setTruncatedDirectory] = useState<string | null>(null);
  const latest = useRef(props);
  latest.current = props;
  useEffect(() => onOpenCommandPalette((detail) => {
    if (detail.open !== 'add-project') return;
    setView('sources'); setSourceQuery(''); setQuery('~/'); setResult(null); setError(null); setHighlight(-1); setTruncatedDirectory(null); setOpen(true);
  }), []);
  const path = getFilesystemBrowsePath(query);
  const requestPath = browseRequestPath(path.directoryPath, path.filterQuery, truncatedDirectory === path.directoryPath);
  useEffect(() => {
    if (!open || view !== 'browse' || !path.isBrowsing || !path.directoryPath) { setLoading(false); setResult(null); setError(null); setMissing(false); return; }
    let current = true;
    setResult(null); setError(null); setMissing(false); setLoading(true);
    void latest.current.browse(requestPath, latest.current.cwd ?? undefined).then((response) => {
      if (!current) return;
      if ('error' in response) { setError(browseErrorMessage(response.error)); setMissing(response.error.reason === 'path_missing'); } else {
        setResult(response);
        if (response.truncated) setTruncatedDirectory(path.directoryPath);
      }
      setLoading(false);
    }).catch((reason: unknown) => { if (current) { setError(reason instanceof Error ? reason.message : 'Could not browse folders.'); setLoading(false); } });
    return () => { current = false; };
  }, [open, view, path.directoryPath, path.isBrowsing, requestPath, props.cwd]);
  const { visibleEntries: entries, exactEntry: exact } = filterFilesystemBrowseEntries(result?.entries ?? [], path.filterQuery);
  // A typed name with no matching folder would also be created by v1; GOAT 2 refuses it the same way.
  const absent = missing || (result !== null && !hasTrailingPathSeparator(query) && path.filterQuery !== '' && exact === null);
  const submit = async () => {
    if (busy || loading || absent) return;
    const unavailable = latest.current.projectsUnavailable();
    if (unavailable) { toastManager.add(stackedThreadToast({ type: 'error', title: 'Failed to add project', description: `Projects are not available yet: ${unavailable}` })); return; }
    const rawFolder = hasTrailingPathSeparator(query) ? (result?.parentPath ?? query.trim()) : (exact?.fullPath ?? query.trim());
    const folder = resolveProjectPathForDispatch(rawFolder, latest.current.cwd);
    if (!folder) return;
    setBusy(true);
    try {
      const done = await addProjectFromFolder({
        pickFolder: undefined, openProjectFolder: latest.current.openProjectFolder, cards: latest.current.cards,
        openThread: latest.current.openThread,
        newThreadIn: (project) => { targetNewThread(scopeProjectRef(GOAT2_ENVIRONMENT_ID, ProjectId.make(project.id))); latest.current.openNewThread(); },
        toastError: (title, description) => { toastManager.add(stackedThreadToast({ type: 'error', title, description })); },
      }, folder);
      if (done) setOpen(false);
    } catch (reason) { toastManager.add(stackedThreadToast({ type: 'error', title: 'Failed to add project', description: reason instanceof Error ? reason.message : 'An error occurred.' })); }
    finally { setBusy(false); }
  };
  const browseTo = (name: string) => { setQuery(appendBrowsePathSegment(query, name)); setHighlight(-1); };
  return <CommandDialog open={open} onOpenChange={setOpen}>
    <CommandPaletteDialogFrame mode="command" setOpen={setOpen}>
      {view === 'sources' ? <div data-testid="add-project-sources">
        <input autoFocus aria-label="Search sources" placeholder="Search sources..." className="h-12 w-full border-b bg-transparent px-3 text-sm outline-none" value={sourceQuery} onChange={(event) => setSourceQuery(event.target.value)} onKeyDown={(event) => { if (event.key === 'Enter' && 'local folder'.includes(sourceQuery.toLowerCase())) { event.preventDefault(); setView('browse'); } }} />
        <div className="p-2">
        <div className="px-2 py-1.5 font-medium text-muted-foreground text-xs">Sources</div>
        {[
          { title: 'New project', description: 'Comes with a later update', enabled: false, icon: FolderGitIcon },
          { title: 'Local folder', description: 'Browse a folder on disk', enabled: true, icon: FolderPlusIcon },
          { title: 'Git URL', description: 'Comes with a later update', enabled: false, icon: LinkIcon },
          { title: 'GitHub repository', description: 'Comes with a later update', enabled: false, icon: FolderGitIcon },
        ].filter(({ title }) => title.toLowerCase().includes(sourceQuery.toLowerCase())).map(({ title, description, enabled, icon: Icon }) => <button key={title} type="button" disabled={!enabled} onClick={() => setView('browse')} className="flex w-full items-center gap-2 rounded-sm px-2 py-1.5 text-left text-sm enabled:hover:bg-accent disabled:opacity-50"><Icon className="size-4 text-icon-muted" /><span className="flex min-w-0 flex-col"><span>{title}</span><span className="text-xs text-muted-foreground">{description}</span></span></button>)}
        </div>
      </div> : <div>
        <div className="relative flex items-center border-b px-3">
          <button type="button" aria-label="Back" onClick={() => setView('sources')} className="mr-2">←</button>
          <input autoFocus aria-label="Folder path" className="h-12 min-w-0 flex-1 bg-transparent text-sm outline-none" value={query} onChange={(event) => { setQuery(event.target.value); setHighlight(-1); }} onKeyDown={(event) => {
            if (event.nativeEvent.isComposing || event.keyCode === 229) return;
            if (event.key === 'Tab' && !event.shiftKey) {
              event.preventDefault();
              const completion = highlight >= 0 && entries[highlight] ? { name: entries[highlight]!.name, isComplete: true } : getFilesystemBrowseTabCompletion(entries, path.filterQuery);
              if (completion?.isComplete) browseTo(completion.name); else if (completion) setQuery(`${path.directoryPath}${completion.name}`);
            } else if (event.key === 'ArrowDown') { event.preventDefault(); setHighlight((i) => Math.min(i + 1, entries.length - 1)); }
            else if (event.key === 'ArrowUp') { event.preventDefault(); setHighlight((i) => Math.max(i - 1, -1)); }
            else if (event.key === 'Enter') { event.preventDefault(); const entry = entries[highlight]; if (entry) browseTo(entry.name); else void submit(); }
          }} />
          <button type="button" disabled={busy || loading || absent || !query.trim()} onClick={() => void submit()} className="rounded border px-2 py-1 text-xs">Add project ↵</button>
        </div>
        <div className="max-h-80 overflow-y-auto p-2">
          {error && <p role="alert" className="px-2 py-2 text-sm text-muted-foreground">{error}</p>}
          {loading && <p role="status" className="px-2 py-2 text-sm text-muted-foreground">Loading folders...</p>}
          {!loading && absent && <p role="status" className="px-2 py-2 text-sm text-muted-foreground">This folder does not exist on this Mac. Create it first, then add it as a project.</p>}
          {(entries.length > 0 || path.canBrowseUp) && <div className="px-2 py-1.5 font-medium text-muted-foreground text-xs">Directories</div>}
          {path.canBrowseUp && <button type="button" className="block w-full rounded-sm px-2 py-1.5 text-left text-sm hover:bg-accent" onClick={() => { if (path.parentPath) setQuery(path.parentPath); setHighlight(-1); }}>↑ ..</button>}
          {entries.map((entry, i) => <button type="button" key={entry.fullPath} onMouseEnter={() => setHighlight(i)} onClick={() => browseTo(entry.name)} className={`flex w-full items-center gap-2 rounded-sm px-2 py-1.5 text-left text-sm ${highlight === i ? 'bg-accent' : ''}`}><FolderIcon className="size-4 text-icon-muted" />{entry.name}</button>)}
          {result?.truncated && <p className="px-2 py-1 text-xs text-muted-foreground">Some folders are not shown.</p>}
        </div>
      </div>}
    </CommandPaletteDialogFrame>
  </CommandDialog>;
}
