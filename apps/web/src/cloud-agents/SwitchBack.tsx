// Back to the branch the folder was on. The handed-over files leave the folder with the switch, so it names them first.
import { useState } from "react";
import { Button } from "../components/ui/button.tsx";
import { useWebT } from "../i18n/index.ts";
import "../i18n/groups/cloudAgents.ts";

const NAMED = 5;

/** Where the handed-over files are: still changed in the folder, committed on this machine only, or on the remote too. */
export type HandedOver = "folder" | "local" | "remote";

export function SwitchBack({ from, branch, paths, kept, disabled, checkout, onDone }: {
  readonly from: string; readonly branch: string; readonly paths: ReadonlyArray<string>; readonly kept: HandedOver;
  readonly disabled: boolean;
  readonly checkout: (branch: string) => Promise<void>; readonly onDone: () => void;
}) {
  const t = useWebT();
  const [state, setState] = useState<{ readonly busy: boolean; readonly message: string | null }>({ busy: false, message: null });
  const leaving = kept === "folder" ? [] : paths;
  const go = () => {
    setState({ busy: true, message: null });
    checkout(from).then(onDone, (error: unknown) => setState({ busy: false, message: error instanceof Error ? error.message : t("cloudAgents.handoff.gitFailed") }));
  };
  return (
    <div className="flex flex-col items-start gap-2 rounded-lg bg-(--surface-code-well) px-3 py-2.5 text-xs leading-[17px]" data-cloud-switch-back="">
      <p>{leaving.length > 0 ? t(kept === "local" ? "cloudAgents.handoff.backLocal" : "cloudAgents.handoff.backFiles", { branch, from }) : t("cloudAgents.handoff.backPlain", { branch, from })}</p>
      {leaving.length > 0 ? (
        <ul className="wrap-anywhere font-mono text-muted-foreground">
          {leaving.slice(0, NAMED).map((path) => <li key={path}>{path}</li>)}
          {leaving.length > NAMED ? <li className="font-sans">{t("cloudAgents.handoff.backMore", { count: leaving.length - NAMED })}</li> : null}
        </ul>
      ) : null}
      <Button size="xs" variant="outline" disabled={state.busy || disabled} onClick={go}>{t("cloudAgents.handoff.back", { from })}</Button>
      {state.message ? <p role="alert" className="text-(--signal-danger)">{state.message}</p> : null}
    </div>
  );
}
