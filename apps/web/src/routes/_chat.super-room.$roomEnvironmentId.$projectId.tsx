import { useSuperRooms } from "../components/superRoom/roomDirectory";
import { createFileRoute } from "@tanstack/react-router";
import { EnvironmentId, ProjectId } from "@goat/contracts";
import { useGT } from "gt-react";
import { RoomContent } from "../components/superRoom/ProjectSuperRoom";
import { WorkspacePageHeader } from "../components/WorkspacePageHeader";
import { SidebarInset, SidebarTrigger } from "../components/ui/sidebar";
import { useProjects } from "../state/entities";
import { isElectron } from "../env";

export const Route = createFileRoute("/_chat/super-room/$roomEnvironmentId/$projectId")({
  validateSearch: (input: Record<string, unknown>): { roomId?: string } =>
    typeof input.roomId === "string" ? { roomId: input.roomId } : {},
  component: SuperRoomPage,
});

function SuperRoomPage() {
  const { roomId } = Route.useSearch();
  const params = Route.useParams();
  const environmentId = EnvironmentId.make(params.roomEnvironmentId);
  const projectId = ProjectId.make(params.projectId);
  const project = useProjects().find(
    (p) => p.environmentId === environmentId && p.id === projectId,
  );
  const room = useSuperRooms().find(
    (r) => r.environmentId === environmentId && r.projectId === projectId && r.roomId === roomId,
  );
  const gt = useGT();
  return (
    <SidebarInset className="h-dvh min-w-0 overflow-hidden">
      <WorkspacePageHeader electron={isElectron}>
        <SidebarTrigger />
        <h1 className="truncate text-sm font-medium">
          {room?.title ??
            gt("Super room") +
              (room?.ordinal ? " #" + room.ordinal : "") +
              (project && !project.isScratch ? " · " + project.title : "")}
        </h1>
      </WorkspacePageHeader>
      <RoomContent
        key={environmentId + ":" + projectId}
        roomId={roomId}
        environmentId={environmentId}
        projectId={projectId}
      />
    </SidebarInset>
  );
}
