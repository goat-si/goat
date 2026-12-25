// Adapted from GOAT 1 PullRequestTitleEditor.tsx @ 916b5ccc1b2. The GOAT 2 seam owns writes and refresh.
import { useState } from "react";
import { Button } from "../ui/button";
import { Input } from "../ui/input";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";
import { PullRequestEditButton } from "./PullRequestEditButton";
import { useWebT } from "../../i18n/index";
import "../../i18n/groups/prDetail";

/** The pull request title, which the reader can rename in place when the host allows it. */
export function PullRequestTitleEditor({ title, canEdit, pending, onSave }: { title: string; canEdit: boolean; pending: boolean; onSave: (title: string) => Promise<boolean> }) {
  const t = useWebT();
  const [titleDraft, setTitleDraft] = useState<string | null>(null);
  const saveTitle = async (next: string) => {
    const trimmed = next.trim();
    if (!canEdit || pending) return;
    if (trimmed.length === 0 || trimmed === title) { setTitleDraft(null); return; }
    if (await onSave(trimmed)) setTitleDraft(null);
  };
  if (titleDraft === null) {
    return (
      <div className="group flex min-h-7 min-w-0 flex-1 items-center gap-1 sm:min-h-6">
        <Tooltip>
          <TooltipTrigger render={<h1 className="min-w-0 flex-1 truncate text-base font-semibold leading-snug" />}>
            {title}
          </TooltipTrigger>
          <TooltipPopup side="top">{title}</TooltipPopup>
        </Tooltip>
        {canEdit ? <PullRequestEditButton aria-label={t("prDetail.editTitle")} disabled={pending} onClick={() => setTitleDraft(title)} /> : null}
      </div>
    );
  }
  return (
    <div className="min-w-0 flex-1 space-y-2">
      <Input autoFocus size="sm" disabled={pending} value={titleDraft} aria-label={t("forge.pullRequestTitle")}
        onChange={(event) => setTitleDraft(event.target.value)}
        onKeyDown={(event) => {
          if (event.nativeEvent.isComposing || event.keyCode === 229) return;
          if (event.key === "Enter") { event.preventDefault(); void saveTitle(titleDraft); }
          else if (event.key === "Escape") { event.preventDefault(); event.stopPropagation(); setTitleDraft(null); }
        }} />
      <div className="flex justify-end gap-2">
        <Button size="xs" variant="ghost" disabled={pending} onClick={() => setTitleDraft(null)}>{t("pullRequest.cancel")}</Button>
        <Button size="xs" variant="outline" aria-label={t("prDetail.saveTitle")} disabled={!canEdit || pending || titleDraft.trim().length === 0} onClick={() => void saveTitle(titleDraft)}>{t(pending ? "pullRequestPanel.working" : "thread.rename.save")}</Button>
      </div>
    </div>
  );
}
