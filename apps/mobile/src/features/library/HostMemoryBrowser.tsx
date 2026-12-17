import type { EnvironmentId } from "@goat2/contracts";
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { Pressable, ScrollView, View } from "react-native";

import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import { useHardwareBack } from "../../lib/backHandler";
import { useAtomCommand } from "../../state/use-atom-command";
import {
  formatMemoryBytes,
  groupHostMemoryEntries,
  HostMemoryLocalError,
  loadHostMemorySnapshotCommand,
  readHostMemoryFileCommand,
  type HostMemoryFileDocument,
  type HostMemoryFileEntry,
  type HostMemoryStatusSnapshot,
} from "./hostMemoryClient";
import { prepareHostMemoryReadView, type HostMemoryFactMeta } from "./hostMemoryReader";

export interface HostMemoryBrowserProps {
  readonly environmentId: EnvironmentId;
  readonly machineLabel: string;
  readonly connected: boolean;
  /** When explicitly false, shows the unavailable card without sending any host memory frames. */
  readonly supported?: boolean;
  readonly searchQuery: string;
  readonly onBrowseFiles?: () => void;
  /** Bottom inset applied to the browser's own ScrollView (e.g. Library tab floating dock clearance). */
  readonly bottomClearance?: number;
  /** Optional footer rendered inside the scrollable body below host memory content (e.g. bot notes). */
  readonly footer?: ReactNode;
  /** True when the hosting Library pane is active and not holding inline search back focus. */
  readonly active?: boolean;
}

type BrowserState =
  | { readonly phase: "loading" }
  | { readonly phase: "error"; readonly message: string }
  | {
      readonly phase: "ready";
      readonly available: boolean;
      readonly status: HostMemoryStatusSnapshot | null;
      readonly files: ReadonlyArray<HostMemoryFileEntry>;
    };

type ReaderState =
  | { readonly phase: "idle" }
  | { readonly phase: "loading"; readonly path: string; readonly title: string | null }
  | {
      readonly phase: "error";
      readonly path: string;
      readonly title: string | null;
      readonly message: string;
    }
  | {
      readonly phase: "ready";
      readonly document: HostMemoryFileDocument;
      readonly title: string | null;
    };

function FactBadges({ meta }: { readonly meta: HostMemoryFactMeta }) {
  const gt = useSafeGT();
  const badges = [
    meta.observed !== null
      ? { key: "observed", text: meta.observed, label: gt("Observed {date}", { date: meta.observed }) }
      : null,
    meta.superseded !== null
      ? {
          key: "superseded",
          text: gt("Replaced {date}", { date: meta.superseded }),
          label: gt("Replaced {date}", { date: meta.superseded }),
        }
      : null,
    meta.source !== null
      ? { key: "source", text: meta.source, label: gt("Source: {source}", { source: meta.source }) }
      : null,
  ].filter((badge) => badge !== null);
  return (
    <View className="flex-row flex-wrap gap-1.5 pl-3.5">
      {badges.map((badge) => (
        <View
          key={badge.key}
          accessibilityLabel={badge.label}
          className="rounded-full border border-border bg-grouped-card px-2 py-0.5"
        >
          <Text tabular numberOfLines={1} className="text-[12px] text-foreground-muted">
            {badge.text}
          </Text>
        </View>
      ))}
    </View>
  );
}

function translateLocalMemoryError(error: HostMemoryLocalError, gt: SafeGTFn): string {
  switch (error.code) {
    case "not_connected":
      return gt("Machine is not connected.");
    case "load_failed":
      return gt("Could not load host memory.");
    case "read_unavailable":
      return gt("Reading host memory files is unavailable on this connection.");
    case "read_failed":
      return gt("Could not read memory file.");
    case "not_found":
      return gt("Memory file was not found.");
  }
}

function extractFailureMessage(
  cause: Cause.Cause<unknown>,
  fallback: string,
  gt: SafeGTFn,
): string {
  const err = Cause.squash(cause);
  if (err instanceof HostMemoryLocalError) return translateLocalMemoryError(err, gt);
  if (err instanceof Error && err.message.trim().length > 0) return err.message.trim();
  return fallback;
}

export function HostMemoryBrowser(props: HostMemoryBrowserProps) {
  return <MachineMemory key={props.environmentId} {...props} />;
}

function MachineMemory(props: HostMemoryBrowserProps) {
  const gt = useSafeGT();
  const loadErrorFallback = gt("Could not load memory files.");
  const openErrorFallback = gt("Could not open memory file.");
  const fallbackRef = useRef({ loadErrorFallback, openErrorFallback, gt });
  const loadSnapshot = useAtomCommand(loadHostMemorySnapshotCommand, { reportFailure: false });
  const readFile = useAtomCommand(readHostMemoryFileCommand, { reportFailure: false });
  const loadSnapshotRef = useRef(loadSnapshot);
  const readFileRef = useRef(readFile);
  useLayoutEffect(() => {
    fallbackRef.current = { loadErrorFallback, openErrorFallback, gt };
    loadSnapshotRef.current = loadSnapshot;
    readFileRef.current = readFile;
  });

  const [state, setState] = useState<BrowserState>({ phase: "loading" });
  const [activeFolder, setActiveFolder] = useState<string | null>(null);
  const [reader, setReader] = useState<ReaderState>({ phase: "idle" });
  const requestSeqRef = useRef(0);
  const readSeqRef = useRef(0);

  const load = useCallback(async () => {
    if (!props.connected || props.supported === false) return;
    const seq = ++requestSeqRef.current;
    setState({ phase: "loading" });
    const result = await loadSnapshotRef.current({
      environmentId: props.environmentId,
      input: { includeConflicts: true },
    });
    if (requestSeqRef.current !== seq) return;
    if (AsyncResult.isSuccess(result)) {
      setState({
        phase: "ready",
        available: result.value.available,
        status: result.value.status,
        files: result.value.files,
      });
      return result.value.available ? result.value.files : [];
    } else if (AsyncResult.isFailure(result)) {
      setState({
        phase: "error",
        message: extractFailureMessage(
          result.cause,
          fallbackRef.current.loadErrorFallback,
          fallbackRef.current.gt,
        ),
      });
    }
  }, [props.connected, props.environmentId, props.supported]);

  const openFile = useCallback(
    async (path: string, title: string | null) => {
      const seq = ++readSeqRef.current;
      setReader({ phase: "loading", path, title });
      const result = await readFileRef.current({
        environmentId: props.environmentId,
        input: { path },
      });
      if (readSeqRef.current !== seq) return;
      if (AsyncResult.isSuccess(result)) {
        setReader({ phase: "ready", document: result.value, title });
      } else if (AsyncResult.isFailure(result)) {
        setReader({
          phase: "error",
          path,
          title,
          message: extractFailureMessage(
            result.cause,
            fallbackRef.current.openErrorFallback,
            fallbackRef.current.gt,
          ),
        });
      }
    },
    [props.environmentId],
  );

  // Retain navigation only. The refreshed listing must still authorize the file before a new read.
  const pathToResume = useRef<string | null>(null);
  useLayoutEffect(() => {
    pathToResume.current = reader.phase === "idle" ? null :
      reader.phase === "ready" ? reader.document.path : reader.path;
  }, [reader]);
  useEffect(() => {
    const resume = pathToResume.current;
    if (!props.connected || props.supported === false) {
      setReader(resume === null ? { phase: "idle" } : { phase: "loading", path: resume, title: null });
      setState({ phase: "ready", available: false, status: null, files: [] });
      return;
    }
    let active = true;
    void load().then((files) => {
      if (!active || !resume || resume !== pathToResume.current) return;
      if (files?.some((file) => file.path === resume)) void openFile(resume, null);
      else setReader({ phase: "idle" });
    });
    return () => {
      active = false;
      requestSeqRef.current++;
      readSeqRef.current++;
    };
  }, [props.connected, props.supported, load, openFile]);

  const closeReader = useCallback(() => {
    readSeqRef.current++;
    pathToResume.current = null;
    setReader({ phase: "idle" });
  }, []);

  const canGoBackToFolderList = activeFolder !== null && props.searchQuery.trim().length === 0;
  useHardwareBack(
    props.active !== false && (reader.phase !== "idle" || canGoBackToFolderList),
    () => {
      if (reader.phase !== "idle") {
        closeReader();
        return true;
      }
      if (canGoBackToFolderList) {
        setActiveFolder(null);
        return true;
      }
      return false;
    },
  );

  const scrollPaddingStyle = {
    paddingHorizontal: 16,
    paddingTop: 4,
    paddingBottom: props.bottomClearance ?? 16,
    gap: 16,
  } as const;

  const rows = useMemo(
    () =>
      state.phase === "ready"
        ? groupHostMemoryEntries(state.files, activeFolder, props.searchQuery)
        : [],
    [state, activeFolder, props.searchQuery],
  );

  if (!props.connected) {
    return (
      <ScrollView
        className="flex-1"
        contentContainerStyle={scrollPaddingStyle}
        showsVerticalScrollIndicator={false}
      >
        <View className="gap-2 rounded-[20px] border border-border bg-card p-5">
          <Text className="font-goat-semibold text-[15px] text-foreground">
            {gt("Connect to {machine} to browse memory", { machine: props.machineLabel })}
          </Text>
          <Text className="text-sm text-foreground-muted">
            {gt("Memory files in ~/.goat2/memory become available once this machine reconnects.")}
          </Text>
        </View>
        {props.footer}
      </ScrollView>
    );
  }

  if (props.supported === false || (state.phase === "ready" && !state.available)) {
    return (
      <ScrollView
        className="flex-1"
        contentContainerStyle={scrollPaddingStyle}
        showsVerticalScrollIndicator={false}
      >
        <View
          testID="host-memory-unavailable"
          className="gap-3 rounded-[20px] border border-border bg-card p-5"
        >
          <Text className="font-goat-semibold text-[15px] text-foreground">
            {gt("Memory is managed on {machine}", { machine: props.machineLabel })}
          </Text>
          <Text className="text-sm text-foreground-muted">
            {gt("Remote memory browsing is not enabled on this host. Switch to Files to inspect workspace folders.")}
          </Text>
          <View className="flex-row gap-2">
            {props.onBrowseFiles ? (
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={gt("Browse files")}
                onPress={props.onBrowseFiles}
                className="min-h-[44px] items-center justify-center rounded-full border border-border bg-grouped-card px-4 py-2 active:opacity-80"
              >
                <Text className="font-goat-medium text-sm text-foreground">
                  {gt("Browse files")}
                </Text>
              </Pressable>
            ) : null}
            {props.supported !== false ? (
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={gt("Retry loading memory")}
                onPress={() => void load()}
                className="min-h-[44px] items-center justify-center rounded-full border border-border bg-grouped-card px-4 py-2 active:opacity-80"
              >
                <Text className="font-goat-medium text-sm text-foreground">{gt("Retry")}</Text>
              </Pressable>
            ) : null}
          </View>
        </View>
        {props.footer}
      </ScrollView>
    );
  }

  if (state.phase === "loading") {
    return (
      <ScrollView
        className="flex-1"
        contentContainerStyle={scrollPaddingStyle}
        showsVerticalScrollIndicator={false}
      >
        <View
          testID="host-memory-loading"
          className="flex-row items-center gap-3 rounded-[20px] border border-border bg-card p-5"
        >
          <AppActivityIndicator size="small" />
          <Text className="text-sm text-foreground-muted">{gt("Loading host memory...")}</Text>
        </View>
        {props.footer}
      </ScrollView>
    );
  }

  if (state.phase === "error") {
    return (
      <ScrollView
        className="flex-1"
        contentContainerStyle={scrollPaddingStyle}
        showsVerticalScrollIndicator={false}
      >
        <View
          testID="host-memory-error"
          className="gap-3 rounded-[20px] border border-border bg-card p-5"
        >
          <Text className="font-goat-semibold text-[15px] text-foreground">
            {gt("Could not load memory")}
          </Text>
          <Text className="text-sm text-foreground-muted">{state.message}</Text>
          <View className="flex-row gap-2">
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={gt("Retry loading memory")}
              onPress={() => void load()}
              className="min-h-[44px] items-center justify-center rounded-full bg-primary px-4 py-2 active:opacity-80"
            >
              <Text className="font-goat-semibold text-sm text-primary-foreground">
                {gt("Retry")}
              </Text>
            </Pressable>
            {props.onBrowseFiles ? (
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={gt("Browse files")}
                onPress={props.onBrowseFiles}
                className="min-h-[44px] items-center justify-center rounded-full border border-border bg-grouped-card px-4 py-2 active:opacity-80"
              >
                <Text className="font-goat-medium text-sm text-foreground">
                  {gt("Browse files")}
                </Text>
              </Pressable>
            ) : null}
          </View>
        </View>
        {props.footer}
      </ScrollView>
    );
  }

  if (reader.phase !== "idle") {
    const readerPath = reader.phase === "ready" ? reader.document.path : reader.path;
    const readView =
      reader.phase === "ready" ? prepareHostMemoryReadView(reader.document.content) : null;
    const readerTitle = reader.title ?? readView?.title ?? null;
    return (
      <View testID="host-memory-reader" className="flex-1">
        <View
          testID="host-memory-reader-pinned-header"
          className="flex-row items-center justify-between gap-2 border-y border-border bg-screen px-4 py-1"
        >
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={gt("Back to memory list")}
            hitSlop={8}
            onPress={closeReader}
            className="min-h-[44px] min-w-[44px] flex-row items-center gap-1.5 pr-2 active:opacity-75"
          >
            <SymbolView name="chevron.left" size={16} tintColorClassName="accent-icon" />
            <Text className="font-goat-medium text-sm text-foreground">{gt("Memory")}</Text>
          </Pressable>
          {readerTitle === null ? (
            <Text numberOfLines={1} className="min-w-0 flex-1 text-right text-xs text-foreground-muted">
              {readerPath}
            </Text>
          ) : null}
        </View>
        <ScrollView
          testID="host-memory-reader-scroll"
          className="flex-1"
          contentContainerStyle={{
            paddingHorizontal: 16,
            paddingTop: 12,
            paddingBottom: props.bottomClearance ?? 16,
            gap: 16,
          }}
          showsVerticalScrollIndicator={false}
        >
          <View className="gap-3 rounded-[20px] border border-border bg-card p-4">
            {readerTitle !== null ? (
              <View testID="host-memory-reader-title" className="gap-0.5">
                <Text className="font-goat-semibold text-[17px] leading-[22px] text-foreground">
                  {readerTitle}
                </Text>
                <Text numberOfLines={1} className="text-xs text-foreground-muted">
                  {readerPath}
                </Text>
              </View>
            ) : null}
            {reader.phase === "loading" ? (
              <View className="flex-row items-center gap-2 py-6">
                <AppActivityIndicator size="small" />
                <Text className="text-sm text-foreground-muted">{gt("Opening file...")}</Text>
              </View>
            ) : reader.phase === "error" ? (
              <View className="gap-3 py-2">
                <Text className="text-sm text-foreground-muted">{reader.message}</Text>
                <Pressable
                  accessibilityRole="button"
                  accessibilityLabel={gt("Retry opening memory file")}
                  onPress={() => void openFile(reader.path, reader.title)}
                  className="min-h-[44px] self-start items-center justify-center rounded-full bg-primary px-4 py-2 active:opacity-80"
                >
                  <Text className="font-goat-semibold text-sm text-primary-foreground">
                    {gt("Retry")}
                  </Text>
                </Pressable>
              </View>
            ) : (
              <View className="gap-2">
                <Text className="text-xs text-foreground-muted">
                  {formatMemoryBytes(reader.document.bytes)}
                </Text>
                {readView === null || readView.lines.length === 0 ? (
                  <Text className="text-sm leading-[20px] text-foreground-muted">
                    {gt("This memory file is empty.")}
                  </Text>
                ) : (
                  <View testID="host-memory-reader-body" className="gap-1">
                    {readView.lines.map((line) =>
                      line.kind === "heading" ? (
                        <Text key={line.key} selectable className="mt-1.5 font-goat-semibold text-[15px] text-foreground">
                          {line.text}
                        </Text>
                      ) : (
                        <View key={line.key} className="gap-1">
                          <Text
                            selectable
                            className={
                              line.kind === "code"
                                ? "font-mono text-xs leading-[18px] text-foreground"
                                : "text-sm leading-[20px] text-foreground"
                            }
                          >
                            {line.text}
                          </Text>
                          {line.meta !== null ? <FactBadges meta={line.meta} /> : null}
                        </View>
                      ),
                    )}
                  </View>
                )}
              </View>
            )}
          </View>
        </ScrollView>
      </View>
    );
  }

  const totalFiles = state.status?.fileCount ?? state.files.length;
  const conflictCount = state.status?.conflictCount ?? 0;

  return (
    <View testID="host-memory-browser" className="flex-1">
      {canGoBackToFolderList ? (
        <View
          testID="host-memory-folder-pinned-header"
          className="flex-row items-center border-y border-border bg-screen px-4 py-1"
        >
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={gt("Back to all memory folders")}
            hitSlop={8}
            onPress={() => setActiveFolder(null)}
            className="min-h-[44px] min-w-[44px] flex-row items-center gap-1.5 pr-2 active:opacity-75"
          >
            <SymbolView name="chevron.left" size={16} tintColorClassName="accent-icon" />
            <Text numberOfLines={1} className="font-goat-medium text-sm text-foreground">
              {gt("All memory")} · {activeFolder}
            </Text>
          </Pressable>
        </View>
      ) : null}

      <ScrollView
        testID="host-memory-browser-scroll"
        className="flex-1"
        contentContainerStyle={{
          paddingHorizontal: 16,
          paddingTop: canGoBackToFolderList ? 12 : 4,
          paddingBottom: props.bottomClearance ?? 16,
          gap: 12,
        }}
        showsVerticalScrollIndicator={false}
      >
        {/* Status bar */}
        <View className="flex-row items-center justify-between gap-2 rounded-2xl border border-border bg-grouped-card px-3.5 py-1.5">
          <View className="min-w-0 flex-1 flex-row flex-wrap items-center gap-2">
            <Text tabular className="text-xs font-goat-medium text-foreground">
              {totalFiles === 1
                ? gt("1 memory file")
                : gt("{count} memory files", { count: totalFiles })}
            </Text>
            {state.status?.syncEnabled ? (
              <Text className="text-xs text-foreground-muted">{gt("Sync on")}</Text>
            ) : null}
            {conflictCount > 0 ? (
              <Text className="text-xs font-goat-medium text-warning-foreground">
                {conflictCount === 1
                  ? gt("1 conflict")
                  : gt("{count} conflicts", { count: conflictCount })}
              </Text>
            ) : null}
          </View>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={gt("Refresh memory")}
            onPress={() => void load()}
            hitSlop={8}
            className="min-h-[44px] min-w-[44px] items-center justify-center active:opacity-75"
          >
            <SymbolView name="arrow.clockwise" size={14} tintColorClassName="accent-icon-muted" />
          </Pressable>
        </View>

        {rows.length > 0 ? (
          <View>
            {rows.map((row) =>
              row.kind === "folder" ? (
                <Pressable
                  key={`folder:${row.name}`}
                  accessibilityRole="button"
                  accessibilityLabel={row.name}
                  onPress={() => setActiveFolder(row.name)}
                  className="min-h-[54px] flex-row items-center gap-3.5 border-b border-border py-2.5 active:bg-row-hover"
                >
                  <SymbolView name="folder.fill" size={18} tintColorClassName="accent-icon" />
                  <View className="min-w-0 flex-1">
                    <Text numberOfLines={1} className="font-goat-medium text-[16px] text-foreground">
                      {row.name}
                    </Text>
                    <Text tabular numberOfLines={1} className="text-[12px] text-foreground-muted">
                      {row.fileCount === 1
                        ? gt("1 file")
                        : gt("{count} files", { count: row.fileCount })}
                    </Text>
                  </View>
                  <SymbolView
                    name="chevron.right"
                    size={12}
                    tintColorClassName="accent-icon-muted"
                  />
                </Pressable>
              ) : (
                <Pressable
                  key={`file:${row.entry.path}`}
                  accessibilityRole="button"
                  accessibilityLabel={row.secondaryLabel === null ? row.entry.path : `${row.displayName}, ${row.entry.path}`}
                  onPress={() => void openFile(row.entry.path, row.secondaryLabel === null ? null : row.displayName)}
                  className="min-h-[54px] flex-row items-center gap-3.5 border-b border-border py-2.5 active:bg-row-hover"
                >
                  <SymbolView name="doc.text" size={18} tintColorClassName="accent-icon" />
                  <View className="min-w-0 flex-1">
                    <Text numberOfLines={1} className="font-goat-medium text-[16px] text-foreground">
                      {row.displayName}
                    </Text>
                    {row.secondaryLabel !== null ? (
                      <Text numberOfLines={1} className="text-[12px] text-foreground-muted">
                        {row.secondaryLabel}
                      </Text>
                    ) : null}
                    <Text tabular numberOfLines={1} className="text-[12px] text-foreground-muted">
                      {formatMemoryBytes(row.entry.bytes)}
                      {row.entry.hasConflict ? ` · ${gt("Conflict")}` : ""}
                    </Text>
                  </View>
                  <SymbolView
                    name="chevron.right"
                    size={12}
                    tintColorClassName="accent-icon-muted"
                  />
                </Pressable>
              ),
            )}
          </View>
        ) : props.searchQuery.trim().length > 0 ? (
          <View className="rounded-[20px] border border-border bg-card p-5">
            <Text className="font-goat-semibold text-[15px] text-foreground">
              {gt("No matching memory files")}
            </Text>
            <Text className="mt-1 text-sm text-foreground-muted">
              {gt("No memory entries match \"{query}\".", { query: props.searchQuery.trim() })}
            </Text>
          </View>
        ) : (
          <View
            testID="host-memory-empty"
            className="gap-3 rounded-[20px] border border-border bg-card p-5"
          >
            <Text className="font-goat-semibold text-[15px] text-foreground">
              {gt("No memory files yet")}
            </Text>
            <Text className="text-sm text-foreground-muted">
              {gt("Memories saved on {machine} in ~/.goat2/memory will appear here.", {
                machine: props.machineLabel,
              })}
            </Text>
            <View className="flex-row gap-2">
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={gt("Refresh memory")}
                onPress={() => void load()}
                className="min-h-[44px] items-center justify-center rounded-full border border-border bg-grouped-card px-4 py-2 active:opacity-80"
              >
                <Text className="font-goat-medium text-sm text-foreground">{gt("Refresh")}</Text>
              </Pressable>
              {props.onBrowseFiles ? (
                <Pressable
                  accessibilityRole="button"
                  accessibilityLabel={gt("Browse files")}
                  onPress={props.onBrowseFiles}
                  className="min-h-[44px] items-center justify-center rounded-full border border-border bg-grouped-card px-4 py-2 active:opacity-80"
                >
                  <Text className="font-goat-medium text-sm text-foreground">
                    {gt("Browse files")}
                  </Text>
                </Pressable>
              ) : null}
            </View>
          </View>
        )}
        {props.footer}
      </ScrollView>
    </View>
  );
}
