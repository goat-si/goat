import { useState } from "react";
import { useWebT } from "../../../../i18n/index.ts";
import { Button } from "../../../components/ui/button";

export type DispatchField = { name: string; description: string; type: "string" | "boolean" | "choice" | "number" | "environment"; required: boolean; defaultValue?: string; options?: string[] };
export type DispatchDefinition = { id: number; name: string; inputs: DispatchField[] };
export function WorkflowDispatch({ workflows, disabled, dispatch, close }: { workflows: DispatchDefinition[]; disabled: boolean; dispatch: (id: number, inputs: Record<string, string>) => Promise<boolean>; close: () => void }) {
  const t = useWebT();
  const [selected, setSelected] = useState("");
  const [values, setValues] = useState<Record<string, string>>({});
  const [armed, setArmed] = useState(false);
  const workflow = workflows.find((flow) => String(flow.id) === selected);
  const choose = (id: string) => { setSelected(id); setArmed(false); const item = workflows.find((flow) => String(flow.id) === id); setValues(Object.fromEntries((item?.inputs ?? []).filter((field) => field.defaultValue !== undefined).map((field) => [field.name, field.defaultValue ?? ""]))); };
  const ready = workflow && workflow.inputs.every((field) => !field.required || !!values[field.name] || field.defaultValue !== undefined);
  return <div className="space-y-2">
    <label className="block">{t("pullRequestPanel.workflowDispatchWorkflow")} <select aria-label={t("pullRequestPanel.workflowDispatchWorkflow")} className="w-full rounded border border-border bg-background text-foreground" value={selected} onChange={(event) => choose(event.target.value)}><option value="">{t("pullRequestPanel.workflowDispatchChoose")}</option>{workflows.map((flow) => <option key={flow.id} value={flow.id}>{flow.name}</option>)}</select></label>
    {workflow?.inputs.map((field) => <label className="block" key={field.name}>{field.description || field.name}{field.required ? " *" : ""}{field.type === "choice" || field.type === "boolean" ? <select aria-label={field.description || field.name} className="w-full rounded border border-border bg-background text-foreground" value={values[field.name] ?? ""} onChange={(event) => { setValues({ ...values, [field.name]: event.target.value }); setArmed(false); }}><option value="">{t("pullRequestPanel.workflowDispatchChoose")}</option>{(field.type === "boolean" ? ["true", "false"] : field.options ?? []).map((option) => <option key={option} value={option}>{option}</option>)}</select> : <input aria-label={field.description || field.name} className="w-full rounded border border-border bg-background text-foreground" type={field.type === "number" ? "number" : "text"} value={values[field.name] ?? ""} maxLength={1024} onChange={(event) => { setValues({ ...values, [field.name]: event.target.value }); setArmed(false); }} />}</label>)}
    {workflows.length === 0 ? <div>{t("pullRequestPanel.workflowDispatchEmpty")}</div> : null}
    <div className="flex gap-2"><Button type="button" size="xs" disabled={disabled || !ready} onClick={() => { if (!workflow) return; if (!armed) { setArmed(true); return; } setArmed(false); void dispatch(workflow.id, values).then((ok) => { if (ok) close(); }); }}>{t(armed ? "pullRequestPanel.workflowDispatchConfirm" : "pullRequestPanel.workflowDispatchRun")}</Button><Button type="button" size="xs" variant="outline" onClick={close}>{t("pullRequestPanel.workflowDispatchCancel")}</Button></div>
  </div>;
}
