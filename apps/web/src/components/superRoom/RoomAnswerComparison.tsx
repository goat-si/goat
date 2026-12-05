import type { EnvironmentId, RoomMessage } from "@goat/contracts";
import { shouldPreserveAssistantLineBreaks } from "@goat/shared/markdownPipeline";
import { useGT } from "gt-react";
import { useState } from "react";
import ChatMarkdown from "../ChatMarkdown";
import { MESSAGE_HEADING_LEVEL } from "../chat/TimelineRowParts";
import { Button } from "../ui/button";
import { Dialog, DialogPopup, DialogTitle, DialogTrigger } from "../ui/dialog";

type Props = {
  onPreviewFile?: ((cwd: string, path: string, line: number | undefined) => void) | undefined;
  answers: readonly RoomMessage[];
  members: readonly { handle: string }[];
  defaultHandle?: string | null | undefined;
  environmentId: EnvironmentId;
  cwd?: string | undefined;
  name: (handle: string) => string;
  format: (text: string) => string;
  disabled: boolean;
  onReview: (seqs: number[], handle: string, instruction: string) => void;
};

function ComparisonBody({
  answers,
  members,
  defaultHandle,
  name,
  environmentId,
  cwd,
  format,
  disabled,
  onReview,
  onPreviewFile,
}: Props) {
  const gt = useGT();
  const [selection, setSelection] = useState(() => answers.slice(0, 2).map((answer) => answer.seq));
  const [visible, setVisible] = useState(0);
  const [reviewer, setReviewer] = useState(defaultHandle ?? members[0]?.handle ?? "");
  const pair = selection.flatMap((seq) => answers.filter((a) => a.seq === seq));
  const activeReviewer = members.find((m) => m.handle === reviewer);
  return (
    <>
      <div className="px-5 pt-4">
        <DialogTitle>{gt("Compare answers")}</DialogTitle>
      </div>
      <div className="flex gap-1 px-5 pt-3 sm:hidden">
        {pair.map((answer, slot) => (
          <Button
            key={answer.seq}
            size="xs"
            variant={visible === slot ? "secondary" : "ghost"}
            aria-pressed={visible === slot}
            onClick={() => setVisible(slot)}
          >
            {answer?.author && name(answer.author)}
          </Button>
        ))}
      </div>
      <div className="my-3 grid min-h-0 flex-1 sm:grid-cols-2 sm:divide-x sm:divide-border">
        {pair.map((answer, slot) => {
          const root = answer.worktreePath ?? cwd;
          return (
            <section
              key={answer.seq}
              className={`min-h-0 min-w-0 flex-col px-4 sm:flex ${visible === slot ? "flex" : "hidden"}`}
            >
              <select
                className="mb-2 w-full rounded-md border border-border bg-background p-2 text-sm"
                aria-label={slot === 0 ? gt("First answer") : gt("Second answer")}
                value={answer?.seq ?? ""}
                onChange={(e) => {
                  const next = Number(e.target.value);
                  setSelection(
                    selection.map((seq, i) =>
                      i === slot ? next : seq === next ? answer.seq : seq,
                    ),
                  );
                }}
              >
                {answers.map((a) => (
                  <option key={a.seq} value={a.seq}>
                    {a.author && name(a.author)} · #{a.seq}
                  </option>
                ))}
              </select>
              {answer && (
                <article className="min-h-0 overflow-auto break-words">
                  <ChatMarkdown
                    onPreviewFile={
                      onPreviewFile && root
                        ? (path, line) => onPreviewFile(root, path, line)
                        : undefined
                    }
                    text={format(answer.text)}
                    cwd={root}
                    environmentId={environmentId}
                    lineBreaks={shouldPreserveAssistantLineBreaks(answer.text)}
                    parseRawHtml
                    headingLevelOffset={MESSAGE_HEADING_LEVEL}
                  />
                </article>
              )}
            </section>
          );
        })}
      </div>
      <div className="flex flex-wrap items-center justify-end gap-2 border-t border-border px-4 py-3">
        <select
          aria-label={gt("Reviewer")}
          value={activeReviewer?.handle ?? ""}
          className="max-w-full rounded-md border border-border bg-background p-1.5 text-sm"
          onChange={(e) => setReviewer(e.target.value)}
        >
          {!activeReviewer && <option value="">{gt("Reviewer")}</option>}
          {members.map((m) => (
            <option key={m.handle} value={m.handle}>
              {name(m.handle)}
            </option>
          ))}
        </select>
        <Button
          size="sm"
          disabled={disabled || !activeReviewer || pair.length !== 2}
          onClick={() =>
            onReview(
              [...selection],
              reviewer,
              gt("Summarize the differences between these two answers."),
            )
          }
        >
          {gt("Summarize differences")}
        </Button>
      </div>
    </>
  );
}

export function RoomAnswerComparison(props: Props) {
  const gt = useGT();
  const [open, setOpen] = useState(false);
  if (props.answers.length < 2) return null;
  return (
    <Dialog open={open} onOpenChange={setOpen}>
      <DialogTrigger render={<Button size="xs" variant="ghost" />}>
        {gt("Compare answers")}
      </DialogTrigger>
      {open && (
        <DialogPopup className="max-h-[min(78dvh,48rem)] max-w-5xl">
          <ComparisonBody
            {...props}
            onPreviewFile={
              props.onPreviewFile &&
              ((root, path, line) => {
                setOpen(false);
                props.onPreviewFile?.(root, path, line);
              })
            }
            onReview={(seqs, handle, instruction) => {
              props.onReview(seqs, handle, instruction);
              setOpen(false);
            }}
          />
        </DialogPopup>
      )}
    </Dialog>
  );
}
