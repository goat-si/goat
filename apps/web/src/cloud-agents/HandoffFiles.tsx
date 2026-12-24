// What leaves this machine, file by file. A file that looks like a secret is first, starts unselected and asks once more.
import { useId, type ReactNode } from "react";
import { Checkbox } from "../components/ui/checkbox.tsx";
import { useWebT } from "../i18n/index.ts";
import { HANDOFF_MAX_FILES, safeSelection, type HandoffFile, type HandoffPreview } from "./cloudHandoff.ts";
import "../i18n/groups/cloudAgents.ts";

function Confirm({ checked, onChange, disabled, name, children }: { readonly checked: boolean; readonly onChange: (next: boolean) => void; readonly disabled: boolean; readonly name: string; readonly children: ReactNode }) {
  const id = useId();
  return (
    <div className="flex items-start gap-2 rounded-lg bg-(--surface-code-well) px-3 py-2.5 text-xs leading-[17px]" data-cloud-handoff-confirm={name}>
      <Checkbox aria-labelledby={id} checked={checked} disabled={disabled} onCheckedChange={(next) => onChange(next === true)} />
      <span id={id} className="wrap-anywhere min-w-0">{children}</span>
    </div>
  );
}

function FileRow({ file, checked, locked, onToggle }: { readonly file: HandoffFile; readonly checked: boolean; readonly locked: boolean; readonly onToggle: () => void }) {
  const t = useWebT();
  const id = useId();
  return (
    <li className="flex min-h-7 items-center gap-2 px-3 py-1" data-cloud-handoff-file={file.path} data-secret={file.secret || undefined} data-unlisted={file.unlisted || undefined}>
      <Checkbox aria-labelledby={id} checked={checked} disabled={locked || file.unlisted} onCheckedChange={onToggle} />
      <span id={id} className="min-w-0 flex-1">
        <span className="wrap-anywhere block font-mono text-xs leading-[17px]">{file.path}</span>
        {file.secret ? <span className="block font-semibold text-(--signal-danger) text-xs">{t("cloudAgents.handoff.looksSecret")}</span> : null}
        {file.unlisted ? <span className="block text-muted-foreground text-xs">{file.path.endsWith("/") ? t("cloudAgents.handoff.unlisted", { max: HANDOFF_MAX_FILES }) : t("cloudAgents.handoff.nowFolder")}</span> : null}
      </span>
      <span className="shrink-0 text-muted-foreground text-xs tabular-nums">
        {file.lines && !file.unlisted ? "+" + file.lines.added + " −" + file.lines.removed : file.unlisted ? null : t("cloudAgents.handoff.newFile")}
      </span>
    </li>
  );
}

export function HandoffFiles({ preview, selected, onSelect, locked, secrets, onSecrets, commits, onCommits }: {
  readonly preview: HandoffPreview;
  readonly selected: ReadonlySet<string>;
  readonly onSelect: (next: ReadonlySet<string>) => void;
  readonly locked: boolean;
  readonly secrets: boolean;
  readonly onSecrets: (next: boolean) => void;
  readonly commits: boolean;
  readonly onCommits: (next: boolean) => void;
}) {
  const t = useWebT();
  const safe = safeSelection(preview);
  const toggle = (path: string) => {
    const next = new Set(selected);
    if (!next.delete(path)) next.add(path);
    onSelect(next);
  };
  const chosenSecrets = preview.files.filter((file) => file.secret && selected.has(file.path));
  const all = safe.size > 0 && [...safe].every((path) => selected.has(path));
  return (
    <div className="flex flex-col gap-3">
      {preview.files.length > 0 ? (
        <section aria-label={t("cloudAgents.handoff.files")} className="overflow-hidden rounded-lg border">
          <div className="flex h-8 items-center gap-2 border-b px-3 text-muted-foreground text-xs">
            <Checkbox aria-label={t("cloudAgents.handoff.selectAll")} checked={all} indeterminate={!all && selected.size > 0} disabled={locked || safe.size === 0}
              onCheckedChange={() => onSelect(all ? new Set() : safe)} />
            <span className="tabular-nums" data-cloud-handoff-count="">{t("cloudAgents.handoff.count", { selected: selected.size, total: preview.files.length })}</span>
          </div>
          <ul className="max-h-56 overflow-y-auto py-1" data-cloud-handoff-files="">
            {preview.files.map((file) => <FileRow key={file.path} file={file} checked={selected.has(file.path)} locked={locked} onToggle={() => toggle(file.path)} />)}
          </ul>
        </section>
      ) : <p className="text-muted-foreground text-xs">{t("cloudAgents.handoff.noFiles")}</p>}
      {preview.files.some((file) => file.lines === null) ? <p className="text-muted-foreground text-xs leading-[17px]">{t("cloudAgents.handoff.links")}</p> : null}
      {chosenSecrets.length > 0 ? (
        <Confirm name="secrets" checked={secrets} onChange={onSecrets} disabled={locked}>{t("cloudAgents.handoff.confirmSecrets", { count: chosenSecrets.length })}</Confirm>
      ) : null}
      {preview.unpushed !== 0 ? (
        <Confirm name="commits" checked={commits} onChange={onCommits} disabled={locked}>
          {preview.unpushed === null ? t("cloudAgents.handoff.confirmUnknownCommits") : t("cloudAgents.handoff.confirmCommits", { count: preview.unpushed })}
        </Confirm>
      ) : null}
    </div>
  );
}
