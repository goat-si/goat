import { useAtomValue } from "@effect/atom-react";
import type { EnvironmentId, ProjectId } from "@goat/contracts";
import { useGT } from "gt-react";
import { lazy, Suspense, useState } from "react";
import { serverEnvironment } from "../../state/server";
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

function RoomContent({ environmentId, projectId, close }: Target & { close: () => void }) {
  const gt = useGT();
  const supported = useAtomValue(serverEnvironment.configValueAtom(environmentId), (config) =>
    config ? config.environment.capabilities.superRoom === true : null,
  );
  const loading = <DialogPanel role="status">{gt("Loading…")}</DialogPanel>;
  if (supported === null) return loading;
  if (!supported) {
    return (
      <DialogPanel role="status">
        {gt("Update this environment’s GOAT server to use Super room.")}
      </DialogPanel>
    );
  }
  return (
    <Suspense fallback={loading}>
      <RoomPanel environmentId={environmentId} projectId={projectId} close={close} />
    </Suspense>
  );
}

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
          <RoomContent
            key={environmentId + ":" + projectId}
            environmentId={environmentId}
            projectId={projectId}
            close={() => setOpen(false)}
          />
        )}
      </DialogPopup>
    </Dialog>
  );
}
