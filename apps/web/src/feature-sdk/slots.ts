// The public contract between the app shell and its features (P15-10): what each hosted slot hands a feature, and the
// manifest and module types a feature declares (apps/web/src/slot-features/<name>/manifest.ts). Features import this folder;
// it imports app code only as types, so it adds nothing to any chunk.
import type { ComponentType, ReactNode } from "react";
import type { EnvironmentId, ThreadId } from "@goat2/contracts";
import type { HostFrame } from "@goat2/contracts-rs";
import type { FeatureManifest, FeatureModule } from "@goat2/features";
import type { TimelineRow } from "../components/chat/timelineRowContext.ts";
import type { BotActivityBucket } from "../bot-home/botActivity.ts";
import type { BotRowData } from "../host/store.ts";

/** The bot inspector's tabs; the workspace keeps the open one per bot. */
export type InspectorTab = "activity" | "library" | "settings";
/** The open tab and the Activity filter of the bot they belong to (its machine-scoped key); another starts on Activity, unfiltered. */
export interface InspectorView { readonly botId: string | null; readonly tab: InspectorTab; readonly bucket?: BotActivityBucket | null }

/** Opens a task row's context menu where the pointer is (#5893: Open, Archive, Delete), by store key, told whether the
 * task runs (Archive and Delete wait for it). */
export type TaskRowMenu = (threadKey: string, running: boolean, position: { readonly x: number; readonly y: number }) => void;

/** thread.sidePanel: the right panel of a bot chat while it shows no task peek, split thread or turn diff. */
export interface ThreadSidePanelSlotProps {
  readonly bot: BotRowData;
  readonly scene: string | null;
  readonly hiddenSuggestions: readonly string[];
  readonly onHideSuggestion: (id: string) => void;
  /** Peeks a task in this panel (the peek has Open in Threads). */
  readonly onOpenTask: (threadId: string) => void;
  /** A task row's context menu; a list without it offers none. */
  readonly onTaskMenu?: TaskRowMenu | undefined;
  readonly onEdit: () => void;
  readonly onRenameChat?: (() => void) | null | undefined;
  /** Exports the chat on screen as Markdown; same bots as onRenameChat. */
  readonly onExportChat?: (() => void) | null | undefined;
  readonly onOpenMemory: () => void;
  readonly onOpenMachines: () => void;
  readonly onOpenRoutines: () => void;
  readonly onOpenChannels: () => void;
  readonly onOpenMediaStudio?: (() => void) | undefined;
  /** The shell-owned, deferred App Connections entry for the inspector footer. */
  readonly appConnections?: ReactNode | undefined;
  readonly activeTab?: InspectorTab | undefined;
  readonly onTabChange?: ((tab: InspectorTab) => void) | undefined;
  /** The Activity count the lists are filtered to; the workspace keeps it while a task is open in this panel. */
  readonly activeBucket?: BotActivityBucket | null | undefined;
  readonly onBucketChange?: ((bucket: BotActivityBucket | null) => void) | undefined;
  readonly focusWorkNonce?: number | undefined;
  /** "Open Work" for this bot, waiting for its Tasks section to scroll into view (null when none is pending). */
  readonly focusWorkRequest?: number | null | undefined;
  readonly onFocusWorkHandled?: (() => void) | undefined;
}

/** thread.stage: the page a rail destination shows inside the workspace frame. */
export interface ThreadStageSlotProps {
  readonly top: ReactNode;
  readonly rail: ReactNode;
  readonly wrapSidebar: ((content: ReactNode) => ReactNode) | null;
  /** The frame's fixed insets, for a stage that sizes its own sidebar. */
  readonly layout: { readonly railWidth: number; readonly titlebarInsetLeft: number };
  /** Opens a Settings page by its path, keeping the machine scope the person picked. */
  readonly openSettings: (path: string) => void;
}

/** timeline.itemRenderer: one timeline row of the kind the slot context names (`item`). */
export interface TimelineItemSlotProps {
  readonly row: TimelineRow;
  readonly environmentId: EnvironmentId;
  /** The conversation the row is shown in, when the timeline knows it. */
  readonly conversationThreadId: ThreadId | undefined;
  readonly awaitingUser: boolean;
  readonly onSendAppMessage: ((text: string) => Promise<void>) | undefined;
  readonly onFullscreenChange: (fullscreen: boolean) => void;
}

/** The props of every slot a shell file hosts. A slot id missing here has no host yet. */
export interface WebSlotProps {
  readonly "thread.sidePanel": ThreadSidePanelSlotProps;
  readonly "thread.stage": ThreadStageSlotProps;
  readonly "timeline.itemRenderer": TimelineItemSlotProps;
}

export type HostedSlotId = keyof WebSlotProps;

/** What a web feature's load() resolves: a component for each slot it registers in. */
export type WebFeatureModule = FeatureModule<{ readonly [S in HostedSlotId]?: ComponentType<WebSlotProps[S]> }>;

type HostStatusFrame = Extract<HostFrame, { type: "host_status" }>;

/** A host_status flag a feature can require: the frame's boolean fields. */
export type HostCapabilityName = {
  [K in keyof HostStatusFrame]-?: NonNullable<HostStatusFrame[K]> extends boolean ? K : never;
}[keyof HostStatusFrame];

export type WebFeatureManifest = FeatureManifest<WebFeatureModule, HostCapabilityName>;
