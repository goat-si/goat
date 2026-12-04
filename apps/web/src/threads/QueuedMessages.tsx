import type { MachineRef } from "@goat2/contracts-rs";
import { useState, type ReactNode } from "react";
import type { QueuedInput } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { useWebLocale } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import * as P from "../paper/parts.tsx";

type Command = Parameters<HostClient["command"]>[0];
type Result = Awaited<ReturnType<HostClient["command"]>>;

const button = (label: string, action: () => void): P.El => ({
  role: "button", tabIndex: 0, "aria-label": label, onClick: action,
  onKeyDown: (e) => { if (!isImeComposingEvent(e) && (e.key === "Enter" || e.key === " ")) { e.preventDefault(); action(); } },
});

export function QueuedMessages({ queued, threadId, machine, running, run, edit, displayText }: {
  queued: readonly QueuedInput[]; threadId: string; running: boolean;
  /** The thread's machine when it runs on another one: every queue command names it (HostClient forwards it). */
  machine?: MachineRef | undefined;
  run: (command: Command) => Promise<Result>; edit: (item: QueuedInput) => void;
  displayText?: (text: string) => ReactNode;
}) {
  const scope = machine ? { machine } : {};
  const [refused, setRefused] = useState<{ threadId: string; inputId: string; message?: string } | null>(null);
  const locale = useWebLocale();
  const ko = locale === "ko";
  const hasChildWake = queued.some((item) => item.source.kind === "child");
  const firstHumanIndex = queued.findIndex((item) => item.source.kind !== "child");
  return <>{queued.map((q, i) => {
    if (q.source.kind === "child") return <div key={q.inputId} style={{ padding: "4px 24px", fontSize: 12 }}>{displayText ? displayText(q.text) : q.text}</div>;
    const waiting = hasChildWake && q.mode !== "interrupt";
    const canResumeHere = !running && i === firstHumanIndex;
    const showRefused = refused?.threadId === threadId && refused.inputId === q.inputId;
    return <div key={q.inputId}>
      <P.QueueRow text={displayText ? displayText(q.text) : q.text} steerLabel={running ? "Steer" : canResumeHere ? "Send now" : null}
        grip={{ "aria-label": "Reorder queued message (arrow keys)", tabIndex: 0, role: "button", onKeyDown: (e) => {
          if (isImeComposingEvent(e)) return;
          const j = e.key === "ArrowUp" ? i - 1 : e.key === "ArrowDown" ? i + 1 : -1;
          if (j < 0 || j >= queued.length || queued[j]?.source.kind === "child") return;
          e.preventDefault();
          const ids = queued.map((item) => item.inputId); [ids[i], ids[j]] = [ids[j]!, ids[i]!];
          void run({ type: "reorder_queued", threadId, ...scope, inputIds: ids });
        } }}
        edit={button("Edit queued message", () => edit(q))}
        steer={running || canResumeHere ? button(running ? "Steer now" : "Send now (the queue resumes from the first message)", () => {
          if (!running) { void run({ type: "resume_queue", threadId, ...scope }); return; }
          void run({ type: "promote_to_steer", threadId, ...scope, inputId: q.inputId }).then((result) => {
            if (!result.ok && result.error?.reason === "steer_refused") setRefused({ threadId, inputId: q.inputId, message: result.error.message });
            else setRefused(null);
          });
        }) : { "aria-hidden": true, "data-hidden": true }}
        remove={button("Delete queued message", () => { void run({ type: "cancel_queued", threadId, ...scope, inputId: q.inputId }); })} />
      {waiting && <div style={{ paddingLeft: 24, fontSize: 12 }}>{ko ? "하위 작업 결과 처리 후 실행" : "Runs after child task results"}</div>}
      {showRefused && <div role="status" style={{ paddingLeft: 24, fontSize: 12 }}>
        {refused.message
          ? refused.message
          : (ko ? "스티어가 거부되었습니다. 현재 턴이 중지 중일 수 있으며 메시지는 대기열에 남아 있습니다." : "Steering was refused. The active run may be stopping; this message stays queued.")}{" "}
        <button type="button" onClick={() => { void run({ type: "resume_queue", threadId, ...scope }).then((result) => { if (result.ok) setRefused(null); }); }}>{ko ? "다음 턴으로 보내기" : "Send on next turn"}</button>
      </div>}
    </div>;
  })}</>;
}
