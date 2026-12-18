import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import type { EnvironmentId } from "@goat2/contracts";
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import { lazy, Suspense, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { Pressable, ScrollView, Share, View } from "react-native";
import * as Clipboard from "expo-clipboard";
import * as Crypto from "expo-crypto";
import { File, Paths } from "expo-file-system";

import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text, AppTextInput as TextInput } from "../../components/ui/AppText";
import { Sheet } from "../../components/ui/Sheet";
import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import { loadSharing } from "../../native/lazyNativeModules";
import { NativeHeaderTopInset } from "../../native/NativeHeaderTopInset";
import { NativeScrollView } from "../../native/NativeScrollViewMarker";
import { queryDenied, queryFailureMatches } from "../../persistence/queryDenied";
import { useArtifactCache } from "./useArtifactCache";
import { useAtomCommand } from "../../state/use-atom-command";
import { GoatBotMarkdown } from "../goat-bot/GoatBotMarkdown";
import type { ArtifactCache } from "./artifactsCache";
import { setArtifactNotice } from "./artifactNoticeStore";
import {
  artifactsErrorMessage,
  getArtifactCommand,
  deleteArtifactCommand,
  isPinLimitError,
  listArtifactsCommand,
  readArtifactTextCommand,
  renameArtifactCommand,
  restoreArtifactCommand,
  setArtifactStarredCommand,
  setArtifactPinnedCommand,
  type ArtifactDetail,
  type ArtifactRecord,
} from "./artifactsClient";
import {
  ARTIFACT_MAX_PINNED_VERSIONS,
  artifactSource,
  artifactSymbol,
  artifactLanguage,
  artifactLineNumbers,
  groupArtifacts,
  hasPinnedVersion,
  pinToggle,
  sandboxDocument,
  selectVersion,
  viewerFor,
  type ArtifactSource,
} from "./artifactsModel";

// The sandboxed renderer is the mobile Visualize web view (about:blank, LIVE_VISUAL_CSP: no network, inline
// only, every navigation away refused). Artifacts render from their text; the host render URL and the
// window.goat.storage bridge are not used on a phone (the Pen media proxy does not carry the frame CSP).
const LazyLiveVisualWebView = lazy(() =>
  import("../threads/LiveVisualWebView").then((module) => ({ default: module.LiveVisualWebView })),
);
const LazyNativeChartCard = lazy(() =>
  import("../threads/NativeChartCard").then((module) => ({ default: module.NativeChartCard })),
);

export interface ArtifactsBrowserProps {
  readonly environmentId: EnvironmentId;
  readonly machineLabel: string;
  readonly connected: boolean;
  /** The machine is connecting or reconnecting: with nothing cached to show, wait for it instead of an error. */
  readonly connecting?: boolean;
  readonly searchQuery: string;
  readonly onSelectThread: (thread: Pick<EnvironmentThreadShell, "environmentId" | "id">) => void;
  readonly onOpenArtifact?: (record: ArtifactRecord) => void;
  readonly onOpenActions?: (record: ArtifactRecord) => void;
  readonly initialArtifact?: ArtifactRecord;
  readonly initialActions?: boolean;
  readonly initialVersion?: number;
  readonly onBack?: () => void;
  /** Invoked when a live refresh or rename updates the displayed artifact record. */
  readonly onArtifactChange?: (record: ArtifactRecord) => void;
  /** True when the hosting route owns a native pinned header (AppBar); suppresses inline back chrome. */
  readonly useNativeHeader?: boolean;
  readonly refreshKey?: number;
}

type ListState =
  | { readonly phase: "loading" }
  | { readonly phase: "error"; readonly message: string }
  | { readonly phase: "ready"; readonly records: ReadonlyArray<ArtifactRecord>; readonly source: ArtifactSource };

type TextState =
  | { readonly phase: "loading" }
  | { readonly phase: "ready"; readonly text: string; readonly source: ArtifactSource }
  | { readonly phase: "unavailable"; readonly message: string | null };

interface ViewerState {
  readonly artifact: ArtifactRecord;
  readonly detail: ArtifactDetail | null;
  readonly detailSource: ArtifactSource;
  readonly version: number | null;
  readonly text: TextState;
  readonly pinMessage: string | null;
  readonly pinBusy: boolean;
}

function failureMessage(cause: Cause.Cause<unknown>): string | null {
  return artifactsErrorMessage(Cause.squash(cause));
}

async function saveArtifactFile(artifact: ArtifactRecord, text: string) {
  // Loaded on use: expo-sharing stays out of app start (startupModuleGraph.test.ts).
  const Sharing = await loadSharing();
  if (!(await Sharing.isAvailableAsync())) throw new Error("Sharing unavailable");
  const extension = ({ html: "html", markdown: "md", svg: "svg", mermaid: "mmd", chart_json: "json", code: "txt" } as Record<string, string>)[artifact.kind] ?? "txt";
  const name = artifact.title.replace(/[^\p{L}\p{N}._-]+/gu, "_").slice(0, 100) || "artifact";
  const file = new File(Paths.cache, Crypto.randomUUID() + "-" + name + "." + extension);
  if (file.exists) throw new Error("Temporary file already exists");
  try { file.write(text); await Sharing.shareAsync(file.uri); } finally { if (file.exists) file.delete(); }
}

function SourceBadge(props: { readonly source: ArtifactSource; readonly gt: SafeGTFn }) {
  const { source, gt } = props;
  const label =
    source.kind === "live"
      ? gt("Live")
      : source.kind === "cached"
        ? gt("Cached copy · {time}", { time: new Date(source.savedAtMs).toLocaleString() })
        : gt("Not available offline");
  return (
    <View
      testID={"artifact-source-" + source.kind}
      accessibilityLabel={label}
      className="flex-row items-center gap-1 self-start rounded-full border border-border bg-grouped-card px-2 py-0.5"
    >
      <SymbolView
        name={source.kind === "live" ? "wifi" : source.kind === "cached" ? "clock" : "wifi.slash"}
        size={11}
        tintColorClassName="accent-icon-muted"
      />
      <Text numberOfLines={1} className="text-[12px] text-foreground-muted">
        {label}
      </Text>
    </View>
  );
}

function kindLabel(kind: string, gt: SafeGTFn): string {
  switch (kind) {
    case "html": return gt("HTML");
    case "markdown": return gt("Markdown");
    case "svg": return gt("SVG");
    case "mermaid": return gt("Mermaid");
    case "chart_json": return gt("Chart");
    case "code": return gt("Code");
    default: return kind;
  }
}

function ArtifactSourceText(props: { text: string; kind: string; title: string; gt: SafeGTFn }) {
  const language = artifactLanguage(props.kind, props.title);
  return (
    <View className="gap-3">
      <View className="self-start rounded-full bg-grouped-card px-3 py-1">
        <Text className="text-xs text-foreground-muted">{language === props.kind ? kindLabel(props.kind, props.gt) : language}</Text>
      </View>
      <ScrollView horizontal>
        <View className="flex-row gap-4">
          <Text accessibilityElementsHidden importantForAccessibility="no-hide-descendants" className="font-mono text-xs leading-[18px] text-foreground-muted">{artifactLineNumbers(props.text)}</Text>
          <Text testID="artifact-source-text" selectable className="font-mono text-xs leading-[18px] text-foreground">{props.text}</Text>
        </View>
      </ScrollView>
    </View>
  );
}

function ArtifactRow(props: { readonly record: ArtifactRecord; readonly source: ArtifactSource; readonly onOpen: () => void; readonly onActions?: () => void; readonly gt: SafeGTFn }) {
  const { record, gt } = props;
  return (
    <View className="flex-row items-center rounded-2xl border border-border bg-card">
    <Pressable
      testID={"artifact-row-" + record.artifactId}
      accessibilityRole="button"
      accessibilityLabel={gt("Open {title}", { title: record.title })}
      onPress={props.onOpen}
      className="min-h-[48px] flex-1 flex-row items-center gap-3 px-3.5 py-2.5 active:opacity-80"
    >
      <View className="h-10 w-10 items-center justify-center rounded-xl bg-grouped-card"><SymbolView name={artifactSymbol(record.kind)} size={17} tintColorClassName="accent-icon" /></View>
      <View className="min-w-0 flex-1">
        <Text numberOfLines={1} className="font-goat-medium text-[15px] text-foreground">
          {record.title}
        </Text>
        <Text numberOfLines={1} className="text-xs text-foreground-muted">
          {gt("v{version} · {kind} · {source}", {
            version: record.latestVersion,
            kind: kindLabel(record.kind, gt),
            source: props.source.kind === "live" ? gt("Live") : props.source.kind === "cached" ? gt("Cached copy") : gt("Not available offline"),
          })}
        </Text>
      </View>
      {record.starred ? <View testID={"artifact-starred-" + record.artifactId}><SymbolView name="star.fill" size={14} tintColorClassName="accent-icon-muted" /></View> : null}
      <SymbolView name="chevron.right" size={13} tintColorClassName="accent-icon-muted" />
    </Pressable>
    {props.onActions ? <Pressable testID={"artifact-row-actions-" + record.artifactId} accessibilityRole="button" accessibilityLabel={gt("More options")} onPress={props.onActions} className="min-h-[48px] justify-center px-3"><SymbolView name="ellipsis" size={17} tintColorClassName="accent-icon-muted" /></Pressable> : null}
    </View>
  );
}

function denied(cause: Cause.Cause<unknown>): boolean {
  return queryDenied(Cause.squash(cause));
}

export function ArtifactsBrowser(props: ArtifactsBrowserProps) {
  const cache = useArtifactCache(props.environmentId);
  const gt = useSafeGT();
  if (cache === "denied") {
    const notice = <Text className="text-foreground-muted">{gt("Could not load artifacts")}</Text>;
    return props.useNativeHeader ? (
      <NativeHeaderTopInset className="flex-1">
        <View className="p-4">{notice}</View>
      </NativeHeaderTopInset>
    ) : (
      notice
    );
  }
  if (cache === null) {
    return props.useNativeHeader ? (
      <NativeHeaderTopInset className="flex-1 items-center justify-center">
        <AppActivityIndicator />
      </NativeHeaderTopInset>
    ) : (
      <AppActivityIndicator />
    );
  }
  return <ScopedArtifacts key={props.environmentId} {...props} cache={cache} />;
}

function ScopedArtifacts(props: ArtifactsBrowserProps & { cache: ArtifactCache }) {
  const gt = useSafeGT();
  const listArtifacts = useAtomCommand(listArtifactsCommand, { reportFailure: false });
  const getArtifact = useAtomCommand(getArtifactCommand, { reportFailure: false });
  const readText = useAtomCommand(readArtifactTextCommand, { reportFailure: false });
  const setPinned = useAtomCommand(setArtifactPinnedCommand, { reportFailure: false });
  const rename = useAtomCommand(renameArtifactCommand, { reportFailure: false });
  const setStarred = useAtomCommand(setArtifactStarredCommand, { reportFailure: false });
  const remove = useAtomCommand(deleteArtifactCommand, { reportFailure: false });
  const restore = useAtomCommand(restoreArtifactCommand, { reportFailure: false });
  const commandsRef = useRef({ listArtifacts, getArtifact, readText, setPinned, rename, setStarred, remove, restore, onArtifactChange: props.onArtifactChange });
  useLayoutEffect(() => {
    commandsRef.current = { listArtifacts, getArtifact, readText, setPinned, rename, setStarred, remove, restore, onArtifactChange: props.onArtifactChange };
  });

  const cache = props.cache;
  const [list, setList] = useState<ListState>(() => {
    const saved = props.initialArtifact ? null : cache.readList();
    return saved ? { phase: "ready", records: saved.value, source: artifactSource(false, false, saved) }
      : { phase: "loading" };
  });
  const [viewer, setViewer] = useState<ViewerState | null>(null);
  const [kind, setKind] = useState("all");
  const [sheet, setSheet] = useState<"more" | "versions" | "share" | null>(props.initialActions ? "more" : null);
  const [showSource, setShowSource] = useState(false);
  const [renameOpen, setRenameOpen] = useState(false);
  const [renameValue, setRenameValue] = useState("");
  const [renameError, setRenameError] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [actionBusy, setActionBusy] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  // Artifacts known to have a pinned version: from the cache when the list loads, then from every
  // version list read or pin change, so the Pinned group follows a pin made here.
  const [pinnedIds, setPinnedIds] = useState<ReadonlySet<string>>(() => new Set());
  const listSeq = useRef(0);
  const readSeq = useRef(0);
  const selectedVersion = useRef<{ id: string; number: number } | null>(null);
  // Bumped by every open and Back: an answer for an artifact no longer on screen is dropped.
  const openSeq = useRef(0);

  useEffect(() => () => { openSeq.current++; readSeq.current++; listSeq.current++; }, []);

  const stopOnDenial = useCallback((result: AsyncResult.AsyncResult<unknown, unknown>) => {
    if (cache.current?.() === false) return true;
    if (!AsyncResult.isFailure(result) || !denied(result.cause)) return false;
    openSeq.current++;
    readSeq.current++;
    listSeq.current++;
    setViewer(null);
    setSheet(null);
    setList({ phase: "error", message: "" });
    cache.clear();
    return true;
  }, [cache]);

  const stopOnMissing = useCallback((result: AsyncResult.AsyncResult<unknown, unknown>, id: string) => {
    if (!AsyncResult.isFailure(result) || !queryFailureMatches(Cause.squash(result.cause),
      ["not_found", "artifact_not_found", "not-found", "version_not_found"])) return false;
    openSeq.current++;
    readSeq.current++;
    listSeq.current++;
    cache.remove(id);
    setViewer(null);
    setSheet(null);
    setList((previous) => previous.phase === "ready"
      ? { ...previous, records: previous.records.filter((item) => item.artifactId !== id) }
      : { phase: "error", message: "" });
    return true;
  }, [cache]);

  const notePinned = useCallback((detail: ArtifactDetail) => {
    setPinnedIds((prev) => {
      const next = new Set(prev);
      if (hasPinnedVersion(detail)) next.add(detail.artifact.artifactId);
      else next.delete(detail.artifact.artifactId);
      return next;
    });
  }, []);

  const loadList = useCallback(async () => {
    const seq = ++listSeq.current;
    const cached = cache.readList();
    if (!props.connected) {
      setList(
        cached === null
          ? { phase: "error", message: "" }
          : { phase: "ready", records: cached.value, source: artifactSource(false, false, cached) },
      );
      if (cached !== null) setPinnedIds(cache.pinnedIds(cached.value));
      return;
    }
    if (cached !== null) {
      setList({ phase: "ready", records: cached.value, source: artifactSource(false, false, cached) });
      setPinnedIds(cache.pinnedIds(cached.value));
    } else setList({ phase: "loading" });
    const result = await commandsRef.current.listArtifacts({ environmentId: props.environmentId, input: {} });
    if (listSeq.current !== seq || cache.current?.() === false) return;
    if (stopOnDenial(result)) return;
    if (AsyncResult.isSuccess(result)) {
      const { records, complete } = result.value;
      cache.writeList(records, Date.now(), { complete });
      setPinnedIds(cache.pinnedIds(records));
      setList({ phase: "ready", records, source: { kind: "live" } });
    } else if (AsyncResult.isFailure(result)) {
      setList(
        cached === null
          ? { phase: "error", message: failureMessage(result.cause) ?? "" }
          : { phase: "ready", records: cached.value, source: artifactSource(false, false, cached) },
      );
      if (cached !== null) setPinnedIds(cache.pinnedIds(cached.value));
    }
  }, [cache, props.connected, props.environmentId, stopOnDenial]);

  useEffect(() => {
    openSeq.current++;
    readSeq.current++;
    if (props.initialArtifact === undefined) void loadList();
  }, [loadList, props.initialArtifact, props.refreshKey]);

  const showVersion = useCallback(
    async (artifact: ArtifactRecord, detail: ArtifactDetail | null, wanted: number | null) => {
      const seq = ++readSeq.current;
      if (wanted !== null) selectedVersion.current = { id: artifact.artifactId, number: wanted };
      const version = detail === null ? null : selectVersion(detail.versions, wanted);
      const mine = (prev: ViewerState | null) => prev !== null && prev.artifact.artifactId === artifact.artifactId;
      setViewer((prev) =>
        mine(prev) && prev !== null
          ? { ...prev, detail, version: version?.version ?? null,
              text: prev.version === version?.version && prev.text.phase === "ready"
                ? prev.text : { phase: "loading" } }
          : prev,
      );
      if (version !== null) await cache.warmText?.(artifact.artifactId, version.versionId, version.contentSha256);
      if (seq !== readSeq.current || cache.current?.() === false) return;
      const cached = version === null ? null : cache.readText(artifact.artifactId, version.versionId, version.contentSha256);
      if (cached !== null) setViewer((prev) => mine(prev) && prev !== null
        ? { ...prev, text: { phase: "ready", text: cached.value, source: artifactSource(false, false, cached) } }
        : prev);
      let next: TextState = { phase: "unavailable", message: null };
      if (props.connected && version !== null) {
        const result = await commandsRef.current.readText({
          environmentId: props.environmentId,
          input: { artifactId: artifact.artifactId, version: version.version },
        });
        if (seq !== readSeq.current || cache.current?.() === false) return;
        if (stopOnDenial(result) || stopOnMissing(result, artifact.artifactId)) return;
        if (AsyncResult.isSuccess(result)) {
          cache.writeText(artifact.artifactId, version.versionId, version.contentSha256, result.value.text, Date.now());
          next = { phase: "ready", text: result.value.text, source: { kind: "live" } };
        } else if (AsyncResult.isFailure(result)) {
          next =
            cached === null
              ? { phase: "unavailable", message: failureMessage(result.cause) }
              : { phase: "ready", text: cached.value, source: artifactSource(false, false, cached) };
        }
      } else if (cached !== null) {
        next = { phase: "ready", text: cached.value, source: artifactSource(false, false, cached) };
      }
      if (readSeq.current !== seq) return;
      setViewer((prev) => (mine(prev) && prev !== null ? { ...prev, text: next } : prev));
    },
    [cache, props.connected, props.environmentId, stopOnDenial, stopOnMissing],
  );

  const openArtifact = useCallback(
    async (artifact: ArtifactRecord) => {
      const seq = ++openSeq.current;
      const cached = cache.readDetail(artifact.artifactId);
      const wanted = selectedVersion.current?.id === artifact.artifactId
        ? selectedVersion.current.number : props.initialArtifact === undefined ? null : (props.initialVersion ?? null);
      const version = cached ? selectVersion(cached.value.versions, wanted) : null;
      const reading = ++readSeq.current;
      if (version) await cache.warmText?.(artifact.artifactId, version.versionId, version.contentSha256);
      if (openSeq.current !== seq || cache.current?.() === false) return;
      const text = version && cache.readText(artifact.artifactId, version.versionId, version.contentSha256);
      setViewer({
        artifact: cached?.value.artifact ?? artifact,
        detail: cached?.value ?? null,
        detailSource: artifactSource(false, false, cached),
        version: version?.version ?? null,
        text: text ? { phase: "ready", text: text.value, source: artifactSource(false, false, text) } : { phase: "loading" },
        pinMessage: null,
        pinBusy: false,
      });
      let detail = cached?.value ?? null;
      if (props.connected) {
        const result = await commandsRef.current.getArtifact({
          environmentId: props.environmentId,
          input: { artifactId: artifact.artifactId },
        });
        if (openSeq.current !== seq || cache.current?.() === false) return;
        if (stopOnDenial(result) || stopOnMissing(result, artifact.artifactId)) return;
        if (AsyncResult.isSuccess(result)) {
          detail = result.value;
          cache.writeDetail(result.value, Date.now());
          notePinned(result.value);
          commandsRef.current.onArtifactChange?.(result.value.artifact);
          setViewer((prev) => (prev === null ? prev : { ...prev, artifact: result.value.artifact, detail: result.value, detailSource: { kind: "live" } }));
        }
      }
      if (reading === readSeq.current) await showVersion(artifact, detail, wanted);
    },
    [cache, notePinned, props.connected, props.environmentId, props.initialArtifact, props.initialVersion, showVersion, stopOnDenial, stopOnMissing],
  );

  const togglePin = useCallback(
    async (state: ViewerState, version: number, pinned: boolean) => {
      setViewer((prev) => (prev === null ? prev : { ...prev, pinBusy: true, pinMessage: null }));
      const seq = openSeq.current;
      const result = await commandsRef.current.setPinned({
        environmentId: props.environmentId,
        input: { artifactId: state.artifact.artifactId, version, pinned },
      });
      if (stopOnDenial(result)) return;
      const id = state.artifact.artifactId;
      if (AsyncResult.isSuccess(result)) {
        // The pin happened on the machine whatever is on screen now: keep the cache and groups true.
        cache.writeDetail(result.value, Date.now());
        notePinned(result.value);
        const updated = result.value.artifact;
        const cachedList = cache.readList();
        if (cachedList !== null) {
          cache.writeList(cachedList.value.map((record) => record.artifactId === id ? updated : record), Date.now());
        }
        setList((previous) => previous.phase === "ready"
          ? { ...previous, records: previous.records.map((record) => record.artifactId === id ? updated : record) }
          : previous);
        setViewer((prev) =>
          prev === null || prev.artifact.artifactId !== id || openSeq.current !== seq
            ? prev
            : { ...prev, detail: result.value, detailSource: { kind: "live" }, pinBusy: false },
        );
      } else if (AsyncResult.isFailure(result)) {
        const error = Cause.squash(result.cause);
        const message = isPinLimitError(error)
          ? gt("This artifact already has {max} pinned versions. Unpin one first.", { max: ARTIFACT_MAX_PINNED_VERSIONS })
          : (artifactsErrorMessage(error) ?? gt("Could not change the pin."));
        setViewer((prev) =>
          prev === null || prev.artifact.artifactId !== id || openSeq.current !== seq
            ? prev
            : { ...prev, pinBusy: false, pinMessage: message },
        );
      }
    },
    [cache, gt, notePinned, props.environmentId, stopOnDenial],
  );

  useEffect(() => {
    if (props.initialArtifact !== undefined) void openArtifact(props.initialArtifact);
  }, [openArtifact, props.initialArtifact]);

  const updateRecord = useCallback((record: ArtifactRecord) => {
    const cached = cache.readList();
    if (cached !== null) cache.writeList(cached.value.map((item) => item.artifactId === record.artifactId ? record : item), Date.now());
    setList((previous) => previous.phase === "ready" ? { ...previous, records: previous.records.map((item) => item.artifactId === record.artifactId ? record : item) } : previous);
    setViewer((previous) => previous?.artifact.artifactId === record.artifactId ? { ...previous, artifact: record } : previous);
    commandsRef.current.onArtifactChange?.(record);
  }, [cache]);

  const performRename = async (state: ViewerState) => {
    const title = renameValue.trim();
    if (title.length === 0 || [...title].length > 200 || /[\x00-\x1f\x7f-\x9f]/u.test(title)) { setRenameError(true); return; }
    setActionBusy(true); setActionError(null);
    const result = await commandsRef.current.rename({ environmentId: props.environmentId, input: { artifactId: state.artifact.artifactId, title } });
    if (stopOnDenial(result)) return;
    setActionBusy(false);
    if (AsyncResult.isSuccess(result)) {
      cache.writeDetail(result.value, Date.now()); updateRecord(result.value.artifact);
      setViewer((prev) => prev?.artifact.artifactId === state.artifact.artifactId ? { ...prev, detail: result.value } : prev);
      setRenameOpen(false);
    } else if (AsyncResult.isFailure(result)) setActionError(failureMessage(result.cause) ?? gt("Could not rename artifact."));
  };

  const performStar = async (state: ViewerState) => {
    setActionBusy(true); setActionError(null);
    const result = await commandsRef.current.setStarred({ environmentId: props.environmentId, input: { artifactId: state.artifact.artifactId, starred: !state.artifact.starred } });
    if (stopOnDenial(result)) return;
    setActionBusy(false);
    if (AsyncResult.isSuccess(result)) { cache.writeDetail(result.value, Date.now()); updateRecord(result.value.artifact); }
    else if (AsyncResult.isFailure(result)) setActionError(failureMessage(result.cause) ?? gt("Could not change the star."));
  };

  const performDelete = async (state: ViewerState) => {
    setActionBusy(true); setActionError(null);
    const seq = openSeq.current;
    const result = await commandsRef.current.remove({ environmentId: props.environmentId, input: { artifactId: state.artifact.artifactId, expectedVersion: state.artifact.latestVersion } });
    if (stopOnDenial(result)) return;
    if (AsyncResult.isSuccess(result)) {
      readSeq.current++;
      cache.remove(state.artifact.artifactId);
      setArtifactNotice(gt("Artifact deleted"));
      if (seq !== openSeq.current) return;
      setActionBusy(false);
      setList((prev) => prev.phase === "ready" ? { ...prev, records: prev.records.filter((item) => item.artifactId !== state.artifact.artifactId) } : prev);
      setSheet(null); setConfirmDelete(false); setViewer(null); props.onBack?.();
    } else if (seq === openSeq.current && AsyncResult.isFailure(result)) {
      setActionBusy(false); setActionError(failureMessage(result.cause) ?? gt("Could not delete artifact."));
    }
  };

  const performRestore = async (state: ViewerState, version: number) => {
    setActionBusy(true); setActionError(null);
    const result = await commandsRef.current.restore({ environmentId: props.environmentId, input: { artifactId: state.artifact.artifactId, version, expectedVersion: state.artifact.latestVersion } });
    if (stopOnDenial(result)) return;
    setActionBusy(false);
    if (AsyncResult.isSuccess(result)) {
      updateRecord(result.value.artifact);
      const detail = await commandsRef.current.getArtifact({ environmentId: props.environmentId, input: { artifactId: state.artifact.artifactId } });
      if (stopOnDenial(detail)) return;
      if (AsyncResult.isSuccess(detail)) { cache.writeDetail(detail.value, Date.now()); await showVersion(result.value.artifact, detail.value, result.value.version.version); }
      else if (AsyncResult.isFailure(detail)) setActionError(failureMessage(detail.cause) ?? gt("Could not load versions."));
    } else if (AsyncResult.isFailure(result)) {
      const error = Cause.squash(result.cause);
      const conflict = typeof error === "object" && error !== null && ["code", "reason", "message"].some((key) => String((error as Record<string, unknown>)[key] ?? "").includes("version_conflict"));
      setActionError(conflict ? gt("This artifact changed. Refresh and try again.") : (artifactsErrorMessage(error) ?? gt("Could not restore this version.")));
    }
  };

  const groups = useMemo(
    () => (list.phase === "ready" ? groupArtifacts(list.records, pinnedIds, props.searchQuery, kind) : null),
    [list, pinnedIds, props.searchQuery, kind],
  );

  if (viewer !== null) {
    const versions = viewer.detail?.versions ?? [];
    const current = viewer.version === null ? null : (versions.find((v) => v.version === viewer.version) ?? null);
    const writable = props.connected && viewer.detailSource.kind === "live";
    const toggle = current === null ? null : pinToggle(versions, current.version, writable);
    const mode = viewerFor(viewer.artifact.kind);
    const handleViewerBack = () => {
      openSeq.current++;
      readSeq.current++;
      selectedVersion.current = null;
      setViewer(null);
      props.onBack?.();
    };
    return (
      <View testID="artifact-viewer" className="flex-1 bg-screen">
        {!props.useNativeHeader ? (
          <View
            testID="artifact-viewer-pinned-header"
            className="flex-row items-center justify-between gap-2 border-b border-border bg-screen px-4 py-1.5"
          >
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={gt("Back to artifacts")}
              hitSlop={8}
              onPress={handleViewerBack}
              className="min-h-[44px] min-w-[44px] flex-row items-center gap-1.5 pr-2 active:opacity-75"
            >
              <SymbolView name="chevron.left" size={16} tintColorClassName="accent-icon" />
              <Text className="font-goat-medium text-sm text-foreground">{gt("Artifacts")}</Text>
            </Pressable>
            {viewer.text.phase === "ready" ? <SourceBadge source={viewer.text.source} gt={gt} /> : null}
          </View>
        ) : null}
        {(() => {
          const ViewerScroll = props.useNativeHeader ? NativeScrollView : ScrollView;
          return (
        <ViewerScroll
          testID="artifact-viewer-scroll"
          className="flex-1"
          contentInsetAdjustmentBehavior={props.useNativeHeader ? "automatic" : "never"}
          automaticallyAdjustsScrollIndicatorInsets={Boolean(props.useNativeHeader)}
          contentContainerStyle={{ padding: 16, gap: 12 }}
        >
        <View className="gap-2">
          {!props.useNativeHeader ? (
            <Text numberOfLines={1} className="font-goat-semibold text-[17px] leading-[22px] text-foreground">{viewer.artifact.title}</Text>
          ) : null}
          <View className="flex-row flex-wrap items-center gap-2">
            <View className="rounded-full bg-grouped-card px-2 py-1"><Text className="text-xs text-foreground-muted">{kindLabel(viewer.artifact.kind, gt)}</Text></View>
            <Text className="text-xs text-foreground-muted">{gt("v{version} of {count}", { version: viewer.version ?? viewer.artifact.latestVersion, count: viewer.artifact.versionCount ?? versions.length })}{viewer.version === viewer.artifact.latestVersion ? " · " + gt("Latest") : ""} {" · " + props.machineLabel}</Text>
            {props.useNativeHeader && viewer.text.phase === "ready" ? (
              <SourceBadge source={viewer.text.source} gt={gt} />
            ) : null}
          </View>
        </View>

        {versions.length > 0 ? (
          <ScrollView testID="artifact-versions" horizontal showsHorizontalScrollIndicator={false}>
          <View className="flex-row gap-1 rounded-xl bg-grouped-card p-1">
            {versions.map((v) => {
              const active = v.version === viewer.version;
              return (
                <Pressable
                  key={v.versionId}
                  testID={"artifact-version-" + v.version}
                  accessibilityRole="button"
                  accessibilityState={{ selected: active }}
                  accessibilityLabel={gt("Version {version}", { version: v.version })}
                  onPress={() => void showVersion(viewer.artifact, viewer.detail, v.version)}
                  className={
                    active
                      ? "flex-row items-center gap-1 rounded-lg bg-primary px-3 py-1"
                      : "flex-row items-center gap-1 rounded-lg px-3 py-1"
                  }
                >
                  {v.pinned ? (
                    <SymbolView name="pin" size={11} tintColorClassName={active ? "accent-icon-inverse" : "accent-icon-muted"} />
                  ) : null}
                  <Text tabular className={active ? "text-[12px] text-primary-foreground" : "text-[12px] text-foreground"}>
                    {"v" + v.version}
                  </Text>
                </Pressable>
              );
            })}
          </View>
          </ScrollView>
        ) : null}

        {current !== null && toggle !== null ? (
          <View className="gap-1">
            <View className="flex-row items-center gap-2">
              <Text className="min-w-0 flex-1 text-xs text-foreground-muted">
                {gt("Version {version} · {change} · {date}", {
                  version: current.version,
                  change: current.change,
                  date: new Date(current.createdAtMs).toLocaleString(),
                })}
              </Text>
              <Pressable
                testID="artifact-pin-toggle"
                accessibilityRole="button"
                accessibilityState={{ disabled: toggle.disabled || viewer.pinBusy }}
                accessibilityLabel={toggle.action === "pin" ? gt("Pin this version") : gt("Unpin this version")}
                disabled={toggle.disabled || viewer.pinBusy}
                onPress={() => void togglePin(viewer, current.version, toggle.action === "pin")}
                className="min-h-[36px] flex-row items-center gap-1.5 rounded-full border border-border bg-grouped-card px-3 py-1.5 active:opacity-80"
              >
                <SymbolView name={toggle.action === "pin" ? "pin" : "pin.slash"} size={13} tintColorClassName="accent-icon" />
                <Text className="font-goat-medium text-[13px] text-foreground">
                  {toggle.action === "pin" ? gt("Pin") : gt("Unpin")}
                </Text>
              </Pressable>
            </View>
            {toggle.disabled ? (
              <Text testID="artifact-pin-note" className="text-xs text-foreground-muted">
                {toggle.reason === "limit"
                  ? gt("{max} versions are pinned, the most an artifact keeps. Unpin one to pin this one.", {
                      max: ARTIFACT_MAX_PINNED_VERSIONS,
                    })
                  : gt("Connect to {machine} to change pins.", { machine: props.machineLabel })}
              </Text>
            ) : null}
            {viewer.pinMessage !== null ? (
              <Text testID="artifact-pin-error" className="text-xs text-foreground">
                {viewer.pinMessage}
              </Text>
            ) : null}
          </View>
        ) : null}

        <View className={mode === "chart" && !showSource ? "py-4" : "rounded-2xl bg-card p-4"}>
        {viewer.text.phase === "loading" ? (
          <View className="flex-row items-center gap-2 py-6">
            <AppActivityIndicator size="small" />
            <Text className="text-sm text-foreground-muted">{gt("Opening artifact...")}</Text>
          </View>
        ) : viewer.text.phase === "unavailable" && viewer.text.message === null && !props.connected && props.connecting ? (
          <View testID="artifact-text-waiting" className="flex-row items-center gap-2 py-6">
            <AppActivityIndicator size="small" />
            <Text className="text-sm text-foreground-muted">{gt("Waiting for connection…")}</Text>
          </View>
        ) : viewer.text.phase === "unavailable" ? (
          <View testID="artifact-unavailable" className="gap-2 py-2">
            <SourceBadge source={{ kind: "unavailable" }} gt={gt} />
            <Text className="text-sm text-foreground-muted">
              {viewer.text.message ??
                gt("This version was never opened on this phone. Connect to {machine} to read it.", {
                  machine: props.machineLabel,
                })}
            </Text>
          </View>
        ) : showSource ? (
          <ArtifactSourceText text={viewer.text.text} kind={viewer.artifact.kind} title={viewer.artifact.title} gt={gt} />
        ) : mode === "sandboxed_html" ? (
          <Suspense fallback={<AppActivityIndicator size="small" />}>
            <LazyLiveVisualWebView
              id={"artifact:" + (current?.versionId ?? viewer.artifact.artifactId)}
              html={sandboxDocument(viewer.artifact.kind, viewer.text.text)}
              isFinal
              mode="wide"
              title={viewer.artifact.title}
            />
          </Suspense>
        ) : mode === "chart" ? (
          <Suspense fallback={<AppActivityIndicator size="small" />}>
            <LazyNativeChartCard rawJson={viewer.text.text} isFinal title={viewer.artifact.title} />
          </Suspense>
        ) : mode === "markdown" ? (
          <GoatBotMarkdown
            text={viewer.text.text}
            environmentId={props.environmentId}
            onSelectThread={props.onSelectThread}
            visualScopeId={"artifact:" + (current?.versionId ?? viewer.artifact.artifactId)}
          />
        ) : (
          <ArtifactSourceText text={viewer.text.text} kind={viewer.artifact.kind} title={viewer.artifact.title} gt={gt} />
        )}
        </View>
        </ViewerScroll>
          );
        })()}
        <View className="flex-row flex-wrap items-center justify-around gap-2 border-t border-border p-3">
          <Pressable testID="artifact-source-toggle" accessibilityRole="button" accessibilityLabel={showSource ? gt("Preview") : gt("Source")} onPress={() => setShowSource((value) => !value)} className="min-h-[44px] flex-row items-center rounded-xl bg-grouped-card p-1">
            <Text className={showSource ? "rounded-lg px-2 py-2 text-xs text-foreground-muted" : "rounded-lg bg-primary px-2 py-2 text-xs text-primary-foreground"}>{gt("Preview")}</Text>
            <Text className={showSource ? "rounded-lg bg-primary px-2 py-2 text-xs text-primary-foreground" : "rounded-lg px-2 py-2 text-xs text-foreground-muted"}>{gt("Source")}</Text>
          </Pressable>
          <Pressable testID="artifact-versions-button" accessibilityRole="button" onPress={() => { setActionError(null); setSheet("versions"); }} className="min-h-[44px] min-w-[44px] items-center justify-center gap-1">
            <SymbolView name="list.bullet" size={16} tintColorClassName="accent-icon-muted" /><Text className="text-xs text-foreground-muted">{gt("Versions")}</Text>
          </Pressable>
          <Pressable testID="artifact-share" disabled={viewer.text.phase !== "ready"} accessibilityRole="button" onPress={() => { setActionError(null); setSheet("share"); }} className="min-h-[44px] min-w-[44px] items-center justify-center gap-1">
            <SymbolView name="square.and.arrow.up" size={16} tintColorClassName="accent-icon-muted" /><Text className="text-xs text-foreground-muted">{gt("Share")}</Text>
          </Pressable>
          <Pressable testID="artifact-more" accessibilityRole="button" onPress={() => { setActionError(null); setSheet("more"); }} className="min-h-[44px] min-w-[44px] items-center justify-center gap-1">
            <SymbolView name="ellipsis" size={16} tintColorClassName="accent-icon-muted" /><Text className="text-xs text-foreground-muted">{gt("More")}</Text>
          </Pressable>
        </View>
        {sheet === "share" && viewer.text.phase === "ready" ? (
          <Sheet title={gt("Share")} onClose={() => setSheet(null)}>
            <ScrollView contentInsetAdjustmentBehavior="automatic" contentContainerClassName="gap-1 p-4">
              <Pressable testID="artifact-share-text" accessibilityRole="button" className="min-h-[44px] justify-center" onPress={() => { if (viewer.text.phase === "ready") void Share.share({ message: viewer.text.text }).catch(() => setActionError(gt("Could not share artifact."))); }}><Text className="text-foreground">{gt("Share text")}</Text></Pressable>
              <Pressable testID="artifact-copy" accessibilityRole="button" className="min-h-[44px] justify-center" onPress={() => { if (viewer.text.phase === "ready") void Clipboard.setStringAsync(viewer.text.text).catch(() => setActionError(gt("Could not copy text."))); }}><Text className="text-foreground">{gt("Copy")}</Text></Pressable>
              <Pressable testID="artifact-save-file" accessibilityRole="button" className="min-h-[44px] justify-center" onPress={() => {
                if (viewer.text.phase !== "ready") return;
                void saveArtifactFile(viewer.artifact, viewer.text.text).catch(() => setActionError(gt("Could not save file.")));
              }}><Text className="text-foreground">{gt("Save file")}</Text></Pressable>
              {actionError ? <Text className="text-foreground">{actionError}</Text> : null}
            </ScrollView>
          </Sheet>
        ) : null}
        {sheet === "more" ? (
          <Sheet title={gt("More")} onClose={() => { setSheet(null); setRenameOpen(false); setConfirmDelete(false); }}>
            <ScrollView contentInsetAdjustmentBehavior="automatic" contentContainerClassName="gap-1 p-4">
              {renameOpen ? (
                <View className="gap-2">
                  <TextInput testID="artifact-rename-input" value={renameValue} onChangeText={(value) => { setRenameValue(value); setRenameError(false); }} className="rounded-xl border border-border bg-card p-3 text-foreground" />
                  {renameError ? <Text testID="artifact-rename-error" className="text-sm text-foreground">{gt("Enter a title of 1 to 200 characters without control characters.")}</Text> : null}
                  <Pressable testID="artifact-rename-save" accessibilityRole="button" className="min-h-[44px] justify-center" disabled={!writable || actionBusy} onPress={() => void performRename(viewer)}><Text className="text-foreground">{gt("Save")}</Text></Pressable>
                  <Pressable testID="artifact-rename-cancel" accessibilityRole="button" className="min-h-[44px] justify-center" onPress={() => setRenameOpen(false)}><Text className="text-foreground">{gt("Cancel")}</Text></Pressable>
                </View>
              ) : confirmDelete ? (
                <View testID="artifact-delete-confirm" className="gap-2">
                  <Text className="text-foreground">{gt("Delete {title} and its {count} versions?", { title: viewer.artifact.title, count: viewer.artifact.versionCount ?? versions.length })}</Text>
                  <Pressable testID="artifact-delete-confirm-button" accessibilityRole="button" className="min-h-[44px] justify-center" disabled={!writable || actionBusy} onPress={() => void performDelete(viewer)}><Text className="text-danger-foreground">{gt("Delete")}</Text></Pressable>
                  <Pressable accessibilityRole="button" className="min-h-[44px] justify-center" onPress={() => setConfirmDelete(false)}><Text className="text-foreground">{gt("Cancel")}</Text></Pressable>
                </View>
              ) : (
                <>
                  <Pressable testID="artifact-rename" accessibilityRole="button" className="min-h-[44px] justify-center" disabled={!writable || actionBusy} onPress={() => { setRenameValue(viewer.artifact.title); setRenameError(false); setRenameOpen(true); }}><Text className="text-foreground">{gt("Rename")}</Text></Pressable>
                  <Pressable testID="artifact-star" accessibilityRole="button" className="min-h-[44px] justify-center" disabled={!writable || actionBusy} onPress={() => void performStar(viewer)}><Text className="text-foreground">{viewer.artifact.starred ? gt("Unstar") : gt("Star")}</Text></Pressable>
                  <Pressable testID="artifact-delete" accessibilityRole="button" className="min-h-[44px] justify-center" disabled={!writable || actionBusy || viewer.detailSource.kind !== "live"} onPress={() => setConfirmDelete(true)}><Text className="text-foreground">{gt("Delete")}</Text></Pressable>
                </>
              )}
              {actionError ? <Text className="text-foreground">{actionError}</Text> : null}
            </ScrollView>
          </Sheet>
        ) : null}
        {sheet === "versions" ? (
          <Sheet title={gt("Versions")} onClose={() => setSheet(null)}>
            <ScrollView contentInsetAdjustmentBehavior="automatic" contentContainerClassName="gap-2 p-4">
              {versions.map((version) => (
                <View key={version.versionId} className="flex-row flex-wrap items-center gap-3">
                  <Pressable accessibilityRole="button" className="min-h-[44px] min-w-[44px] justify-center" onPress={() => void showVersion(viewer.artifact, viewer.detail, version.version)}><Text className="text-foreground">{"v" + version.version}</Text></Pressable>
                  <Pressable accessibilityRole="button" className="min-h-[44px] min-w-[44px] justify-center" disabled={pinToggle(versions, version.version, writable).disabled || actionBusy || viewer.pinBusy} onPress={() => void togglePin(viewer, version.version, !version.pinned)}><Text className="text-foreground">{version.pinned ? gt("Unpin") : gt("Pin")}</Text></Pressable>
                  <Pressable testID={"artifact-restore-" + version.version} accessibilityRole="button" className="min-h-[44px] min-w-[44px] justify-center" disabled={!writable || actionBusy} onPress={() => void performRestore(viewer, version.version)}><Text className="text-foreground">{gt("Restore")}</Text></Pressable>
                </View>
              ))}
              {viewer.pinMessage ? <Text className="text-foreground">{viewer.pinMessage}</Text> : null}
              {actionError ? <Text testID="artifact-restore-error" className="text-foreground">{actionError}</Text> : null}
              {actionError && props.connected ? <Pressable accessibilityRole="button" className="min-h-[44px] justify-center" onPress={() => { setActionError(null); void openArtifact(viewer.artifact); }}><Text className="text-foreground">{gt("Refresh")}</Text></Pressable> : null}
            </ScrollView>
          </Sheet>
        ) : null}
      </View>
    );
  }

  if (list.phase === "loading") {
    const loadingView = (
      <View testID="artifacts-loading" className="flex-row items-center gap-3 rounded-[20px] border border-border bg-card p-5">
        <AppActivityIndicator size="small" />
        <Text className="text-sm text-foreground-muted">{gt("Loading artifacts...")}</Text>
      </View>
    );
    return props.useNativeHeader ? (
      <NativeHeaderTopInset className="flex-1">
        <View className="p-4">{loadingView}</View>
      </NativeHeaderTopInset>
    ) : (
      loadingView
    );
  }

  if (list.phase === "error" && !props.connected && props.connecting) {
    const waitingView = (
      <View testID="artifacts-waiting" className="flex-row items-center gap-3 rounded-[20px] border border-border bg-card p-5">
        <AppActivityIndicator size="small" />
        <Text className="text-sm text-foreground-muted">{gt("Waiting for connection…")}</Text>
      </View>
    );
    return props.useNativeHeader ? (
      <NativeHeaderTopInset className="flex-1">
        <View className="p-4">{waitingView}</View>
      </NativeHeaderTopInset>
    ) : (
      waitingView
    );
  }

  if (list.phase === "error") {
    const errorView = (
      <View testID="artifacts-error" className="gap-3 rounded-[20px] border border-border bg-card p-5">
        <Text className="font-goat-semibold text-[15px] text-foreground">
          {props.connected
            ? gt("Could not load artifacts")
            : gt("Connect to {machine} to browse artifacts", { machine: props.machineLabel })}
        </Text>
        <Text className="text-sm text-foreground-muted">
          {list.message.length > 0
            ? list.message
            : props.connected
              ? gt("Try again in a moment.")
              : gt("Artifacts you open while connected stay readable here offline.")}
        </Text>
        {props.connected ? (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={gt("Retry loading artifacts")}
            onPress={() => void loadList()}
            className="min-h-[40px] self-start rounded-full bg-primary px-4 py-2 active:opacity-80"
          >
            <Text className="font-goat-semibold text-sm text-primary-foreground">{gt("Retry")}</Text>
          </Pressable>
        ) : null}
      </View>
    );
    return props.useNativeHeader ? (
      <NativeHeaderTopInset className="flex-1">
        <View className="p-4">{errorView}</View>
      </NativeHeaderTopInset>
    ) : (
      errorView
    );
  }

  const browserContent = (
    <View testID="artifacts-browser" className="gap-3">
      <SourceBadge source={list.source} gt={gt} />
      <View className="flex-row flex-wrap gap-2">
        {([
          ["all", gt("All")], ["html", gt("HTML")], ["markdown", gt("Markdown")],
          ["svg", gt("SVG")], ["mermaid", gt("Mermaid")], ["chart_json", gt("Chart")], ["code", gt("Code")],
        ] as const).map(([value, label]) => (
          <Pressable key={value} testID={"artifact-filter-" + value} accessibilityRole="button"
            accessibilityState={{ selected: kind === value }} onPress={() => setKind(value)}
            className={kind === value ? "rounded-full bg-primary px-3 py-2" : "rounded-full border border-border bg-card px-3 py-2"}>
            <Text className={kind === value ? "text-sm text-primary-foreground" : "text-sm text-foreground"}>{label}</Text>
          </Pressable>
        ))}
      </View>
      {groups !== null && groups.pinned.length + groups.recent.length === 0 ? (
        <View testID="artifacts-empty" className="gap-2 rounded-[20px] border border-border bg-card p-5">
          <Text className="font-goat-semibold text-[15px] text-foreground">
            {props.searchQuery.trim().length > 0 || kind !== "all" ? gt("No matching artifacts") : gt("No artifacts yet")}
          </Text>
          <Text className="text-sm text-foreground-muted">
            {gt("Pages, diagrams and reports your agents save on {machine} show up here.", {
              machine: props.machineLabel,
            })}
          </Text>
        </View>
      ) : null}
      {groups !== null && groups.pinned.length > 0 ? (
        <View testID="artifacts-pinned" className="gap-2">
          <Text className="font-goat-semibold text-[13px] text-foreground-muted">{gt("Pinned")}</Text>
          {groups.pinned.map((record) => (
            <ArtifactRow key={record.artifactId} record={record} source={list.source} gt={gt} onOpen={() => props.onOpenArtifact ? props.onOpenArtifact(record) : void openArtifact(record)} onActions={props.onOpenActions ? () => props.onOpenActions!(record) : undefined} />
          ))}
        </View>
      ) : null}
      {groups !== null && groups.recent.length > 0 ? (
        <View testID="artifacts-recent" className="gap-2">
          <Text className="font-goat-semibold text-[13px] text-foreground-muted">{gt("Recent")}</Text>
          {groups.recent.map((record) => (
            <ArtifactRow key={record.artifactId} record={record} source={list.source} gt={gt} onOpen={() => props.onOpenArtifact ? props.onOpenArtifact(record) : void openArtifact(record)} onActions={props.onOpenActions ? () => props.onOpenActions!(record) : undefined} />
          ))}
        </View>
      ) : null}
    </View>
  );
  return props.useNativeHeader ? (
    <NativeScrollView
      className="flex-1"
      contentInsetAdjustmentBehavior="automatic"
      automaticallyAdjustsScrollIndicatorInsets
      contentContainerStyle={{ padding: 16 }}
    >
      {browserContent}
    </NativeScrollView>
  ) : (
    browserContent
  );
}

