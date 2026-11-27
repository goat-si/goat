import { useAtomValue } from "@effect/atom-react";
import type { EnvironmentId, ProjectId } from "@goat/contracts";
import { Link } from "@tanstack/react-router";
import { useGT } from "gt-react";
import { lazy, Suspense } from "react";
import { serverEnvironment } from "../../state/server";
import { Button } from "../ui/button";

const RoomPanel = lazy(() => import("./RoomPanel"));
type Target = { environmentId: EnvironmentId; projectId: ProjectId };

export function RoomContent({ environmentId, projectId }: Target) {
  const gt = useGT();
  const supported = useAtomValue(serverEnvironment.configValueAtom(environmentId), (config) =>
    config
      ? config.environment.capabilities.superRoom === true &&
        config.environment.capabilities.superRoomDirectory === true
      : null,
  );
  const loading = (
    <p role="status" className="p-4">
      {gt("Loading…")}
    </p>
  );
  if (supported === null) return loading;
  if (!supported)
    return (
      <p role="status" className="p-4">
        {gt("Update this environment’s GOAT server to use Super room.")}
      </p>
    );
  return (
    <Suspense fallback={loading}>
      <RoomPanel
        key={environmentId + ":" + projectId}
        environmentId={environmentId}
        projectId={projectId}
      />
    </Suspense>
  );
}

export function ProjectSuperRoom({ environmentId, projectId }: Target) {
  const gt = useGT();
  return (
    <Button
      size="sm"
      variant="outline"
      className="pointer-events-auto"
      render={
        <Link
          to="/super-room/$roomEnvironmentId/$projectId"
          params={{ roomEnvironmentId: environmentId, projectId }}
        />
      }
    >
      {gt("Super room")}
    </Button>
  );
}
