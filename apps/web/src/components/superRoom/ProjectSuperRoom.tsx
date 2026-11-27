import type { EnvironmentId, ProjectId } from "@goat/contracts";
import { useGT } from "gt-react";
import { lazy, Suspense, useState } from "react";
import { Button } from "../ui/button";
import {
  Dialog,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
  DialogTrigger,
} from "../ui/dialog";

const RoomPanel = lazy(() => import("./RoomPanel"));
type Target = { environmentId: EnvironmentId; projectId: ProjectId };

export function ProjectSuperRoom({ environmentId, projectId, title }: Target & { title: string }) {
  const gt = useGT();
  const [open, setOpen] = useState(false);
  return (
    <Dialog open={open} onOpenChange={setOpen}>
      <DialogTrigger
        render={<Button size="sm" variant="outline" className="pointer-events-auto" />}
      >
        {gt("Super room")}
      </DialogTrigger>
      <DialogPopup className="w-full sm:max-w-2xl">
        <DialogHeader>
          <DialogTitle>
            {gt("Super room")} · {title}
          </DialogTitle>
        </DialogHeader>
        {open && (
          <Suspense fallback={<DialogPanel role="status">{gt("Loading…")}</DialogPanel>}>
            <RoomPanel
              key={environmentId + ":" + projectId}
              environmentId={environmentId}
              projectId={projectId}
              close={() => setOpen(false)}
            />
          </Suspense>
        )}
      </DialogPopup>
    </Dialog>
  );
}
