import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import type { TextProps } from "react-native";
import type { GoatBotActivity, GoatBotRow } from "@goat2/client-runtime/goatBot";
import { vi } from "vite-plus/test";

import type { DraftComposerAttachment } from "../../lib/composerImages";
import type { ComposerEditorProps } from "../../native/GoatComposerEditor";
import type { GoatBotAttachmentPickTarget } from "./GoatBotComposerAttachments";
import type { MobileBotLiveStatus } from "./mobileBotLiveStatus";
import type { GoatBotTriggerSources } from "./goatBotComposerTriggers";

vi.mock("../../lib/uuid", () => ({ uuidv4: () => "test-command-id" }));
// /clear and the bot resets (#5215) call the host through the live transport session, whose module graph loads
// Expo's native runtime; the screen tests stub that boundary like the thread and session hooks below.
vi.mock("../../lib/goat2SessionActions", () => ({
  clearMobileSession: vi.fn(async () => ({ ok: false, message: "not connected" })),
  resetMobileBotMemory: vi.fn(async () => ({ ok: false, message: "not connected" })),
  confirmResetMobileBotMemory: vi.fn(),
}));

// The GoatBotScreen DOM harness: native modules, the session, the list and the composer, mocked
// once for the screen's appearance and unread suites.
const appearance = vi.hoisted(() => ({
  mode: "dark" as "light" | "dark",
  baseFontSize: 16,
}));
const screenSession = vi.hoisted(() => ({
  draftScope: undefined as undefined | { account: string; owner: string; logicalBot: string },
  activity: null as GoatBotActivity | null,
  liveStatus: null as MobileBotLiveStatus | null,
  activeWork: [] as ReadonlyArray<unknown>,
  workBack: null as null | (() => void),
  faceShell: null as unknown,
  rows: [] as GoatBotRow[],
  supportsTaskThreads: false,
  requestedTaskId: undefined as string | null | undefined,
  workTaskId: undefined as string | undefined,
  homeOpen: false,
  chatTasks: [] as ReadonlyArray<{ readonly key: string }>,
  send: vi.fn((_text: string, _attachments?: unknown) => true),
  answer: vi.fn((_text: string, _taskId?: string, _questionId?: string) => true),
  discardInput: vi.fn((_key: string) => {}),
  // What the home sheet calls to fill the message box (New routine, a note's change).
  draft: null as null | ((text: string) => boolean),
  // The home sheet's Edit bot, and its report that the sheet has gone.
  editBot: null as null | (() => void),
  homeGone: null as null | (() => void),
  // The home sheet's way to a Settings page over this chat.
  openSettings: null as null | ((page: string) => void),
  // The conversation the session shows, and what its server can do.
  visibleTurnItems: [] as ReadonlyArray<unknown>,
  boundedSnapshots: false,
  environmentId: null as string | null,
  threadId: null as string | null,
  // The shown conversation's thread shell (its running turn and the provider it runs on).
  chatShell: null as unknown,
  // The shown conversation's derived activity run (for turnEnded).
  chatActivityRun: null as unknown,
  // Where a message would go; undefined follows the conversation shown.
  sending: undefined as { environmentId: string; threadId: string } | null | undefined,
  // Whether the bot can take messages now; Home opens either way.
  availability: "ready" as string,
  // The conversation's history is still on its way, so an empty chat is not yet known to be empty.
  historyLoading: false,
  // Cached rows are visible while live catch-up is synchronizing.
  historySyncing: false,
  // The connected computer failed to send the conversation, so an empty chat is a failure.
  historyFailed: false,
  // Whether the bot's computer, which Home and task screens read, is connected.
  homeConnected: true,
  // Whether Home can list the chat's work: connected, or offline with a list read before.
  homeListsWork: true,
  // The computer GOAT Bot waits on, whether this app knows it, and whether it refused this device.
  homeLabel: null as string | null,
  homeKnown: false,
  refusedBy: null as string | null,
  // Where Home Settings would move the bot.
  moveTarget: null as { environmentId: string; label: string } | null,
  // Where an offline GOAT 2 host's bot could switch with one tap, and the switch itself.
  switchTarget: null as { environmentId: string; label: string } | null,
  switchBotComputer: vi.fn(),
  // Each task's newest chip in the conversation, which says which questions it took answers to.
  taskChips: new Map() as ReadonlyMap<string, unknown>,
  // The work list the session keeps for its computer and bot, and what Home was handed of it.
  keptWork: null as unknown,
  homeWork: undefined as unknown,
  // The connection retry the chat's availability offers (a member's Reconnect machine).
  retryAvailability: vi.fn(),
  // Each render's ask to keep the conversation; when set, rows go while not asked (real session: a sheet keeps them only if its owner is settingsOwnerId).
  shownArgs: [] as boolean[],
  releasesWhenHidden: false, settingsOwnerId: "own-chat",
}));
const workspaceDetail = vi.hoisted(() => ({ select: vi.fn() }));
const backHandlers = vi.hoisted(() => new Set<() => boolean>());
// Where the screen navigates, and which remote computers a card's work thread can reach.
const navigation = vi.hoisted(() => ({
  dispatch: vi.fn(),
  navigate: vi.fn(),
  canGoBack: vi.fn(() => false),
  goBack: vi.fn(),
}));
const remote = vi.hoisted(() => ({ connected: [] as string[] }));
// Event lines resolve their routine or task against the home's reads, which these tests do not load.
// Chat file cards read the Library through the environment runtime; GoatBotTimelineRow.files.test covers them.
// The provider stands in, but the chat's own opener is real: its viewer shows, and a test opens an
// image through it.
const chatFiles = vi.hoisted(() => ({
  opener: null as null | { open: (file: { relativePath: string }) => Promise<void> },
  // Each time a reply's file cards mount: a row mounted again starts its preview reads over.
  cardMounts: 0,
}));
vi.mock("./GoatBotReplyFiles", async () => {
  const React = await import("react");
  return {
    GoatBotFilesProvider: (props: {
      children?: ReactNode;
      opener?: { open: (file: { relativePath: string }) => Promise<void>; viewer: ReactNode };
    }) => {
      chatFiles.opener = props.opener ?? null;
      return (
        <>
          {props.children}
          {props.opener?.viewer}
        </>
      );
    },
    GoatBotReplyFiles: function ReplyFiles() {
      // Counted once per mount, as a card's first preview read would be.
      React.useState(() => {
        chatFiles.cardMounts += 1;
        return null;
      });
      return null;
    },
    chatFilesScope: (environmentId: string | null, threadId: string | null) =>
      JSON.stringify([environmentId, threadId]),
  };
});
vi.mock("./openBotLibraryFile", () => ({
  openBotLibraryFile: async (_environmentId: string, relativePath: string) => ({
    kind: "image",
    preview: {
      name: relativePath,
      file: { uri: "file:///cache/" + relativePath, dispose: () => {}, share: async () => {} },
    },
  }),
}));
// The thread state GOAT Bot's steps are read from: each thread's items, and when a reader holds or
// lets go of one.
const threadReads = vi.hoisted(() => ({
  approvals: new Map<string, ReadonlyArray<unknown>>(),
  shells: [] as Array<{
    environmentId: string;
    id: string;
    title: string;
    source: { launchedBy?: { environmentId: string } };
  }>,
  held: [] as string[],
  released: [] as string[],
  itemsAtom: null as
    | null
    | ((key: string) => import("effect/reactivity").Atom.Writable<ReadonlyArray<unknown>>),
}));
vi.mock("../../state/threads", async () => {
  const { Atom } = await import("effect/reactivity");
  const items = Atom.family((_key: string) =>
    Atom.make<ReadonlyArray<unknown>>([]).pipe(Atom.keepAlive),
  );
  threadReads.itemsAtom = items;
  const quiet = Atom.family((key: string) =>
    Atom.make((get) => {
      threadReads.held.push(key);
      get.addFinalizer(() => threadReads.released.push(key));
      return get(items(key));
    }),
  );
  const whole = Atom.make({ hasMoreHistory: false });
  const settledStatus = Atom.make("live");
  const noError = Atom.make(null);
  const keyOf = (ref: { environmentId: string; threadId: string }) =>
    ref.environmentId + "\u0000" + ref.threadId;
  return {
    // The visit write is the transport; a test that needs it stands in for useAtomCommand.
    threadEnvironment: { visit: "visit", respondToApproval: "respond", setRuntimeMode: { label: "set-runtime-mode" } },
    childThreadApprovalsAtom: () => Atom.make([]),
    environmentThreadShells: {
      childThreadInputsAtom: () => Atom.make([]),
      threadShellsAtom: Atom.make(() => threadReads.shells),
      threadShellAtom: (ref: { environmentId: string; threadId: string }) =>
        Atom.make(
          () =>
            threadReads.shells.find(
              (shell) => shell.environmentId === ref.environmentId && shell.id === ref.threadId,
            ) ?? null,
        ),
    },
    environmentThreadDetails: {
      quietVisibleTurnItemsAtom: (ref: { environmentId: string; threadId: string }) =>
        quiet(keyOf(ref)),
      historyAtom: () => whole,
      // History already here: the route parks no idle warmups for it.
      statusAtom: () => settledStatus,
      errorAtom: () => noError,
      pendingRequestsAtom: (ref: { environmentId: string; threadId: string }) =>
        Atom.make({ approvals: threadReads.approvals.get(keyOf(ref)) ?? [] }),
    },
  };
});
// Editing a member from its chat: who may edit, the edit itself, and this device's dismissals.
const botEditing = vi.hoisted(() => ({
  canEdit: false,
  update: vi.fn(async (..._args: unknown[]): Promise<string | null> => null),
  stored: null as string | null,
  writes: [] as string[],
  // The Edit bot sheet the chat opened: its bot, the name it starts from, and how to close it.
  sheet: null as null | { botId: string; draftName?: string; onClose: () => void },
}));
vi.mock("./MobileBotEditSheet", () => ({
  MobileBotEditSheet: (props: {
    bot: { botId: string };
    draftName?: string;
    onClose: () => void;
  }) => {
    botEditing.sheet = {
      botId: props.bot.botId,
      draftName: props.draftName,
      onClose: props.onClose,
    };
    return <div role="dialog" aria-label="Edit bot" />;
  },
}));
vi.mock("./useMobileBotManage", () => ({
  useMobileBotManage: () => ({ canEdit: botEditing.canEdit, update: botEditing.update }),
}));
vi.mock("../../lib/protectedData", () => ({ whenProtectedDataAvailable: async () => {} }));
vi.mock("expo-secure-store", () => ({
  getItemAsync: async () => botEditing.stored,
  setItemAsync: async (_key: string, value: string) => {
    botEditing.writes.push(value);
  },
}));
vi.mock("./useGoatBotEventTargets", () => ({
  useGoatBotEventTargets: () => ({ land: () => null, key: "" }),
}));
vi.mock("./MobileBotWork", () => ({
  MobileBotWork: (props: {
    taskId?: string;
    taskCard?: ReactNode;
    heroFace?: ReactNode;
    chatTasks?: ReadonlyArray<{ readonly key: string }>;
    open?: boolean;
    onDraft?: (text: string) => boolean;
    onEditBot?: () => void;
    onDismissed?: () => void;
    onOpenSettings?: (page: string) => void;
    onBack?: () => void;
    chatWork?: unknown;
  }) => {
    screenSession.workTaskId = props.taskId;
    screenSession.homeOpen = props.open ?? false;
    screenSession.chatTasks = props.chatTasks ?? [];
    screenSession.homeWork = props.chatWork;
    screenSession.draft = props.onDraft ?? null;
    screenSession.editBot = props.onEditBot ?? null;
    screenSession.homeGone = props.onDismissed ?? null;
    screenSession.openSettings = props.onOpenSettings ?? null;
    screenSession.workBack = props.onBack ?? null;
    return (
      <section aria-label="Task header">
        {props.heroFace}
        {props.taskCard}
      </section>
    );
  },
}));
const list = vi.hoisted(() => ({
  rowRender: vi.fn(),
  headerRender: vi.fn(),
  editorRender: vi.fn(),
  props: null as Record<string, unknown> | null,
  scrollToIndex: vi.fn(),
  scrollToEnd: vi.fn(),
  // Rows whose cells are scrolled out of the window: their items stay in the data.
  unmounted: new Set<string>(),
}));
// Find in chat has its own tests (features/conversation-find); the chat only places it.
vi.mock("../conversation-find/ConversationFind", () => ({
  BotConversationFind: () => null,
  botConversationFindKey: (environmentId: string, threadId: string) => `bot:${environmentId}:${threadId}`,
}));
vi.mock("../conversation-find/BotFindHeaderButton", () => ({
  BotFindHeaderButton: (props: {
    reopenChat?: { disabled: boolean; onPress: () => void } | null;
  }) =>
    props.reopenChat ? (
      <button
        data-testid="goat-bot-header-reopen"
        aria-label="Reopen closed chat"
        disabled={props.reopenChat.disabled}
        onClick={props.reopenChat.onPress}
      />
    ) : null,
  BotFindChipButton: () => null,
}));
vi.mock("./GoatBotFace", () => ({
  // Android's chip face beside Home.
  GoatBotChipFace: () => null,
  GoatBotHeaderFace: (props: {
    avatarImageUrl?: string | null;
    imageCrop?: string | null;
    title: string;
    onPress?: () => void;
    onNewChat?: () => void;
    newChatDisabled?: boolean;
  }) => {
    list.headerRender();
    return props.onPress ? (
      <>
        <button aria-label={`Chip ${props.title}`} data-photo={props.avatarImageUrl} data-crop={props.imageCrop} onClick={props.onPress}>
          {props.title}
        </button>
        {props.onNewChat ? (
          <button
            data-testid="goat-bot-chat-new"
            aria-label="New chat"
            disabled={props.newChatDisabled}
            onClick={props.onNewChat}
          />
        ) : null}
      </>
    ) : null;
  },
  GoatBotProgressFace: (props: { state: string; inView: boolean }) => (
    <i data-face={`${props.state}:${props.inView}`} />
  ),
  GoatBotFaceAvatar: (props: {
    avatarImageUrl?: string | null;
    state: string;
    emoji?: string | null;
    accent?: { background: string } | null;
  }) => (
    <i
      data-avatar={props.state}
      data-photo={props.avatarImageUrl}
      data-avatar-emoji={props.emoji}
      data-avatar-accent={props.accent?.background}
    />
  ),
}));
vi.mock("react-native-svg", () => ({
  default: (props: { testID?: string; width?: number; height?: number; viewBox?: string; children?: ReactNode }) => (
    <svg data-testid={props.testID} width={props.width} height={props.height} viewBox={props.viewBox}>
      {props.children}
    </svg>
  ),
  Path: (props: { d?: string }) => <path d={props.d} />,
}));
vi.mock("uniwind", () => ({
  withUniwind: <T,>(component: T) => component,
  useResolveClassNames: () => ({}),
}));
vi.mock("./GoatBotShimmerText", () => ({
  GoatBotShimmerText: (props: { label: string; animate: boolean; style?: unknown }) => (
    <span data-sweep={String(props.animate)} data-style={JSON.stringify(props.style)}>
      {props.label}
    </span>
  ),
}));
const picker = vi.hoisted(() => ({
  onPicked: null as null | ((files: ReadonlyArray<DraftComposerAttachment>) => void),
  release: vi.fn(),
  // Picks started from the chat's +, and the one still open: it answers when a test settles it.
  picks: [] as Array<"media" | "files" | "camera">,
  settle: null as null | ((files: ReadonlyArray<DraftComposerAttachment>) => void),
  // Images pasted into the message box: what the box's editor hands the chat, and what it took.
  paste: null as null | ((uris: ReadonlyArray<string>) => void),
  pasted: [] as Array<ReadonlyArray<string>>,
  // A paste whose images are still being read: it joins when a test settles it.
  holdPaste: false,
  settlePaste: null as null | (() => void),
  discarded: [] as Array<ReadonlyArray<string>>,
}));
// What the chat's composer can do now; each composer test resets it with setupComposer().
const composer = vi.hoisted(() => ({
  canSend: true,
  canType: null as boolean | null,
  support: { maxUploadBytes: null } as null | { maxUploadBytes: number | null },
  alert: vi.fn(),
}));
export type LayoutHandler = (event: { nativeEvent: { layout: { height: number } } }) => void;
const layouts = vi.hoisted(() => new Map<string, LayoutHandler>());
// A View's touch handlers by testID (the chat feed's tap-to-dismiss), called as React Native would.
export type TouchHandler = (event: { nativeEvent: { pageX: number; pageY: number } }) => void;
export interface TouchHandlers {
  readonly onTouchStart?: TouchHandler;
  readonly onTouchMove?: TouchHandler;
  readonly onTouchEnd?: TouchHandler;
  readonly onTouchCancel?: TouchHandler;
}
const touches = vi.hoisted(() => new Map<string, TouchHandlers>());
// The message box's native editor handle and React Native's Keyboard, as spies.
const keyboard = vi.hoisted(() => ({
  dismiss: vi.fn(),
  editor: { focus: vi.fn(), blur: vi.fn(), setSelection: vi.fn() },
}));
const a11y = vi.hoisted(() => ({ announce: vi.fn(), focus: vi.fn() }));
// The app's state as React Native reports it, and whether the screen has navigation focus; a route
// test moves them as the system would.
const device = vi.hoisted(() => {
  const listeners = new Set<(next: string) => void>();
  return {
    focused: true,
    appState: "active" as "active" | "inactive" | "background",
    listeners,
    setAppState(next: "active" | "inactive" | "background") {
      device.appState = next;
      for (const listener of listeners) listener(next);
    },
  };
});

vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({
    themeAppearance: appearance.mode,
    appearance: { baseFontSize: appearance.baseFontSize },
    themeVariables: { "--color-composer-panel": "#1C1C1E", "--color-foreground": "#FFFFFF" },
  }),
}));
// The composer's glass pill (shared with a coding thread's composer), as a box the tests can find.
vi.mock("../threads/ComposerSurface", () => ({
  ComposerSurface: (props: { children?: ReactNode; style?: unknown }) => (
    <div data-testid="goat-bot-composer-surface" data-style={JSON.stringify(props.style)}>
      {props.children}
    </div>
  ),
}));
// The coding composer's native editor (the bot's message box), as an input the tests can type into.
// Its Return setting reads the app's preferences: none saved here.
vi.mock("../../state/preferences", async () => {
  const { AsyncResult, Atom } = await import("effect/reactivity");
  return { mobilePreferencesAtom: Atom.make(AsyncResult.success({})) };
});
vi.mock("../../native/GoatComposerEditor", async () => {
  const { useImperativeHandle } = await import("react");
  return {
    ComposerEditor: (props: ComposerEditorProps) => {
      list.editorRender();
      picker.paste = props.onPasteImages ?? null;
      // The editor's handle, so a test sees the chat focus or blur the message box.
      useImperativeHandle(props.ref, () => keyboard.editor);
      return (
        <input
          aria-label={
            props.placeholder?.startsWith("Message ") ? "Message GOAT Bot" : props.placeholder
          }
          data-style={JSON.stringify(props.textStyle)}
          data-replace-revision={props.replaceRevision}
          data-replace-keeps-typing={String(props.replaceKeepsTyping === true)}
          value={props.value}
          readOnly={props.readOnly === true || props.editable === false}
          onChange={(event) => props.onChangeText(event.currentTarget.value)}
          onFocus={props.onFocus}
          onBlur={props.onBlur}
        />
      );
    },
  };
});
vi.mock("react-native", () => ({
  StyleSheet: { hairlineWidth: 1 },
  I18nManager: { isRTL: false },
  BackHandler: {
    addEventListener: (_event: string, listener: () => boolean) => {
      backHandlers.add(listener);
      return { remove: () => backHandlers.delete(listener) };
    },
  },
  Keyboard: { dismiss: keyboard.dismiss },
  View: ({
    children,
    style,
    className,
    testID,
    onLayout,
    onTouchStart,
    onTouchMove,
    onTouchEnd,
    onTouchCancel,
    accessibilityLiveRegion,
    accessibilityLabel,
    accessibilityRole,
    ref,
  }: {
    children?: ReactNode;
    style?: unknown;
    className?: string;
    testID?: string;
    onLayout?: LayoutHandler;
    accessibilityLiveRegion?: string;
    accessibilityLabel?: string;
    accessibilityRole?: string;
    ref?: import("react").Ref<HTMLDivElement>;
  } & TouchHandlers) => {
    if (testID && onLayout) layouts.set(testID, onLayout);
    if (testID && (onTouchStart || onTouchMove || onTouchEnd || onTouchCancel))
      touches.set(testID, { onTouchStart, onTouchMove, onTouchEnd, onTouchCancel });
    return (
      <div
        ref={ref}
        role={accessibilityRole}
        data-testid={testID}
        data-style={JSON.stringify(style)}
        data-class={className}
        data-live={accessibilityLiveRegion}
        aria-label={accessibilityLabel}
      >
        {children}
      </div>
    );
  },
  Text: (props: TextProps & { className?: string }) => (
    <span
      data-style={JSON.stringify(props.style)}
      data-class={props.className}
      aria-label={props.accessibilityLabel}
      data-lines={props.numberOfLines}
      data-ellipsis={props.ellipsizeMode}
    >
      {props.children}
    </span>
  ),
  Pressable: ({
    children,
    style,
    className,
    testID,
    accessibilityLabel,
    accessibilityHint,
    accessibilityState,
    disabled,
    onPress,
  }: {
    children?: ReactNode;
    style?: unknown;
    className?: string;
    testID?: string;
    accessibilityLabel?: string;
    accessibilityHint?: string;
    accessibilityState?: { expanded?: boolean };
    disabled?: boolean;
    onPress?: () => void;
  }) => (
    <button
      data-testid={testID}
      data-style={JSON.stringify(style)}
      data-class={className}
      aria-label={accessibilityLabel}
      aria-expanded={accessibilityState?.expanded}
      data-hint={accessibilityHint}
      disabled={disabled}
      onClick={onPress}
    >
      {children}
    </button>
  ),
  TextInput: ({
    style,
    value,
    onChangeText,
    accessibilityLabel,
    editable,
  }: {
    style?: unknown;
    value?: string;
    onChangeText?: (text: string) => void;
    accessibilityLabel?: string;
    editable?: boolean;
  }) => (
    <input
      // Every chat's message box answers to one label here; other fields keep their own.
      aria-label={
        accessibilityLabel === undefined || accessibilityLabel.startsWith("Message ")
          ? "Message GOAT Bot"
          : accessibilityLabel
      }
      data-style={JSON.stringify(style)}
      value={value ?? ""}
      readOnly={editable === false}
      onChange={(event) => onChangeText?.(event.currentTarget.value)}
    />
  ),
  Modal: (props: { visible?: boolean; children?: ReactNode }) =>
    props.visible ? <div role="dialog">{props.children}</div> : null,
  Image: (props: { accessibilityLabel?: string }) => <img alt={props.accessibilityLabel} />,
  ScrollView: (props: { children?: ReactNode }) => <div>{props.children}</div>,
  ActivityIndicator: () => null,
  Linking: { openSettings: async () => {} },
  Platform: { OS: "ios" },
  Alert: { alert: composer.alert },
  AccessibilityInfo: {
    announceForAccessibility: a11y.announce,
    setAccessibilityFocus: a11y.focus,
    addEventListener: () => ({ remove: () => {} }),
    isReduceMotionEnabled: async () => false,
  },
  AppState: {
    get currentState() {
      return device.appState;
    },
    addEventListener: (_type: "change", listener: (next: string) => void) => {
      device.listeners.add(listener);
      return { remove: () => device.listeners.delete(listener) };
    },
  },
  findNodeHandle: (node: unknown) => node ?? null,
  useWindowDimensions: () => ({ width: 393, height: 852, fontScale: 1 }),
}));
vi.mock("../../components/GoatWordmark", () => ({ GoatWordmark: () => null }));
vi.mock("../../components/ProviderIcon", () => ({ ProviderIcon: () => null }));
// The app-wide voice input (VoiceInputProvider) stands in, idle and available, as a mic to press.
vi.mock("../voice-input/useVoiceInputController", () => ({
  useVoiceInputController: () => ({
    isAvailable: true,
    state: { phase: "idle", error: null, errorAction: null },
    audioLevels: { value: [] },
    elapsedSeconds: 0,
    isBusy: false,
    freezesEditor: false,
    blocksSubmission: false,
    start: () => {},
    stop: () => {},
    cancel: () => {},
  }),
}));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
const models = vi.hoisted(() => ({
  main: null as null | Record<string, unknown>,
  member: null as null | Record<string, unknown>,
}));
vi.mock("./useMobileGoatBotModel", () => ({ useMobileGoatBotModelMenu: () => models.main }));
vi.mock("./useMobileGoatBotMemberModel", () => ({
  useMobileGoatBotMemberModelMenu: () => models.member,
}));
// The real model pill and the chat's + render; only the native menu they open stands in, as a box
// that keeps its style. A named menu also shows each action as a button "<menu>: <action>".
vi.mock("../../components/ui/Menu", () => ({
  Menu: (props: {
    children?: ReactNode;
    style?: unknown;
    accessibilityLabel?: string;
    actions?: ReadonlyArray<{ id: string; title: string }>;
    onPressAction?: (event: { nativeEvent: { event: string } }) => void;
  }) => (
    <div
      data-box={props.accessibilityLabel === undefined ? "model-menu" : "menu"}
      data-style={JSON.stringify(props.style ?? null)}
    >
      {props.children}
      {props.accessibilityLabel === undefined
        ? null
        : props.actions?.map((action) => (
            <button
              key={action.id}
              aria-label={`${props.accessibilityLabel}: ${action.title}`}
              onClick={() => props.onPressAction?.({ nativeEvent: { event: action.id } })}
            />
          ))}
    </div>
  ),
}));
vi.mock("../../lib/copyTextWithHaptic", () => ({ tryCopyTextWithHaptic: async () => true }));
// The native Markdown renderer cannot load under Vitest.
vi.mock("./GoatBotMarkdown", () => ({ GoatBotMarkdown: () => null }));
vi.mock("./GoatBotComposerAttachments", () => ({
  GoatBotAttachButton: (props: GoatBotAttachmentPickTarget & { disabled: boolean }) => {
    // A pick answers in the lifetime current when it lands, or in an ended one after unmount.
    picker.onPicked = (files) => props.onPicked(files, props.getLifetime() ?? AbortSignal.abort());
    return <button aria-label="Add attachment" disabled={props.disabled} />;
  },
  // The pick's contract at the native picker's edge: it holds the box from start to answer, and an
  // answer after its lifetime ended is released. GoatBotComposerAttachments.test pins the real one.
  goatBotAttachmentPick: (target: GoatBotAttachmentPickTarget) => {
    picker.onPicked = (files) =>
      target.onPicked(files, target.getLifetime() ?? AbortSignal.abort());
    return async (kind: "media" | "files" | "camera") => {
      const signal = target.getLifetime();
      if (!signal) return;
      picker.picks.push(kind);
      target.onIntake?.(1);
      picker.settle = (files) => {
        picker.settle = null;
        if (signal.aborted) {
          picker.release(files);
          return;
        }
        if (files.length > 0) target.onPicked(files, signal);
        target.onIntake?.(-1);
      };
    };
  },
  // A paste's contract at the native converter's edge: each pasted image becomes one image file
  // of the message, taken in the lifetime current when it lands.
  goatBotAttachmentPaste: (target: GoatBotAttachmentPickTarget) => async (uris: ReadonlyArray<string>) => {
    const signal = target.getLifetime();
    if (!signal || uris.length === 0) return;
    picker.pasted.push(uris);
    target.onIntake?.(1);
    const settle = () => {
      picker.settlePaste = null;
      target.onPicked(
        uris.map((uri, index) => ({
          id: `pasted-${picker.pasted.length}-${index}`,
          type: "image" as const,
          name: "pasted-image.png",
          mimeType: "image/png",
          sizeBytes: 4,
          dataUrl: `data:image/png;base64,${uri.length}`,
          previewUri: `data:image/png;base64,${uri.length}`,
        })) as unknown as ReadonlyArray<DraftComposerAttachment>,
        signal,
      );
      target.onIntake?.(-1);
    };
    if (picker.holdPaste) picker.settlePaste = settle;
    else settle();
  },
  discardGoatBotPaste: (uris: ReadonlyArray<string>) => {
    picker.discarded.push(uris);
  },
  GoatBotAttachmentStrip: (props: { attachments: ReadonlyArray<unknown> }) =>
    props.attachments.length > 0 ? (
      <div aria-label="Attachments" data-count={props.attachments.length} />
    ) : null,
  releaseGoatBotAttachments: picker.release,
}));
vi.mock("@legendapp/list/react-native", async () => {
  const { memo } = await import("react");
  type Render = ((item: { item: GoatBotRow }) => ReactNode) | undefined;
  // Like LegendList, a mounted row draws again only when its item or extraData changes.
  const Row = memo(
    (props: { item: GoatBotRow; extra: unknown; render: Render }) => {
      list.rowRender(props.item.id);
      return <div data-row={props.item.id}>{props.render?.({ item: props.item })}</div>;
    },
    (before, after) => before.item === after.item && before.extra === after.extra,
  );
  return {
    LegendList: (props: {
      data?: GoatBotRow[];
      renderItem?: Render;
      extraData?: unknown;
      ListEmptyComponent?: ReactNode;
      ListFooterComponent?: ReactNode;
      ref?: { current: unknown };
      refreshing?: boolean;
      onRefresh?: () => void;
    }) => {
      list.props = props;
      if (props.ref)
        props.ref.current = { scrollToIndex: list.scrollToIndex, scrollToEnd: list.scrollToEnd };
      return (
        <>
          {/* The native refresh control's spinner, drawn while a pull runs. */}
          {props.refreshing ? <span role="progressbar">Refreshing</span> : null}
          {props.data?.length ? null : props.ListEmptyComponent}
          {props.data?.map((item) =>
            list.unmounted.has(item.id) ? null : (
              <Row key={item.id} item={item} extra={props.extraData} render={props.renderItem} />
            ),
          )}
          {props.ListFooterComponent}
        </>
      );
    },
  };
});
vi.mock("@react-navigation/elements", async () => ({
  HeaderHeightContext: (await import("react")).createContext<number | undefined>(undefined),
}));
vi.mock("@react-navigation/native", () => ({
  useIsFocused: () => device.focused,
  useNavigation: () => ({
    dispatch: navigation.dispatch,
    navigate: navigation.navigate,
    canGoBack: navigation.canGoBack,
    goBack: navigation.goBack,
  }),
  useRoute: () => ({ key: "goat-bot" }), // The chat alone on its stack.
  useNavigationState: <T,>(select: (s: object) => T) => select({ routes: [{ key: "goat-bot", name: "GoatBot" }] }),
  StackActions: { push: (name: string, params: object) => ({ name, params }) },
}));
vi.mock("react-native-reanimated", () => {
  // Entering and leaving animations chain their settings; the tests draw their end state.
  const chain: Record<string, unknown> = {};
  for (const key of ["delay", "duration", "reduceMotion"]) chain[key] = () => chain;
  const easing = (value: unknown) => value;
  return {
    default: { View: (props: { children?: unknown }) => props.children },
    Easing: { out: easing, inOut: easing, cubic: easing, quad: easing },
    useAnimatedStyle: (style: () => object) => style(),
    useSharedValue: <T,>(initial: T) => {
      const shared = { value: initial, set: (next: T) => void (shared.value = next) };
      return shared;
    },
    withTiming: <T,>(target: T) => target,
    withSequence: <T,>(...values: T[]) => values[0],
    withRepeat: <T,>(target: T) => target,
    cancelAnimation: () => {},
    runOnJS:
      <A extends unknown[]>(fn: (...args: A) => void) =>
      (...args: A) =>
        fn(...args),
    useReducedMotion: () => false,
    ReduceMotion: { System: "system" },
    FadeIn: chain,
    FadeOut: chain,
  };
});
vi.mock("react-native-keyboard-controller", () => ({
  KeyboardAvoidingView: ({ children, behavior, onLayout }: { children: ReactNode; behavior?: string; onLayout?: LayoutHandler }) => {
    if (onLayout) layouts.set("goat-bot-kav", onLayout);
    return (
      <div data-testid="goat-bot-kav" data-behavior={behavior}>
        {children}
      </div>
    );
  },
  useReanimatedKeyboardAnimation: () => ({ progress: { value: 0 } }),
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ bottom: 0, top: 0 }),
}));
vi.mock("../../native/NativeScrollViewMarker", () => ({ NativeScrollView: () => null }));
// A custom avatar loads over the Pen HTTP tunnel, whose module graph loads Expo's native runtime.
vi.mock("./useMobileBotAvatarUri", () => ({ useMobileBotAvatarUri: () => null }));
vi.mock("../settings/SettingsMemoryEntryPoints", () => ({ MemoryReportLink: () => null }));
vi.mock("../workspace/useSelectWorkspaceDetail", () => ({
  startOpeningDetail: vi.fn(),
  useSelectWorkspaceDetail: () => workspaceDetail.select,
}));
vi.mock("../../state/use-remote-environment-registry", () => ({
  useRemoteConnectionStatus: () => ({
    connectedEnvironments: remote.connected.map((environmentId) => ({
      environmentId,
      connectionState: "connected",
    })),
  }),
  useRemoteEnvironmentConnected: (environmentId: string | null) =>
    environmentId !== null && remote.connected.includes(environmentId),
}));
// S5c-C2: the bot model policy dock reads the session's goat2 methods, stubbed here; GoatBotScreen.modelDock.test
// sets globalThis.__goatBotRealModelPolicy (in vi.hoisted) to drive the real hook with its own reads mocked.
vi.mock("./useGoatBotScreenModelPolicy", async (importOriginal) =>
  (globalThis as { __goatBotRealModelPolicy?: boolean }).__goatBotRealModelPolicy
    ? await importOriginal()
    : { useGoatBotScreenModelPolicy: () => ({ dock: null, holdsDraft: false, replacesBanner: false, captions: new Map(), locale: "en" }) },
);
// What the box suggests for $ / @ / /: none unless a test sets triggers.sources.
const triggers = vi.hoisted(() => ({ sources: null as GoatBotTriggerSources | null }));
vi.mock("./useGoatBotTriggerSources", () => ({
  useGoatBotTriggerSources: (input?: { bots?: GoatBotTriggerSources["bots"] }) =>
    triggers.sources === null
      ? null
      : {
          ...triggers.sources,
          ...(triggers.sources.bots === undefined && input?.bots ? { bots: input.bots } : {}),
        },
}));
vi.mock("./useMobileGoatBotHomeSettings", () => ({
  useMobileGoatBotHomeSettings: () => ({
    moveTarget: screenSession.moveTarget,
    failoverTarget: screenSession.switchTarget,
    switchBotComputer: screenSession.switchBotComputer,
    error: null,
    busy: false,
    changeHome: () => {},
  }),
}));
vi.mock("./useMobileGoatBotSession", () => ({
  useMobileGoatBotSession: (visible: boolean, taskId?: string | null, ...rest: unknown[]) => {
    screenSession.requestedTaskId = taskId;
    const behindOwnSheet = !visible && (rest[4] as { coveringOwner?: string } | null)?.coveringOwner === screenSession.settingsOwnerId;
    screenSession.shownArgs.push(visible || behindOwnSheet);
    return {
      ...screenSession,
      behindOwnSheet,
      rows: visible || behindOwnSheet || !screenSession.releasesWhenHidden ? screenSession.rows : [],
      canSend: composer.canSend,
      canType: composer.canType ?? composer.canSend,
      attachmentSupport: composer.support,
      onSend: screenSession.send,
      onAnswer: screenSession.answer,
      onRetryInput: () => {},
      onDiscardInput: screenSession.discardInput,
      onRetryAvailability: screenSession.retryAvailability,
      replyingSince: null,
      streamingReplyIds: new Set<string>(),
      streamingReplySources: new Map<string, string>(),
      historyEnvironmentId: screenSession.environmentId,
      sendEnvironmentId:
        screenSession.sending === undefined
          ? screenSession.environmentId
          : (screenSession.sending?.environmentId ?? null),
      sendThreadId:
        screenSession.sending === undefined
          ? screenSession.threadId
          : (screenSession.sending?.threadId ?? null),
    };
  },
}));

export const props = {
  canSend: true,
  onSend: () => true,
  onRetry: () => {},
  onSelectThread: () => {},
};
export const bot: Extract<GoatBotRow, { kind: "bot" }> = {
  kind: "bot",
  id: "bot",
  text: "Could not continue",
  createdAt: "2026-10-12T09:40:00Z",
  tone: "failure",
  proactive: false,
  replyTo: null,
  options: ["Try again"],
  firstInGroup: true,
  groupPosition: "single",
};

export function setupComposer() {
  composer.canSend = true;
  composer.canType = null;
  composer.support = { maxUploadBytes: null };
  composer.alert.mockClear();
  picker.onPicked = null;
  picker.picks = [];
  picker.settle = null;
  picker.paste = null;
  picker.pasted = [];
  picker.holdPaste = false;
  picker.settlePaste = null;
  picker.discarded = [];
  picker.release.mockClear();
}

/** Resets the bot computer's connection, navigation and reachable remote computers. */
export function setupTaskNavigation() {
  screenSession.homeConnected = true;
  screenSession.homeListsWork = true;
  screenSession.historyFailed = false;
  screenSession.supportsTaskThreads = false;
  screenSession.rows = [];
  navigation.dispatch.mockReset();
  remote.connected = [];
}

export async function typeInto(container: HTMLElement, value: string) {
  const input = container.querySelector<HTMLInputElement>('[aria-label="Message GOAT Bot"]');
  // A person cannot type into a read-only box, so neither can a test.
  if (input?.readOnly) throw new Error("The message box is read-only.");
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, value);
    input?.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

export async function render(element: ReactNode) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => root.render(element));
  return {
    container,
    rerender: async (next: ReactNode) => {
      await act(async () => root.render(next));
    },
    unmount: async () => {
      await act(async () => root.unmount());
      container.remove();
    },
  };
}

export {
  a11y,
  backHandlers,
  triggers,
  appearance,
  botEditing,
  chatFiles,
  composer,
  device,
  keyboard,
  layouts,
  list,
  models,
  navigation,
  picker,
  remote,
  screenSession,
  threadReads,
  touches,
  workspaceDetail,
};
