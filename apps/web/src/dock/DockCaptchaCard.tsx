// The card for a CAPTCHA the agent met. Only the person solves it. Done asks the host to look at the page, and the agent goes
// on only when the CAPTCHA is gone.
import { useState } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import type { HandoffResolveAction } from "../components/chat/HandoffCard.tsx";
import { UserCheckIcon } from "../components/solar/index.tsx";
import { Button } from "../components/ui/button";
import type { HostClient } from "../host/client.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { HostErrorText } from "../i18n/HostErrorText.tsx";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { useLiveViewControl } from "../preview-sessions/livePictureSource.ts";
import { captchaTab, showCaptchaTab, type CaptchaTab } from "./captchaTab.ts";
import type { Goat2DockHandoffEntry } from "./requests.ts";
import { QUIET_CARD_BUTTON } from "./requestCardStyles.ts";

export interface DockCaptchaCardProps {
  readonly threadId: string;
  readonly entry: Goat2DockHandoffEntry;
  readonly machine: MachineRef | undefined;
  readonly disabled: boolean;
  readonly onResolve: (outcome: HandoffResolveAction) => Promise<void>;
}

const IN_USE = "Release control of this tab before choosing Done.";

/** What the host answers when it does not take Done (handoff_lease.rs, phone/session.rs and the request itself). */
const REFUSALS: Readonly<Record<string, WebTranslationKey>> = {
  [IN_USE]: "dock.captcha.inUse",
  "The browser could not confirm that the CAPTCHA is gone.": "dock.captcha.stillThere",
  "The page changed during the check. Choose Done again.": "dock.captcha.unclear",
  "The browser route changed.": "dock.captcha.unclear",
  "The browser did not confirm the original tab.": "dock.captcha.unclear",
  "The browser did not answer the page read.": "dock.captcha.unclear",
  "This handoff is already being checked.": "dock.captcha.unclear",
  "Choose Done in GOAT on this computer or on a phone paired with it.": "dock.captcha.otherDevice",
  "Choose Done in the local app or on a paired phone.": "dock.captcha.otherDevice",
  "Only the local app or a paired phone can accept a CAPTCHA handoff.": "dock.captcha.otherDevice",
  "This CAPTCHA handoff is no longer current. Dismiss it and observe the tab again.": "dock.captcha.over",
  "The tab closed.": "dock.captcha.over",
  "The original tab is no longer open.": "dock.captcha.over",
  "request is not open": "dock.captcha.over",
};

const BODY: Readonly<Record<CaptchaTab["place"], WebTranslationKey>> = {
  panel: "dock.captcha.body",
  live: "dock.captcha.body",
  chrome: "dock.captcha.bodyChrome",
  machine: "dock.captcha.bodyMachine",
  hidden: "dock.captcha.bodyHidden",
};

/** A tab counts as in use for up to 3 seconds after the person typed in it (HUMAN_TYPING_IDLE_MS of the desktop app). */
const IN_USE_RETRIES = 4;
const IN_USE_PAUSE_MS = 1000;

/** The host's reason when it did not take Done, else null. */
async function sendDone(client: HostClient, threadId: string, requestId: string): Promise<string | null> {
  for (let retry = 0; ; retry += 1) {
    const answer = await client.command({ type: "resolve_request", threadId, requestId, outcome: "accept" });
    if (answer.ok) return null;
    const reason = answer.error?.message ?? "";
    if (reason !== IN_USE || retry === IN_USE_RETRIES) return reason;
    await new Promise((resume) => setTimeout(resume, IN_USE_PAUSE_MS));
  }
}

export function DockCaptchaCard({ threadId, entry, machine, disabled, onResolve }: DockCaptchaCardProps) {
  const t = useWebT();
  const client = useOptionalHostClient();
  const [phase, setPhase] = useState<"open" | "checking" | "dismissing" | "done">("open");
  const [shown, setShown] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const tab = captchaTab(entry, threadId, machine);
  const canShow = tab.place === "panel" || tab.place === "live";
  const control = useLiveViewControl(
    client,
    tab.place === "live" ? { threadId: tab.threadId, surface: "browser", tabId: tab.tabId } : null,
  );
  const locked = disabled || phase !== "open";

  /** The host refuses Done while the person controls the picture of the tab. When this fails, it says so. */
  const releasePicture = async () => {
    if (!client || tab.place !== "live" || control?.controller !== "you") return;
    await client
      .liveViewReleaseControl({ threadId: tab.threadId, surface: "browser", tabId: control.tabId ?? tab.tabId })
      .catch(() => undefined);
  };
  const done = async () => {
    if (locked || !client) return;
    setPhase("checking");
    setError(null);
    await releasePicture();
    const refused = await sendDone(client, threadId, entry.request.requestId).catch(() => "");
    // After a yes the card stays as it is until the host closes the request.
    setPhase(refused === null ? "done" : "open");
    setError(refused === null ? null : refused || t("handoff.error.update"));
  };
  const dismiss = async () => {
    if (locked) return;
    setPhase("dismissing");
    setError(null);
    await releasePicture();
    await onResolve("cancel").catch(() => setError(t("handoff.error.update")));
    setPhase("open");
  };

  const known = error === null ? undefined : REFUSALS[error];
  return (
    <section aria-label={t("dock.captcha.title")} data-captcha-card={entry.request.requestId} className="flex w-full flex-col gap-2 px-3 py-2.5">
      <div className="flex items-start gap-2">
        <span className="mt-0.5 inline-flex size-4 shrink-0 items-center justify-center text-muted-foreground">
          <UserCheckIcon className="size-4" aria-hidden />
        </span>
        <div className="min-w-0 flex-1">
          <h3 className="break-words text-xs font-medium text-foreground">{t("dock.captcha.title")}</h3>
          <p className="mt-0.5 break-words text-xs text-muted-foreground">
            {t(BODY[tab.place], { machine: machine?.name.trim() || machine?.nodeId || "" })}
          </p>
          <p role="status" className="text-xs text-foreground">{phase === "checking" ? t("dock.captcha.checking") : null}</p>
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
            disabled={disabled}
            onClick={() => {
              showCaptchaTab(tab);
              setShown(true);
            }}
          >
            {t("dock.captcha.solve")}
          </Button>
        ) : null}
        {tab.place === "machine" ? null : (
          // Not disabled during the check, so that the keyboard focus stays here.
          <Button
            type="button"
            size="xs"
            variant={canShow && !shown ? "secondary" : "default"}
            className={canShow && !shown ? QUIET_CARD_BUTTON : undefined}
            data-captcha-done=""
            disabled={disabled}
            aria-disabled={locked}
            onClick={() => void done()}
          >
            {t("dock.captcha.done")}
          </Button>
        )}
        <Button
          type="button"
          size="xs"
          variant="secondary"
          className={QUIET_CARD_BUTTON}
          data-captcha-dismiss=""
          disabled={disabled}
          aria-disabled={locked}
          onClick={() => void dismiss()}
        >
          {t("handoff.action.dismiss")}
        </Button>
      </div>
    </section>
  );
}
