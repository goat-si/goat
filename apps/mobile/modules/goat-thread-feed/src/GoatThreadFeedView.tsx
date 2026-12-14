import { requireNativeView, requireOptionalNativeModule } from "expo";
import { forwardRef, useImperativeHandle, useMemo, useRef, type ComponentType, type Ref } from "react";
import type { NativeSyntheticEvent, StyleProp, ViewStyle } from "react-native";

import type {
  FeedEvents,
  KeyboardDismissMode,
  KeyboardLiftMode,
  RowScrollPosition,
  RowBatch,
  RowBatchRejection,
} from "./contract.ts";
import type { GoatThreadFeedTheme } from "./theme.ts";

/** What the native view answers to `applyRowBatch` (the list diff stays native). */
export type NativeRowBatchResult =
  | { readonly accepted: true; readonly revision: number }
  | {
      readonly accepted: false;
      readonly revision: number;
      readonly reason: RowBatchRejection;
      readonly opIndex: number;
    };

interface HistoryAnchor {
  readonly rowId: string;
  /** Signed offset from the top of the native viewport in points. */
  readonly top: number;
}

export interface GoatThreadFeedHandle {
  prepareForHistory(): Promise<HistoryAnchor | null>;
  /** Applies one batch; a rejection leaves the feed unchanged and the caller resends a `resetWindow`. */
  applyRowBatch(batch: RowBatch): Promise<NativeRowBatchResult>;
  /** Re-pins the tail (following streamed rows again) and scrolls to it. */
  scrollToBottom(animated: boolean): Promise<void>;
  /** Brings a row into view and releases the pin; false when the feed does not hold the row. */
  scrollToRow(rowId: string, position: RowScrollPosition, animated: boolean): Promise<boolean>;
  /** Runs a script in a live WebView row (theme updates, MCP host messages); false when not live. */
  evaluateInWebView(rowId: string, script: string): Promise<boolean>;
}

type EventProps = {
  readonly [K in keyof FeedEvents]?: (event: NativeSyntheticEvent<FeedEvents[K]>) => void;
};

export interface GoatThreadFeedViewProps extends EventProps {
  readonly historyMode?: "earlier" | "refresh" | "refreshing" | "none";
  readonly onHistoryEdge?: (event: NativeSyntheticEvent<HistoryAnchor & {
    readonly atStart: boolean;
    readonly action: "position" | "earlier" | "refresh";
  }>) => void;
  readonly theme: GoatThreadFeedTheme;
  readonly contentInsetTop?: number;
  /** Composer plus keyboard height; the feed keeps the tail visible while pinned. */
  readonly contentInsetBottom?: number;
  /** Total side padding of the content column in points (default 16, the cells' own gutter). */
  readonly contentPaddingLeft?: number;
  readonly contentPaddingRight?: number;
  readonly keyboardDismissMode?: KeyboardDismissMode;
  readonly keyboardLiftMode?: KeyboardLiftMode;
  readonly style?: StyleProp<ViewStyle>;
}

interface NativeThreadFeedModule {
  readonly structuredBatch?: boolean;
  isBackendAvailable?(): boolean;
}

interface NativeHandle {
  prepareForHistory(): Promise<Partial<HistoryAnchor>>;
  applyRowBatch(batch: RowBatch | string): Promise<NativeRowBatchResult>;
  scrollToBottom(animated: boolean): Promise<void>;
  scrollToRow(rowId: string, position: string, animated: boolean): Promise<boolean>;
  evaluateInWebView(rowId: string, script: string): Promise<boolean>;
}

/**
 * Current native builds advertise `structuredBatch: true` and accept structured `RowBatch` objects
 * directly over JSI without `JSON.stringify`. Only pre-refactor OTA native binaries (where the
 * module is present without `structuredBatch: true`) fall back to the legacy JSON string payload.
 */
function shouldUseLegacyJsonBatch(): boolean {
  const mod = requireOptionalNativeModule<NativeThreadFeedModule>("GoatThreadFeed");
  return mod !== null && mod.structuredBatch !== true;
}

type NativeProps = Omit<GoatThreadFeedViewProps, "theme"> & {
  readonly themeJson: string;
  readonly ref?: Ref<NativeHandle>;
};

let nativeView: ComponentType<NativeProps> | null = null;
/** Resolved on first render so importing this file never needs the native module linked. */
function resolveNativeView(): ComponentType<NativeProps> {
  nativeView ??= requireNativeView<NativeProps>("GoatThreadFeed");
  return nativeView;
}

export const GoatThreadFeedView = forwardRef<GoatThreadFeedHandle, GoatThreadFeedViewProps>(
  function GoatThreadFeedView({ theme, ...props }, ref) {
    const native = useRef<NativeHandle>(null);
    useImperativeHandle(
      ref,
      () => ({
        prepareForHistory: async () => {
          const held = await native.current?.prepareForHistory();
          return held?.rowId && typeof held.top === "number" ? { rowId: held.rowId, top: held.top } : null;
        },
        applyRowBatch: async (batch) => {
          // Large payloads go through an async call, never a Fabric prop (props are diffed on the main thread).
          // Structured objects pass straight into JSI -> Rust without JSON.stringify on current native binaries.
          const view = native.current;
          if (view === null) throw new Error("GoatThreadFeed is not mounted");
          return view.applyRowBatch(shouldUseLegacyJsonBatch() ? JSON.stringify(batch) : batch);
        },
        scrollToBottom: async (animated) => native.current?.scrollToBottom(animated),
        scrollToRow: async (rowId, position, animated) =>
          native.current === null ? false : native.current.scrollToRow(rowId, position, animated),
        evaluateInWebView: async (rowId, script) =>
          native.current === null ? false : native.current.evaluateInWebView(rowId, script),
      }),
      [],
    );
    const Native = resolveNativeView();
    // A new string per render would send the prop again; the native side also ignores an unchanged theme.
    const themeJson = useMemo(() => JSON.stringify(theme), [theme]);
    return <Native ref={native} themeJson={themeJson} {...props} />;
  },
);
