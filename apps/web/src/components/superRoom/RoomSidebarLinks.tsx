import { Link } from "@tanstack/react-router";
import { useGT } from "gt-react";
import { MessagesSquareIcon } from "../solar";
import { useProjects } from "../../state/entities";
import { useSuperRooms } from "./roomDirectory";

export function RoomSidebarLinks({
  scope,
  query = "",
}: {
  scope?: ReadonlySet<string> | null;
  query?: string;
}) {
  const gt = useGT();
  const projects = useProjects();
  return useSuperRooms().map(({ environmentId, projectId }) => {
    const project = projects.find((p) => p.environmentId === environmentId && p.id === projectId);
    if (!project || (scope && !scope.has(environmentId + ":" + projectId))) return null;
    const name = gt("Super room") + (project.isScratch ? "" : " · " + project.title);
    if (!name.toLocaleLowerCase().includes(query.trim().toLocaleLowerCase())) return null;
    return (
      <Link
        key={environmentId + ":" + projectId}
        to="/super-room/$roomEnvironmentId/$projectId"
        params={{ roomEnvironmentId: environmentId, projectId }}
        activeProps={{ "aria-current": "page", className: "bg-sidebar-row-hover" }}
        className="mx-1 flex min-h-9 items-center gap-2 rounded-md px-2 text-sm font-medium hover:bg-sidebar-row-hover"
      >
        <MessagesSquareIcon className="size-4 shrink-0" aria-hidden="true" />
        <span className="truncate">{name}</span>
      </Link>
    );
  });
}
