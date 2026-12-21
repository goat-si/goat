import { useSyncExternalStore } from "react";
import { CircleAlertIcon, SquareIcon, VolumeIcon, VolumeOffIcon } from "../components/solar/index.tsx";
import { Button } from "../components/ui/button.tsx";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip.tsx";
import { useWebLocale, useWebT } from "../i18n/index.ts";
import { observeVisibleAnimation } from "../lib/visibleAnimation.ts";
import { markdownToSpokenText } from "./markdownToSpeech.ts";
import { defaultReadAloudManager, type ReadAloudManager } from "./readAloudManager.ts";
import "./readAloud.css";

/** Subscribes to whether `messageId` is actively speaking (returns primitive boolean so unrelated rows bail out). */
export function useIsReadAloudActive(
  messageId: string,
  scopeKey: string,
  manager: ReadAloudManager = defaultReadAloudManager,
): boolean {
  return useSyncExternalStore(
    (listener) => manager.subscribe(scopeKey, listener),
    () => {
      const snap = manager.getSnapshot();
      return snap.status === "speaking" && snap.activeId === messageId;
    },
    () => false,
  );
}

function useReadAloudButtonStatus(
  messageId: string,
  scopeKey: string,
  manager: ReadAloudManager = defaultReadAloudManager,
): "idle" | "speaking" | "error" {
  return useSyncExternalStore(
    (listener) => manager.subscribe(scopeKey, listener),
    () => {
      const snap = manager.getSnapshot();
      if (snap.status === "speaking" && snap.activeId === messageId) return "speaking";
      if (snap.errorId === messageId) return "error";
      return "idle";
    },
    () => "idle",
  );
}

export function ReadAloudButton({
  messageId,
  scopeKey,
  text,
  streaming,
  visible = true,
  manager = defaultReadAloudManager,
}: {
  readonly messageId: string;
  readonly scopeKey: string;
  readonly text: string;
  readonly streaming: boolean;
  readonly visible?: boolean;
  readonly manager?: ReadAloudManager;
}) {
  const t = useWebT();
  const locale = useWebLocale();
  const status = useReadAloudButtonStatus(messageId, scopeKey, manager);

  if (!visible || streaming) return null;

  const codeBlockSummary = (language: string | null) =>
    language
      ? t("chat.readAloudCodeBlockLang", { language })
      : t("chat.readAloudCodeBlock");

  const hasSpeakableText = markdownToSpokenText(text, { codeBlockSummary }).length > 0;
  if (!hasSpeakableText) return null;

  const supported = manager.isSupported();
  const isSpeaking = status === "speaking";
  const state = !supported ? "unavailable" : status;
  const tooltipText =
    state === "unavailable"
      ? t("chat.readAloudUnavailable")
      : state === "speaking"
        ? t("chat.readAloudStop")
        : state === "error"
          ? t("chat.readAloudError")
          : t("chat.readAloud");

  const handleClick = () => {
    if (!supported) return;
    manager.toggle(messageId, text, {
      locale,
      scopeKey,
      codeBlockSummary,
    });
  };

  return (
    <>
      <Tooltip>
        <TooltipTrigger
          render={
            <Button
              type="button"
              size="xs"
              variant="ghost-muted"
              className="read-aloud-btn gap-1"
              aria-label={t("chat.readAloud")}
              aria-pressed={supported ? isSpeaking : undefined}
              aria-disabled={supported ? undefined : "true"}
              data-read-aloud-button=""
              data-read-aloud-state={state}
              onClick={handleClick}
            />
          }
        >
          {state === "unavailable" ? (
            <VolumeOffIcon className="size-3" />
          ) : state === "speaking" ? (
            <>
              {/* The bars inherit the wave's --visible-animation-state, so one observer runs all three. */}
              <span ref={observeVisibleAnimation} className="read-aloud-wave" aria-hidden="true">
                <span className="read-aloud-wave-bar" />
                <span className="read-aloud-wave-bar" />
                <span className="read-aloud-wave-bar" />
              </span>
              <SquareIcon className="size-2.5" />
            </>
          ) : state === "error" ? (
            <CircleAlertIcon className="size-3" />
          ) : (
            <VolumeIcon className="size-3" />
          )}
        </TooltipTrigger>
        <TooltipPopup side="top">
          <p>{tooltipText}</p>
        </TooltipPopup>
      </Tooltip>
      {state === "error" ? (
        <span className="sr-only" role="alert">
          {t("chat.readAloudError")}
        </span>
      ) : null}
    </>
  );
}
