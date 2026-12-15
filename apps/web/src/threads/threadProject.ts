// The open thread's header project name (gap G21; v1 ChatHeader.tsx:133 @916b5ccc1b2 shows activeProject.title). A card
// carries its host project's id (start_thread projectId, C5-22); the header shows that project's title from the host's
// projects (subscribe_projects). The folder name is the fallback only when the thread has no project the host lists:
// a card without projectId, or one whose project the feed does not hold (not loaded yet, deleted), never the raw id.
import { cardProjectLabel, type FolderPlacementCard, type Project } from "@goat2/contracts-rs";

export function threadProjectLabel(
  card: FolderPlacementCard,
  projects: ReadonlyArray<Pick<Project, "id" | "title" | "deletedAt">>,
): string {
  const project = card.projectId === null ? undefined : projects.find((p) => p.id === card.projectId && p.deletedAt === null);
  return cardProjectLabel(card, project?.title) ?? "";
}
