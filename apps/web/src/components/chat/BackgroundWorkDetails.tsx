import type { OrchestrationV2PendingBackgroundTask } from "@goat2/contracts";
import { useWebLocale, useWebT } from "~/composer/webI18n";
import { backgroundWorkHoldsCompletion } from "@goat2/client/runtime/shared/orchestrationV2PendingBackgroundWork";
import { Button } from "../ui/button";
import {
  Dialog,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
  DialogTrigger,
} from "../ui/dialog";
import { ShellCommandBlock } from "./ShellCommandBlock";

export function BackgroundWorkDetails({
  tasks,
}: {
  readonly tasks: ReadonlyArray<OrchestrationV2PendingBackgroundTask>;
}) {
  // GOAT 2: these words in the UI language (GOAT 1's own translations, copied into GOAT 2's catalogs).
  const t = useWebT();
  const locale = useWebLocale();
  // "Started {time}": the words around the time element, in the language's own order.
  const [startedBefore = "", startedAfter = ""] = t("backgroundWork.started", { time: "\u0000" }).split("\u0000");
  return (
    <Dialog>
      <DialogTrigger render={<Button size="xs" variant="ghost" />}>{t("backgroundWork.details")}</DialogTrigger>
      <DialogPopup>
        <DialogHeader>
          <DialogTitle>{t("backgroundWork.title")}</DialogTitle>
        </DialogHeader>
        <DialogPanel>
          <div className="space-y-5">
            {tasks.map((task) => (
              <section key={task.taskId} className="space-y-2 text-sm">
                <h3 className="font-medium">
                  {task.description && task.description !== task.command
                    ? task.description
                    : task.command
                      ? t("backgroundWork.command")
                      : task.kind.replaceAll("_", " ")}
                </h3>
                <p className="text-xs text-muted-foreground">
                  {task.kind === "workflow" ? `${t("backgroundWork.workflow")} · ` : null}
                  {backgroundWorkHoldsCompletion([task]) ? t("backgroundWork.waiting") : t("backgroundWork.running")}
                </p>
                {task.startedAt ? (
                  <p className="text-xs text-muted-foreground">
                    {startedBefore}
                    <time dateTime={task.startedAt}>
                      {new Date(task.startedAt).toLocaleString(locale)}
                    </time>
                    {startedAfter}
                  </p>
                ) : null}
                {task.command ? (
                  <div className="rounded-md border border-border bg-muted/20 p-3 font-mono text-xs whitespace-pre-wrap break-words">
                    <ShellCommandBlock command={task.command} />
                  </div>
                ) : null}
              </section>
            ))}
          </div>
        </DialogPanel>
      </DialogPopup>
    </Dialog>
  );
}
