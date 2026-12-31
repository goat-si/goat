// The composer of an open cloud session: the thread composer, with what a cloud session cannot take left out. A message that starts the
// machine says so on its button. Text that cannot go out now stays in the editor.
import { useRef, useState, type ReactNode } from "react";
import { ProviderGlyph } from "@goat2/provider-icons";
import { CircleAlertIcon, InfoIcon } from "../components/solar";
import { ComposerBanner } from "../components/chat/ComposerBanner";
import { Button } from "../components/ui/button";
import { Input } from "../components/ui/input";
import { ComposerPrimaryActionButton } from "../composer/ComposerPrimaryActionButton.tsx";
import { HintTooltip } from "../HintTooltip.tsx";
import { useWebT } from "../i18n/index.ts";
import { openExternalUrl } from "../surfaces.shell.ts";
import { V1ComposerEditor, V1ThreadComposer, type V1ComposerEditorHandle } from "../surfaces.ts";
import { keptPlace, unlessChanged, useKeptText } from "../ui-state/keptText.ts";
import { pageUrl } from "./cloudGate.ts";
import { asksProvider } from "./cloudLifecycle.ts";
import { cloudModelName } from "./cloudModelName.ts";
import { limitCents } from "./cloudSpawn.ts";
import { promptBlock } from "./startCloudAgent.ts";
import { sendUnlessHeld } from "../composer/composerSendCheck.ts";
import type { OpenCloudThread } from "./useCloudThread.ts";
import "../i18n/groups/cloudAgents.ts";

/** A notice as a thread's composer has them. calm: it only explains. Otherwise the session waits for the person. */
function Notice({ name, tone = "calm", children, actions }: { readonly name: string; readonly tone?: "calm" | "warning" | "error"; readonly children: ReactNode; readonly actions?: ReactNode }) {
  const Icon = tone === "calm" ? InfoIcon : CircleAlertIcon;
  return (
    <ComposerBanner.Root data-cloud-notice={name} density="comfortable" variant={tone === "calm" ? "default" : tone}>
      <ComposerBanner.Row layout="wrap-actions">
        <ComposerBanner.Icon className="h-(--composer-banner-icon-column) self-start"><Icon /></ComposerBanner.Icon>
        <ComposerBanner.Content><span className="min-w-0 wrap-anywhere">{children}</span></ComposerBanner.Content>
        {actions ? <ComposerBanner.Actions>{actions}</ComposerBanner.Actions> : null}
      </ComposerBanner.Row>
    </ComposerBanner.Root>
  );
}

function RaiseLimit({ thread, failure }: { readonly thread: OpenCloudThread; readonly failure: string | null }) {
  const t = useWebT();
  const [limit, setLimit] = useState("");
  const cents = limitCents(limit);
  const amount = typeof cents === "number" ? cents : null;
  // Devin counts whole dollars and would round the rest away.
  const whole = thread.session.providerId !== "devinCloud" || (amount ?? 0) % 100 === 0;
  const higher = amount !== null && amount > (thread.session.maxCostCents ?? 0);
  return (
    <Notice name="budget" tone="warning" actions={<>
      <Input size="compact" className="w-32" inputMode="decimal" value={limit} aria-label={t("cloudAgents.step.newLimit")} placeholder={t("cloudAgents.step.newLimit")} onChange={(event) => setLimit(event.target.value)} />
      <Button size="xs" data-cloud-step="raiseBudgetAndResume" disabled={!higher || !whole || thread.busy !== null} onClick={() => { if (amount !== null) void thread.act({ kind: "raiseBudgetAndResume", maxCostCents: amount }); }}>
        {t("cloudAgents.step.raise")}
      </Button>
    </>}>
      {limit.trim() !== "" && !(higher && whole) ? <span role="alert">{t(higher ? "cloudAgents.step.wholeDollars" : "cloudAgents.step.higher")}</span>
        : failure ? <span role="alert" data-cloud-session-failure="">{failure}</span> : t("cloudAgents.state.budgetPaused")}
    </Notice>
  );
}

async function sendMessage({ message, busy, wakes, act }: OpenCloudThread, text: string, onSent: (text: string) => void) {
  if (message === null || busy !== null || text.trim() === "" || promptBlock(text) !== null) return;
  if (await act({ kind: "send", text, ...(wakes ? { allowWake: true } : {}) })) onSent(text);
}

export function CloudThreadComposer({ thread, stopping, onStopping, onStartNew }: {
  readonly thread: OpenCloudThread;
  /** The person is asked whether to end the session. */
  readonly stopping: boolean;
  readonly onStopping: (asked: boolean) => void;
  readonly onStartNew: () => void;
}) {
  const t = useWebT();
  const { session, provider, machine, can, busy, steps, message, wakes, failure } = thread;
  const [text = "", setText] = useKeptText<string>(keptPlace("cloud-message", machine?.nodeId, session.id));
  const editor = useRef<V1ComposerEditorHandle | null>(null);
  const page = pageUrl(session.url);
  const working = asksProvider(session.lifecycle);
  const canStop = steps.includes("stop");
  const wrong = text.trim() === "" ? null : promptBlock(text);
  const ready = message !== null && text.trim() !== "" && wrong === null && busy === null;
  // From the editor: a key in it may just have been replaced.
  const send = () => { if (ready) sendUnlessHeld(editor, undefined, () => void sendMessage(thread, editor.current?.getValue() ?? text, (said) => setText(unlessChanged(said)))); };
  const open = page ? <Button size="xs" variant="ghost" onClick={() => void openExternalUrl(page)}>{t("cloudAgents.session.page", { provider: provider.label })}</Button> : null;
  const startNew = <Button size="xs" variant="outline" data-cloud-start-new="" onClick={onStartNew}>{t("cloudAgents.composer.startNew")}</Button>;
  const check = thread.checks ? <Button size="xs" variant="ghost" disabled={busy !== null} onClick={thread.check}>{t("cloudAgents.session.check")}</Button> : null;
  const notice = stopping ? (
    <Notice name="stop" tone="warning" actions={<>
      <Button size="xs" variant="destructive" data-cloud-step="stopConfirm" disabled={busy !== null} onClick={() => { onStopping(false); void thread.act({ kind: "stop" }); }}>{t("cloudAgents.step.stop")}</Button>
      <Button size="xs" variant="ghost" onClick={() => onStopping(false)}>{t("cloudAgents.step.keepRunning")}</Button>
    </>}>{t("cloudAgents.step.stopAsk")}</Notice>
  ) : steps.includes("raiseBudgetAndResume") ? <RaiseLimit thread={thread} failure={failure?.message ?? null} />
  : failure ? (
    <Notice name="failure" tone="error" actions={failure.outcome === "refused" ? null : <>{check}{open}</>}>
      <span role="alert" data-cloud-session-failure={failure.outcome}>{failure.reason === "would_wake" ? t("cloudAgents.session.wouldWake") : failure.message}</span>
    </Notice>
  ) : session.lifecycle === "unknown" ? (
    <Notice name="unconfirmed" tone="warning" actions={page ? <>{check}{open}</> : startNew}>
      {t(page === null ? "cloudAgents.session.unknownNoPage" : session.sessionId === undefined ? "cloudAgents.session.unknownHelp" : "cloudAgents.session.unknownMessageHelp", { provider: provider.label })}
    </Notice>
  )
  : session.lifecycle === "expired" || session.lifecycle === "failed" ? (
    <Notice name="ended" actions={<>{open}{startNew}</>}>{t("cloudAgents.composer.ended")}</Notice>
  ) : session.lifecycle === "not_reported" && session.messageIsNote && session.message && can?.timeline !== "external_only" ? (
    <Notice name="note" tone="warning" actions={open}>{session.message}</Notice>
  ) : can?.send === false ? <Notice name="readOnly" actions={open}>{t("cloudAgents.composer.readOnly", { provider: provider.label })}</Notice>
  : can && working && message === null ? <Notice name="working">{t("cloudAgents.composer.working")}</Notice>
  : null;
  const model = cloudModelName(session, can, t) ?? t("cloudAgents.option.defaultModel", { provider: provider.label });
  const sendLabel = t(wakes ? "cloudAgents.step.wakeAndSend" : failure && failure.outcome !== "refused" && busy === null ? "cloudAgents.step.sendAgain" : "cloudAgents.step.send");
  return (
    <V1ThreadComposer
      variant="thread"
      showAttach={false}
      providerUsage={null}
      {...(working && canStop ? { onShortcutStop: () => onStopping(true) } : {})}
      bannerDock={notice}
      statusStrip={wrong ? <p role="alert" className="px-1 text-(--signal-danger) text-xs">{wrong}</p> : undefined}
      input={
        <V1ComposerEditor
          ref={editor}
          value={text}
          draftIdentity={thread.key}
          placeholder={t("cloudAgents.session.message")}
          ariaLabel={t("cloudAgents.session.message")}
          isRunning={working}
          enableInlineChips={false}
          onChange={(next) => setText(next === "" ? undefined : next)}
          onSubmit={send}
        />
      }
      voice={{ scopeKey: thread.key, disabled: busy !== null || (message === null && !(working && can?.send !== false)), onTranscript: (said) => editor.current?.insertTextAtCursor(said) }}
      picker={
        <HintTooltip label={provider.label + " · " + model}>
          <span className="inline-flex h-[26px] min-w-0 items-center gap-[5px] px-1 font-medium text-[13px] text-foreground" data-cloud-composer-model="">
            <ProviderGlyph driver={provider.driver} size={13} /><span className="min-w-0 truncate">{model}</span>
          </span>
        </HintTooltip>
      }
      send={
        wakes ? <Button size="xs" className="h-[26px] rounded-(--radius-control) px-3 text-[13px] sm:h-[26px] sm:text-[13px]" data-cloud-step="wakeAndSend" disabled={!ready} onClick={send}>{sendLabel}</Button>
        : working && canStop && text.trim() === "" ? <ComposerPrimaryActionButton mode="stop" stop={{ isStopping: busy === "stop", requestStop: () => onStopping(true) }} />
        : <span data-cloud-step="send" className="inline-flex"><ComposerPrimaryActionButton mode="send" canSend={ready} nativeDisabled={!ready} sendAriaLabel={sendLabel} onSend={send} /></span>
      }
    />
  );
}
