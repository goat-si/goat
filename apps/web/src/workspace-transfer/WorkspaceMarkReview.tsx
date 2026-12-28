// Why a chat is marked as holding Google Workspace data, and taking the mark off when it is not true. The host looks and
// decides; what the chat used or received stays on it.
import { useId, useState } from "react";
import type { GoogleWorkspaceMarkFinding } from "@goat2/contracts-rs";
import { Button } from "../components/ui/button.tsx";
import { Checkbox } from "../components/ui/checkbox.tsx";
import "../i18n/groups/workspaceTransfer.ts";
import { useWebT } from "../i18n/index.ts";
import { reviewWorkspaceMark } from "./workspaceMarks.ts";
import { workspaceAppNames } from "./workspaceRefusal.ts";

type Look = { readonly kind: "none" | "busy" | "failed" | "cleared" } | { readonly kind: "found"; readonly findings: readonly GoogleWorkspaceMarkFinding[]; readonly kept: boolean };

const BASIS = {
  used_here: "workspaceTransfer.basis.usedHere",
  received: "workspaceTransfer.basis.received",
  not_found: "workspaceTransfer.basis.notFound",
  unproven: "workspaceTransfer.basis.unproven",
} as const;

export function WorkspaceMarkReview({ threadId, onCleared }: { readonly threadId: string; readonly onCleared?: () => void }) {
  const t = useWebT();
  const boxId = useId();
  const [look, setLook] = useState<Look>({ kind: "none" });
  const [sure, setSure] = useState(false);

  const ask = async (clear: readonly string[] = []) => {
    setLook({ kind: "busy" });
    const answer = await reviewWorkspaceMark(threadId, clear, sure);
    if (answer.kind === "failed") return setLook({ kind: "failed" });
    if (answer.findings.length === 0) {
      setLook({ kind: "cleared" });
      onCleared?.();
      return;
    }
    setLook({ kind: "found", findings: answer.findings, kept: answer.kind === "kept" });
  };

  if (look.kind === "cleared") return <p role="status" data-workspace-mark-cleared="" className="text-xs text-muted-foreground">{t("workspaceTransfer.cleared")}</p>;
  if (look.kind !== "found") {
    return (
      <div className="flex flex-wrap items-center gap-2">
        <Button size="xs" variant="outline" disabled={look.kind === "busy"} data-workspace-mark-check="" onClick={() => void ask()}>
          {t(look.kind === "busy" ? "workspaceTransfer.checking" : "workspaceTransfer.check")}
        </Button>
        {look.kind === "failed" ? <span role="alert" className="text-xs text-muted-foreground">{t("workspaceTransfer.checkFailed")}</span> : null}
      </div>
    );
  }
  const open = look.findings.filter((finding) => finding.basis === "not_found" || finding.basis === "unproven");
  const unproven = open.some((finding) => finding.basis === "unproven");
  return (
    <div data-workspace-mark-findings="" className="flex flex-col gap-2">
      <ul className="m-0 flex list-none flex-col gap-1 p-0">
        {look.findings.map((finding) => (
          <li key={finding.connectorId} data-workspace-mark-basis={finding.basis} className="text-xs leading-relaxed text-muted-foreground">
            <span className="text-foreground">{workspaceAppNames([finding.connectorId])}</span>{" "}
            {t(BASIS[finding.basis], { chat: finding.sourceTitle ?? t("workspaceTransfer.anotherChat") })}
          </li>
        ))}
      </ul>
      {look.kept ? <p role="alert" className="m-0 text-xs text-muted-foreground">{t("workspaceTransfer.kept")}</p> : null}
      {unproven ? (
        <label htmlFor={boxId} className="flex items-start gap-2 text-xs leading-relaxed text-foreground">
          <Checkbox id={boxId} checked={sure} data-workspace-mark-sure="" onCheckedChange={(value) => setSure(value === true)} />
          <span>{t("workspaceTransfer.sure")}</span>
        </label>
      ) : null}
      {open.length > 0 ? (
        <div>
          <Button size="xs" variant="outline" disabled={unproven && !sure} data-workspace-mark-clear="" onClick={() => void ask(open.map((finding) => finding.connectorId))}>
            {t("workspaceTransfer.clear", { apps: workspaceAppNames(open.map((finding) => finding.connectorId)) })}
          </Button>
        </div>
      ) : null}
    </div>
  );
}
