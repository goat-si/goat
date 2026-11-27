import { createFileRoute } from "@tanstack/react-router";
import { EnvironmentId, ProjectId } from "@goat/contracts";
import { useGT } from "gt-react";
import { RoomContent } from "../components/superRoom/ProjectSuperRoom";
import { WorkspacePageHeader } from "../components/WorkspacePageHeader";
import { SidebarInset, SidebarTrigger } from "../components/ui/sidebar";
import { useProjects } from "../state/entities";
import { isElectron } from "../env";

export const Route = createFileRoute("/_chat/super-room/$roomEnvironmentId/$projectId")({
  component: SuperRoomPage,
});

function SuperRoomPage() {
  const params = Route.useParams();
  const environmentId = EnvironmentId.make(params.roomEnvironmentId);
  const projectId = ProjectId.make(params.projectId);
  const project = useProjects().find(
    (p) => p.environmentId === environmentId && p.id === projectId,
  );
  const gt = useGT();
  return (
    <SidebarInset className="h-dvh min-w-0 overflow-hidden">
      <WorkspacePageHeader electron={isElectron}>
        <SidebarTrigger />
        <h1 className="truncate text-sm font-medium">
          {gt("Super room")}
          {project && !project.isScratch ? " · " + project.title : ""}
        </h1>
      </WorkspacePageHeader>
      <RoomContent
        key={environmentId + ":" + projectId}
        environmentId={environmentId}
        projectId={projectId}
      />
    </SidebarInset>
  );
}
