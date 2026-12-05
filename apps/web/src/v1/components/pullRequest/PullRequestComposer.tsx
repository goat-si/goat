// Adapted from GOAT 1 PullRequestComposer.tsx and PullRequestCommentForm.tsx @ 916b5ccc1b2.
import { useRef, useState } from "react";
import { MessageSquareIcon, SendIcon, XIcon } from "../solar";
import { Button } from "../ui/button";
import { Popover, PopoverClose, PopoverPopup, PopoverTitle, PopoverTrigger } from "../ui/popover";
import { PullRequestMarkdownTextarea } from "./PullRequestMarkdownTextarea";

export function PullRequestComposer({ canComment, followUp, disabled, uncertain, body, setBody, onSubmit }: {
  canComment: boolean; followUp: "close" | "reopen" | null; disabled: boolean; uncertain: boolean;
  body: string; setBody: (body: string) => void;
  onSubmit: (body: string, action: "comment" | "close" | "reopen") => Promise<boolean>;
}) {
  const [open, setOpen] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [armed, setArmed] = useState(false);
  const busy = useRef(false);
  const commentRef = useRef<HTMLTextAreaElement>(null);
  if (!canComment && !open && !body) return null;
  const submit = async (action: "comment" | "close" | "reopen") => {
    const text = body.trim();
    if (!text || busy.current || disabled || uncertain || !canComment) return;
    busy.current = true; setSubmitting(true);
    try { if (await onSubmit(text, action)) setOpen(false); }
    finally { busy.current = false; setSubmitting(false); setArmed(false); }
  };
  return <Popover open={open} onOpenChange={setOpen}>
    <PopoverTrigger render={<Button size="icon" variant="glass" />} aria-label="Comment on pull request"><MessageSquareIcon className="size-4" /></PopoverTrigger>
    <PopoverPopup keepMounted side="top" align="end" sideOffset={8} width="lg" initialFocus={commentRef} aria-label="Pull request composer">
      <div className="mb-3 flex items-center justify-between gap-2"><PopoverTitle>Comment on pull request</PopoverTitle><PopoverClose render={<Button size="icon-xs" variant="ghost" />} aria-label="Close composer"><XIcon className="size-3.5" /></PopoverClose></div>
      <div className="space-y-2"><PullRequestMarkdownTextarea ref={commentRef} completionScope={null} disabled={submitting || disabled} value={body} rows={3} placeholder="Leave a comment" aria-label="Comment on this pull request" onValueChange={setBody} onKeyDown={(event) => { if (event.key === "Enter" && (event.metaKey || event.ctrlKey) && !event.shiftKey && !event.altKey && !event.repeat && !event.nativeEvent.isComposing) { event.preventDefault(); void submit("comment"); } }} />
        <div className="flex flex-wrap justify-end gap-2">{followUp ? <Button size="xs" variant={followUp === "close" ? "destructive-outline" : "outline"} disabled={!body.trim() || submitting || disabled || uncertain || !canComment} onClick={() => { if (followUp === "close" && !armed) { setArmed(true); return; } void submit(followUp); }}>{followUp === "close" ? armed ? "Confirm close?" : "Close with comment" : "Reopen with comment"}</Button> : null}<Button size="xs" variant="outline" disabled={!body.trim() || submitting || disabled || uncertain || !canComment} onClick={() => void submit("comment")}><SendIcon className="size-3.5" />{submitting ? "Posting..." : "Comment"}</Button></div>
      </div>
    </PopoverPopup>
  </Popover>;
}
