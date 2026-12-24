import { stripInlineMarks } from "@goat2/client/inline-mark-text";
import { goatBotPreviewText } from "@goat2/client/goat-bot-preview-text";
import { useRef, useState, type ReactNode } from "react";
import type { TurnItemKnown } from "@goat2/contracts-rs";
import type { ThreadCard } from "../host/wire.ts";
import { useClient } from "../host/HostProvider.tsx";
import { useRemoteThreadCommands } from "../host/remoteThreadCommands.ts";
import { useWebLocale, webT } from "../i18n/index.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { generalElapsed, generalStepName, generalWorkCopy, projectGeneralWork, type GeneralState } from "../surfaces.ts";
import "./generalWorkTimeline.css";

export function GeneralWorkTimeline(props: {
  card: ThreadCard;
  threadId: string;
  runId: string | null;
  items: readonly TurnItemKnown[];
  state: GeneralState;
  elapsed: string | null;
  now: number;
  notice: ReactNode;
  /** The open request's answer controls, or null. */
  answer: ReactNode;
  stop: ReactNode;
  open: () => void;
}) {
  const { card, state } = props;
  const copy = generalWorkCopy(useWebLocale());
  const client = useClient();
  const remote = useRemoteThreadCommands();
  const dialog = useRef<HTMLDialogElement>(null);
  const [selected, select] = useState<string | null>(null);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  const view = projectGeneralWork({
    kind: card.botWorkKind, state, items: props.items, runId: props.runId, now: props.now,
  });
  if (!view) return null;

  async function change(type: "pin_thread" | "unpin_thread" | "settle_thread" | "unsettle_thread") {
    setPending(true);
    setError("");
    try {
      const response = await client.command({ type, threadId: card.id, ...(card.machine ? { machine: card.machine } : {}) });
      if (!response.ok) setError(response.error?.message ? localizeHostError(response.error.message) : webT("app.hostRefused"));
    } catch (err) {
      setError(err instanceof Error ? localizeHostError(err.message) : webT("app.hostRefused"));
    }
    setPending(false);
  }

  const reveal = (id: string) => {
    select(id);
    dialog.current?.showModal();
  };
  const { steps, result } = view;
  const step = steps.find(s => s.id === selected);
  const settled = card.settledOverride === "settled";
  const enabled = !pending && (!card.machine || remote) && !card.archivedAt;
  return (
    <section className="gw-track" data-worker-panel={props.threadId}>
      <h2 data-panel-title="" tabIndex={-1}>{card.title}</h2>
      <div className="gw-meta" data-worker-meta="" data-work-state={state}>
        <span className="gw-dot" aria-hidden="true" />
        {copy[state]}{props.elapsed && <span>· {props.elapsed}</span>}
      </div>
      <div className="gw-actions">
        <button type="button" disabled={!enabled} onClick={() => change(card.pinnedAt ? "unpin_thread" : "pin_thread")}>
          {card.pinnedAt ? copy.unpin : copy.pin}
        </button>
        <button type="button" disabled={!enabled} onClick={() => change(settled ? "unsettle_thread" : "settle_thread")}>
          {settled ? copy.reopen : copy.done}
        </button>
      </div>
      {error && <div role="alert">{error}</div>}
      {props.notice}
      {props.answer}
      <ol>
        {steps.map((s, i) => (
          <li key={s.id} data-state={s.state} data-next={steps[i + 1]?.state}>
            <button type="button" data-general-step={s.key} aria-haspopup="dialog" onClick={() => reveal(s.id)}>
              <span className="gw-mark" aria-hidden="true">
                {s.state === "done" ? <svg viewBox="0 0 16 16" width="16" height="16"><path d="m3 8 3 3 7-7" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" /></svg> : <span className="gw-dot" />}
              </span>
              <span className="gw-summary">
                {s.key !== state && <span className="bh-sr-only">{s.state === "done" ? copy.completed : s.state === "upcoming" ? copy.upcoming : copy[state]} </span>}
                {generalStepName(s, copy)}
              </span>
              {s.count > 0 && <span className="gw-count"><span className="bh-sr-only">{copy.count} </span>×{s.count}{s.elapsedMs !== null && " · " + generalElapsed(s.elapsedMs)}</span>}
            </button>
          </li>
        ))}
      </ol>
      {result && (
        <button type="button" className="gw-result" aria-haspopup="dialog" onClick={() => reveal("result")}>
          <strong>{result.files.join(", ") || copy.result}</strong>
          {result.text && <span>{goatBotPreviewText(result.text)}</span>}
        </button>
      )}
      {props.stop}
      <p>{copy.note}</p>
      <dialog ref={dialog} aria-label={step ? generalStepName(step, copy) : copy.result} onClose={() => select(null)}>
        <div className="gw-heading">
          <h2>{step ? generalStepName(step, copy) : copy.result}</h2>
          <button type="button" onClick={() => dialog.current?.close()}>{copy.close}</button>
        </div>
        {step ? (
          step.details.length ? step.details.map((detail, i) => <pre key={i}>{detail}</pre>) :
          <p>{step.label || card.title} · {step.state === "upcoming" ? copy.upcoming : step.state === "done" ? copy.completed : copy[state]}</p>
        ) : selected === "result" && result ? (
          <div className="gw-preview"><strong>{result.files.join(", ")}</strong><div>{stripInlineMarks(result.text)}</div></div>
        ) : null}
        <button type="button" onClick={props.open}>{copy.details}</button>
      </dialog>
    </section>
  );
}
