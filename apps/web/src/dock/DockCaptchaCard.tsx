// The card for a CAPTCHA the agent met. Only the person solves it. Done asks the host to look at the page, and the agent goes
// on only when the CAPTCHA is gone.
import { useState } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import { threadKey } from "@goat2/client";
import type { HandoffResolveAction } from "../components/chat/HandoffCard.tsx";
import { UserCheckIcon } from "../components/solar/index.tsx";
import { Button } from "../components/ui/button";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { HostErrorText } from "../i18n/HostErrorText.tsx";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { useLiveViewControl } from "../preview-sessions/livePictureSource.ts";
import { captchaTab, giveBackCaptchaTab, showCaptchaTab } from "./captchaTab.ts";
import type { Goat2DockHandoffEntry } from "./requests.ts";
import { QUIET_CARD_BUTTON } from "./requestCardStyles.ts";

export interface DockCaptchaCardProps {
  readonly threadId: string;
  readonly entry: Goat2DockHandoffEntry;
  readonly machine: MachineRef | undefined;
  readonly disabled: boolean;
  readonly onResolve: (outcome: HandoffResolveAction) => Promise<void>;
  readonly onTakeOver?: (() => Promise<void>) | undefined;
}

/** What the host answers when it does not take Done (handoff_lease.rs and phone/session.rs). */
const REFUSALS: Readonly<Record<string, WebTranslationKey>> = {
  "The browser could not confirm that the CAPTCHA is gone.": "dock.captcha.stillThere",
  "Release control of this tab before choosing Done.": "dock.captcha.inUse",
  "The page changed during the check. Choose Done again.": "dock.captcha.pageChanged",
  "Choose Done in GOAT on this computer or on a phone paired with it.": "dock.captcha.otherDevice",
  "Only the local app or a paired phone can accept a CAPTCHA handoff.": "dock.captcha.otherDevice",
  "This CAPTCHA handoff is no longer current. Dismiss it and observe the tab again.": "dock.captcha.over",
  "The tab closed.": "dock.captcha.over",
  "The original tab is no longer open.": "dock.captcha.over",
};

export function DockCaptchaCard({ threadId, entry, machine, disabled, onResolve, onTakeOver }: DockCaptchaCardProps) {
  const t = useWebT();
  const client = useOptionalHostClient();
  const [busy, setBusy] = useState<"show" | HandoffResolveAction | null>(null);
  const [shown, setShown] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const tab = captchaTab(entry, threadId, machine);
  const control = useLiveViewControl(
    client,
    tab?.place === "live"
      ? { threadId: machine ? threadKey(tab.threadId, machine) : tab.threadId, surface: "browser", tabId: tab.tabId }
      : null,
  );

  const run = async (kind: "show" | HandoffResolveAction, action: () => Promise<void>) => {
    if (busy !== null || disabled) return;
    setBusy(kind);
    setError(null);
    await action().catch((reason: unknown) => {
      setError(reason instanceof Error && reason.message.trim() ? reason.message : t("handoff.error.update"));
    });
    setBusy(null);
  };
  const show = () =>
    run("show", async () => {
      if (!tab) return;
      await onTakeOver?.();
      await showCaptchaTab(tab);
      setShown(true);
    });
  const resolve = (outcome: HandoffResolveAction) =>
    run(outcome, async () => {
      // The host refuses Done while the person has the tab.
      if (tab) await giveBackCaptchaTab(tab);
      if (tab && client && control?.controller === "you") {
        await client.liveViewReleaseControl({
          threadId: tab.threadId,
          surface: "browser",
          tabId: control.tabId ?? tab.tabId,
          ...(machine ? { machine } : {}),
        });
      }
      if (outcome === "cancel" || !client) return onResolve(outcome);
      // Sent from here, so that the card can say why the host did not take it.
      const answer = await client.command({
        type: "resolve_request",
        threadId,
        requestId: entry.request.requestId,
        outcome,
        ...(machine ? { machine } : {}),
      });
      if (!answer.ok) throw new Error(answer.error?.message ?? "");
    });

  const known = error === null ? undefined : REFUSALS[error];
  const canShow = tab !== null && tab.place !== "chrome";
  const machineName = machine?.name.trim();
  return (
    <section aria-label={t("dock.captcha.title")} data-captcha-card={entry.request.requestId} className="flex w-full flex-col gap-2 px-3 py-2.5">
      <div className="flex items-start gap-2">
        <span className="mt-0.5 inline-flex size-4 shrink-0 items-center justify-center text-muted-foreground">
          <UserCheckIcon className="size-4" aria-hidden />
        </span>
        <div className="min-w-0 flex-1">
          <h3 className="break-words text-xs font-medium text-foreground">{t("dock.captcha.title")}</h3>
          <p className="mt-0.5 text-xs text-muted-foreground">
            {tab?.place === "chrome"
              ? machineName
                ? t("dock.captcha.bodyChromeOn", { machine: machineName })
                : t("dock.captcha.bodyChrome")
              : t("dock.captcha.body")}
          </p>
          {busy === "accept" ? (
            <p role="status" className="mt-1.5 text-xs text-foreground">{t("dock.captcha.checking")}</p>
          ) : null}
          {error !== null ? (
            <p role="alert" className="mt-1.5 text-xs text-destructive">{known ? t(known) : <HostErrorText message={error} />}</p>
          ) : null}
        </div>
      </div>
      <div className="flex flex-wrap items-center gap-2">
        {canShow ? (
          <Button
            type="button"
            size="xs"
            variant={shown ? "secondary" : "default"}
            className={shown ? QUIET_CARD_BUTTON : undefined}
            data-captcha-show=""
            disabled={disabled || busy !== null}
            onClick={() => void show()}
          >
            {t("dock.captcha.solve")}
          </Button>
        ) : null}
        <Button
          type="button"
          size="xs"
          variant={canShow && !shown ? "secondary" : "default"}
          className={canShow && !shown ? QUIET_CARD_BUTTON : undefined}
          data-captcha-done=""
          disabled={disabled || busy !== null}
          onClick={() => void resolve("accept")}
        >
          {t("dock.captcha.done")}
        </Button>
        <Button
          type="button"
          size="xs"
          variant="secondary"
          className={QUIET_CARD_BUTTON}
          data-captcha-dismiss=""
          disabled={disabled || busy !== null}
          onClick={() => void resolve("cancel")}
        >
          {t("handoff.action.dismiss")}
        </Button>
      </div>
    </section>
  );
}
