import { useEffect, useId, useState } from "react";
import { useWebT } from "../i18n/index.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";

export interface PrTemplateChoice {
  readonly path: string;
  readonly body: string;
}

export function PrTemplatePicker({ base, cwd, threadId, load, value, onChange, targetParent = false }: {
  base: string;
  cwd: string;
  threadId: string | null;
  load: (input: { cwd: string; baseBranch?: string; threadId?: string; targetParent?: boolean }) => Promise<ReadonlyArray<PrTemplateChoice>>;
  value: string;
  onChange: (choice: PrTemplateChoice | null) => void;
  targetParent?: boolean;
}) {
  const t = useWebT();
  const id = useId();
  const [state, setState] = useState<{ base: string; targetParent: boolean; choices: ReadonlyArray<PrTemplateChoice>; error: string | null } | null>(null);
  // ratchet-allow react-effect-hooks -- discover committed templates when the selected base changes
  useEffect(() => {
    let live = true;
    void load({ cwd, ...(base ? { baseBranch: base } : {}), ...(threadId ? { threadId } : {}), ...(targetParent ? { targetParent: true } : {}) }).then(
      (choices) => { if (live) setState({ base, targetParent, choices, error: null }); },
      (error: unknown) => { if (live) setState({ base, targetParent, choices: [], error: error instanceof Error ? localizeHostError(error.message) : "" }); },
    );
    return () => { live = false; };
  }, [base, cwd, threadId, load, targetParent]);
  if (state?.base !== base || state.targetParent !== targetParent) return <p className="text-xs text-muted-foreground">{t("forge.loadingTemplates")}</p>;
  if (state.error !== null) return <p role="alert" className="text-xs text-muted-foreground">{state.error || t("forge.templatesUnavailable")}</p>;
  if (state.choices.length === 0) return null;
  return <div className="space-y-1">
    <label className="text-sm font-medium" htmlFor={id}>{t("forge.prTemplate")}</label>
    <select id={id} value={value} onChange={(event) => onChange(state.choices.find((choice) => choice.path === event.target.value) ?? null)} className="w-full rounded-md border border-border bg-background p-2 text-sm text-foreground">
      <option value="">{t("forge.defaultTemplate")}</option>
      {state.choices.map((choice) => <option key={choice.path} value={choice.path}>{choice.path}</option>)}
    </select>
  </div>;
}
