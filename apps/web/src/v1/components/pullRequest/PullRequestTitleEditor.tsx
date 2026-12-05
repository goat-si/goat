// Adapted from GOAT 1 PullRequestTitleEditor.tsx @ 916b5ccc1b2. The seam owns writes and refresh.
import { useState } from "react";
import { Button } from "../ui/button";
import { Input } from "../ui/input";

export function PullRequestTitleEditor({ title, canEdit, pending, onSave }: { title: string; canEdit: boolean; pending: boolean; onSave: (title: string) => Promise<boolean> }) {
  const [draft, setDraft] = useState<string | null>(null);
  if (draft === null) return <div className="group flex min-w-0 flex-1 items-start gap-1"><h3 className="min-w-0 flex-1 font-medium text-sm leading-snug">{title}</h3>{canEdit ? <Button size="xs" variant="ghost" aria-label="Edit title" disabled={pending} onClick={() => setDraft(title)}>Edit</Button> : null}</div>;
  const save = async () => { const next = draft.trim(); if (!next || pending || !canEdit) return; if (next === title || await onSave(next)) setDraft(null); };
  return <div className="min-w-0 flex-1 space-y-2"><Input autoFocus size="sm" disabled={pending} value={draft} aria-label="Pull request title" onChange={(event) => setDraft(event.target.value)} onKeyDown={(event) => { if (event.nativeEvent.isComposing || event.keyCode === 229) return; if (event.key === "Enter") { event.preventDefault(); void save(); } else if (event.key === "Escape") { event.preventDefault(); setDraft(null); } }} /><div className="flex justify-end gap-2"><Button size="xs" variant="ghost" disabled={pending} onClick={() => setDraft(null)}>Cancel</Button><Button size="xs" variant="outline" aria-label="Save title" disabled={pending || !canEdit || !draft.trim()} onClick={() => void save()}>{pending ? "Working..." : "Save"}</Button></div></div>;
}
