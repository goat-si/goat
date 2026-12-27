import { useAtomValue } from "@effect/atom-react";
import {
  type KeybindingCommand,
  type KeybindingShortcut,
  MODEL_PICKER_JUMP_KEYBINDING_COMMANDS,
  type ScopedThreadRef,
  THREAD_JUMP_KEYBINDING_COMMANDS,
  BOT_JUMP_KEYBINDING_COMMANDS,
  RAIL_JUMP_KEYBINDING_COMMANDS,
} from "@goat2/contracts";
import { ARTIFACT_IFRAME_PERMISSIONS_POLICY } from "@goat2/client";
import {
  type GoatVizErrorMessage,
  type HtmlRenderShortcut,
  GOAT_VIZ_HANDSHAKE_TYPE,
  goatVizThemeMessage,
  htmlRenderShortcutsMessages,
  htmlRenderThemeFragment,
  htmlRenderThemeMessage,
  htmlRenderResult,
  readGoatVizError,
  readGoatVizOpenLink,
  readHtmlRenderContentHeight,
  readHtmlRenderImageRequest,
  readHtmlRenderKeyDown,
  readHtmlRenderLinkRequest,
} from "@goat2/client/html-render";
import {
  isMacPlatform,
  matchesKeybindingShortcut,
  normalizeEventKey,
} from "@goat2/client/runtime/shared/keybindings";
import {
  type ReactNode,
  lazy,
  Suspense,
  useEffect,
  useEffectEvent,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { DocumentViewerFrame } from "~/docViewer/DocumentViewerFrame";
import { FileSurfaceLoading } from "./fileSurfaceChrome";

import { useOpenLink } from "~/browser/useOpenLink";
import { ExpandedImageDialog } from "~/deferredExpandedImageDialog.ts";
import type { ExpandedImagePreview } from "~/components/chat/ExpandedImagePreview";
import {
  confirmLiveVisualExternalLink,
  currentHostOrigin,
  reportLiveVisualOpenLinkFailure,
  resolveSafeLiveVisualLink,
} from "~/lib/liveVisual/liveVisualLinkGuard";
import { useWindowFileDragActive } from "../../hooks/useWindowFileDragActive";
import {
  isEnvironmentUrlUnreachableError,
  openEnvironmentUrlExternally,
} from "~/browser/openEnvironmentUrl";
import { useHtmlRenderTheme } from "~/hooks/useHtmlRenderTheme";
import { shortcutConflictKey } from "~/keybindings";
import { useOpenChangeRequestLink } from "~/forge/openPullRequestLink";
import { useLatestRef } from "~/lib/useLatest";
import { readLocalApi } from "~/localApi";
import { useWebT } from "~/timeline/webI18n";
import { cn } from "~/lib/utils";
import { primaryServerKeybindingsAtom, serverEnvironment } from "~/state/server";

import type { PdfReadingPosition } from "./pdf/usePdfViewState";

const PdfFilePreview = lazy(() => import("./pdf/PdfFilePreview"));

/**
 * The page reports the keys, and a page script can report any key it likes,
 * so only commands that change what the reader sees are here, never one that
 * changes a thread.
 */
const HTML_RENDER_SHORTCUT_COMMANDS: ReadonlySet<KeybindingCommand> = new Set([
  "commandPalette.toggle",
  "filePicker.toggle",
  "projectSearch.toggle",
  "chat.find",
  // The three Find commands share Cmd/Ctrl+F.
  "files.find",
  "preview.find",
  "sidebar.toggle",
  "rightPanel.toggle",
  "rightPanel.toggleMaximized",
  "threadPanel.toggle",
  "terminal.toggle",
  "preview.toggle",
  "navigation.back",
  "navigation.forward",
  "thread.previous",
  "thread.next",
  "bot.previous",
  "bot.next",
  ...BOT_JUMP_KEYBINDING_COMMANDS,
  ...RAIL_JUMP_KEYBINDING_COMMANDS,
  ...THREAD_JUMP_KEYBINDING_COMMANDS,
  ...MODEL_PICKER_JUMP_KEYBINDING_COMMANDS,
]);

export const isPdfPreviewFile = (path: string): boolean =>
  /\.pdf$/i.test(path.split(/[?#]/, 1)[0] ?? "");

interface HtmlRenderDocumentIdentity {
  readonly filePath: string | undefined;
  readonly documentId: string | undefined;
  readonly src: string;
  readonly environmentId: ScopedThreadRef["environmentId"] | undefined;
  readonly threadId: ScopedThreadRef["threadId"] | undefined;
}

function sameDocumentIdentity(
  left: HtmlRenderDocumentIdentity,
  right: HtmlRenderDocumentIdentity,
): boolean {
  return (
    left.filePath === right.filePath &&
    left.documentId === right.documentId &&
    left.src === right.src &&
    left.environmentId === right.environmentId &&
    left.threadId === right.threadId
  );
}

/**
 * Renders an HTML or PDF document from its URL. A document from disk or an attachment goes to the zero-exfiltration
 * viewer (DocumentViewerFrame): shown, never run, and nothing it names is fetched. An agent's HTML render runs its own
 * script in a sandboxed frame with an opaque origin and wears the app theme. PDFs are rendered on demand by GOAT's
 * PDF.js viewer without an unsandboxed frame.
 */
export function BrowserDocumentFrame(props: {
  readonly src: string;
  readonly title: string;
  readonly pdf: boolean;
  readonly trailingAction?: ReactNode;
  readonly onRetry?: (() => Promise<string | null>) | undefined;
  readonly htmlRender?: boolean;
  readonly threadRef?: ScopedThreadRef | undefined;
  /** Stable resource identity and revision; defaults to src for callers that reload on URL changes. */
  readonly documentKey?: string | undefined;
  readonly documentId?: string | undefined;
  readonly filePath?: string | undefined;
  readonly pdfViewState?: PdfReadingPosition | undefined;
}) {
  const key = props.documentKey ?? props.src;
  return props.pdf ? (
    <Suspense fallback={<FileSurfaceLoading action={props.trailingAction} />}>
      <PdfFilePreview
        trailingAction={props.trailingAction}
        key={props.documentId ?? key}
        revision={key}
        documentId={props.documentId}
        viewState={props.pdfViewState}
        src={props.src}
        title={props.title}
        onRetry={props.onRetry}
        threadRef={props.threadRef}
      />
    </Suspense>
  ) : props.htmlRender ? (
    <HtmlRenderDocument
      key={key}
      src={props.src}
      title={props.title}
      threadRef={props.threadRef}
      documentId={props.documentId ?? props.documentKey}
      filePath={props.filePath}
      className="min-h-0 flex-1"
    />
  ) : (
    <DocumentViewerFrame
      key={key}
      src={props.src}
      title={props.title}
      threadRef={props.threadRef}
      onRetry={props.onRetry}
    />
  );
}

/** Keep the initial URL while mounted; re-signing must not reload the page. */
export function HtmlRenderDocument(props: {
  readonly src: string;
  readonly title: string;
  readonly className?: string;
  readonly threadRef?: ScopedThreadRef | undefined;
  readonly documentId?: string | undefined;
  readonly filePath?: string | undefined;
  readonly onContentHeight?: (height: number) => void;
  readonly onRuntimeError?: ((error: GoatVizErrorMessage) => void) | undefined;
  /** Reports fullscreen changes so virtualized rows can stay mounted. */
  readonly onFullscreenChange?: ((fullscreen: boolean) => void) | undefined;
}) {
  const t = useWebT();
  const theme = useHtmlRenderTheme();
  const isDraggingFiles = useWindowFileDragActive();
  const frameRef = useRef<HTMLIFrameElement>(null);
  const portRef = useRef<MessagePort | null>(null);
  const loadCountRef = useRef(0);
  const revokedRef = useRef(false);
  const confirmingLinkRef = useRef(false);
  const mountedRef = useRef(true);
  const latestDocIdentityRef = useLatestRef<HtmlRenderDocumentIdentity>({
    filePath: props.filePath,
    documentId: props.documentId,
    src: props.src,
    environmentId: props.threadRef?.environmentId,
    threadId: props.threadRef?.threadId,
  });
  const [src] = useState(() => `${props.src.split("#", 1)[0]}${htmlRenderThemeFragment(theme)}`);
  const [loaded, setLoaded] = useState(false);
  const [revoked, setRevoked] = useState(false);
  const [expandedImage, setExpandedImage] = useState<ExpandedImagePreview | null>(null);
  const postTheme = () => {
    if (revokedRef.current) return;
    const port = portRef.current;
    if (!port) return;
    port.postMessage(htmlRenderThemeMessage(theme));
    port.postMessage(goatVizThemeMessage(theme));
  };
  useEffect(postTheme, [theme]);
  const keybindings = useAtomValue(primaryServerKeybindingsAtom);
  const environmentKeybindings = useAtomValue(
    serverEnvironment.keybindingsAtom(props.threadRef?.environmentId ?? null),
  );
  // Replay only Cmd/Ctrl chords exclusive to allowed commands regardless of when; live resolution could
  // otherwise type in the composer.
  const mac = isMacPlatform(navigator.platform);
  const resolve = (shortcut: KeybindingShortcut): HtmlRenderShortcut => ({
    key: shortcut.key,
    metaKey: shortcut.metaKey || (shortcut.modKey && mac),
    ctrlKey: shortcut.ctrlKey || (shortcut.modKey && !mac),
    shiftKey: shortcut.shiftKey,
    altKey: shortcut.altKey,
  });
  const blocked = [...keybindings, ...(environmentKeybindings ?? [])]
    .filter((binding) => !HTML_RENDER_SHORTCUT_COMMANDS.has(binding.command))
    .map((binding) => resolve(binding.shortcut));
  const shortcutsByKey = new Map<string, HtmlRenderShortcut>();
  for (const { command, shortcut } of keybindings) {
    if (
      HTML_RENDER_SHORTCUT_COMMANDS.has(command) &&
      (shortcut.metaKey || shortcut.ctrlKey || shortcut.modKey)
    ) {
      shortcutsByKey.set(shortcutConflictKey(shortcut), resolve(shortcut));
    }
  }
  const shortcuts = [...shortcutsByKey.values()];
  const postShortcuts = () => {
    if (revokedRef.current) return;
    const port = portRef.current;
    if (!port) return;
    for (const message of htmlRenderShortcutsMessages(shortcuts, blocked))
      port.postMessage(message);
  };
  useEffect(postShortcuts, [blocked, shortcuts]);
  // Pages can forge key/code pairs; reject pairs matching other bindings and require named keys to match the
  // shortcut.
  const isShortcut = useEffectEvent(
    (key: NonNullable<ReturnType<typeof readHtmlRenderKeyDown>>) => {
      const matches = (shortcut: HtmlRenderShortcut) =>
        matchesKeybindingShortcut(key, { ...shortcut, modKey: false }, navigator.platform);
      const allowed = shortcuts.filter(matches);
      return (
        allowed.length > 0 &&
        !blocked.some(matches) &&
        (key.key.length === 1 ||
          key.key === "Dead" ||
          allowed.some((shortcut) => shortcut.key === normalizeEventKey(key.key)))
      );
    },
  );
  const openChangeRequestLink = useOpenChangeRequestLink(props.threadRef);
  const openLink = useOpenLink(props.threadRef);
  const open = useEffectEvent(
    (
      url: string,
      modifiers: { metaKey: boolean; ctrlKey: boolean },
      onConfirmed?: () => void,
    ) => {
      const safeHref = resolveSafeLiveVisualLink(url);
      if (safeHref === undefined || confirmingLinkRef.current) return;
      const requestDocIdentity = latestDocIdentityRef.current;
      const requestThreadRef = props.threadRef;
      const openModifiers = { metaKey: modifiers.metaKey, ctrlKey: modifiers.ctrlKey };
      const reportOpenFailure = (cause: unknown) =>
        reportLiveVisualOpenLinkFailure(
          cause,
          t("chat.visualOpenFailed"),
          isEnvironmentUrlUnreachableError,
        );
      confirmingLinkRef.current = true;
      const localApi = readLocalApi();
      void confirmLiveVisualExternalLink(
        safeHref,
        t("browser.permissions.openExternal"),
        localApi ? (message, options) => localApi.dialogs.confirm(message, options) : undefined,
      )
        .then((confirmed) => {
          if (
            !confirmed ||
            !mountedRef.current ||
            revokedRef.current ||
            !sameDocumentIdentity(latestDocIdentityRef.current, requestDocIdentity)
          ) {
            return;
          }
          onConfirmed?.();
          if (openModifiers.metaKey || openModifiers.ctrlKey) {
            void (
              requestThreadRef
                ? openEnvironmentUrlExternally(requestThreadRef.environmentId, safeHref)
                : readLocalApi()?.shell.openExternal(safeHref)
            )?.catch(reportOpenFailure);
            return;
          }
          if (
            requestThreadRef !== undefined &&
            openChangeRequestLink(
              { ...openModifiers, preventDefault: () => undefined, stopPropagation: () => undefined },
              safeHref,
              undefined,
              requestThreadRef.environmentId,
            )
          ) {
            return;
          }
          void openLink(safeHref, { event: openModifiers }).catch(reportOpenFailure);
        })
        .finally(() => {
          confirmingLinkRef.current = false;
        });
    },
  );
  const { onFullscreenChange } = props;
  useEffect(() => {
    if (expandedImage === null) return;
    onFullscreenChange?.(true);
    return () => onFullscreenChange?.(false);
  }, [expandedImage, onFullscreenChange]);
  // Links, keys and images require frame focus and recent reader activity: a page can take
  // focus by script, so this blocks opens on load, though not a page that waits for the
  // reader's next input.
  const onFrameMessage = useEffectEvent((frame: HTMLIFrameElement, event: MessageEvent) => {
    if (revokedRef.current) return;
    const height = readHtmlRenderContentHeight(event.data);
    if (height !== undefined) {
      props.onContentHeight?.(height);
      return;
    }
    const runtimeError = readGoatVizError(event.data);
    if (runtimeError !== undefined) {
      props.onRuntimeError?.(runtimeError);
      return;
    }
    if (
      document.activeElement !== frame ||
      typeof navigator === "undefined" ||
      navigator.userActivation?.isActive !== true
    ) {
      return;
    }
    const linkOptions = { currentOrigin: currentHostOrigin() ?? null };
    const goatLink = readGoatVizOpenLink(event.data, linkOptions);
    if (goatLink !== undefined) {
      open(goatLink.href, goatLink);
      return;
    }
    const linkRequest = readHtmlRenderLinkRequest(event.data, linkOptions);
    if (linkRequest !== undefined) {
      open(linkRequest.url, linkRequest, () => {
        if (revokedRef.current || frameRef.current !== frame) return;
        const resultMsg = htmlRenderResult(linkRequest.id);
        if (portRef.current !== null) {
          portRef.current.postMessage(resultMsg);
        } else {
          frame.contentWindow?.postMessage(resultMsg, "*");
        }
      });
      return;
    }
    const key = readHtmlRenderKeyDown(event.data);
    if (key !== undefined) {
      if (isShortcut(key)) {
        frame.dispatchEvent(
          new KeyboardEvent("keydown", { ...key, bubbles: true, cancelable: true }),
        );
      }
      return;
    }
    const imageRequest = readHtmlRenderImageRequest(event.data);
    if (imageRequest !== undefined) {
      setExpandedImage({ images: [...imageRequest.images], index: imageRequest.index });
    }
  });
  // Attach at commit because a fast page may post its initial height before passive effects run.
  useLayoutEffect(() => {
    mountedRef.current = true;
    const frame = frameRef.current;
    if (frame === null) {
      return () => {
        mountedRef.current = false;
        portRef.current?.close();
        portRef.current = null;
      };
    }
    const onMessage = (event: MessageEvent) => {
      if (
        !revokedRef.current &&
        frame.contentWindow !== null &&
        event.source === frame.contentWindow &&
        event.origin === "null"
      ) {
        onFrameMessage(frame, event);
      }
    };
    window.addEventListener("message", onMessage);
    return () => {
      mountedRef.current = false;
      window.removeEventListener("message", onMessage);
      portRef.current?.close();
      portRef.current = null;
    };
  }, []);
  const handleFrameLoad = () => {
    const frame = frameRef.current;
    if (!frame) return;
    loadCountRef.current += 1;
    if (loadCountRef.current > 1) {
      revokedRef.current = true;
      portRef.current?.close();
      portRef.current = null;
      setRevoked(true);
      props.onRuntimeError?.({
        type: "goat/error",
        kind: "runtime",
        message: t("chat.visualNavigationBlocked"),
      });
      return;
    }
    setLoaded(true);
    if (typeof MessageChannel !== "undefined") {
      portRef.current?.close();
      const channel = new MessageChannel();
      const port1 = channel.port1;
      port1.addEventListener("message", (event) => onFrameMessage(frame, event));
      port1.start();
      portRef.current = port1;
      const initPayload = { type: GOAT_VIZ_HANDSHAKE_TYPE, theme: goatVizThemeMessage(theme) };
      try {
        frame.contentWindow?.postMessage(initPayload, "*", [channel.port2]);
      } catch {
        frame.contentWindow?.postMessage(initPayload, "*");
      }
      postShortcuts();
    }
  };
  const allowAttr = ARTIFACT_IFRAME_PERMISSIONS_POLICY.replace("fullscreen 'none'", "fullscreen");
  return (
    <>
      {revoked ? (
        <div
          role="alert"
          data-html-render-revoked="true"
          className={cn(
            "flex items-center justify-center rounded-[var(--radius)] border border-border bg-muted/40 px-4 py-6 text-center text-xs text-muted-foreground",
            props.className,
          )}
        >
          {t("chat.visualNavigationBlocked")}
        </div>
      ) : (
        <iframe
          ref={frameRef}
          src={src}
          title={props.title}
          // Opaque origin keeps the page out of the app's session.
          sandbox="allow-scripts allow-forms"
          referrerPolicy="no-referrer"
          // Deny-all baseline except fullscreen so a page's video or image viewer can take the screen.
          allow={allowAttr}
          loading="lazy"
          onLoad={handleFrameLoad}
          // Match the blank document's scheme to avoid dark-mode white flashes, then follow the app after load.
          className={cn("border-0 scheme-light", props.className)}
          style={{
            ...(loaded ? { colorScheme: theme.appearance } : {}),
            pointerEvents: isDraggingFiles ? "none" : "auto",
          }}
        />
      )}
      {expandedImage !== null ? (
        <ExpandedImageDialog preview={expandedImage} onClose={() => setExpandedImage(null)} />
      ) : null}
    </>
  );
}
