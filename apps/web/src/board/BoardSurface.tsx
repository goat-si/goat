// One lazy surface for the thread board (Cycle 06): the header entry, the overview and the post-move join offer load as
// one chunk, and the thread route holds one lazy component for both places (first-frame budget,
// apps/web/scripts/check-entry-bundle.mjs).
import { BoardEntry, type BoardEntryProps } from "./BoardEntry.tsx";
import { BoardOverview, type BoardOverviewProps } from "./BoardOverview.tsx";

export { offerJoinBoard } from "./JoinBoardToast.tsx";

export type BoardSurfaceProps = ({ readonly part: "entry" } & BoardEntryProps) | ({ readonly part: "overview" } & BoardOverviewProps);

export default function BoardSurface(props: BoardSurfaceProps) {
  return props.part === "entry" ? <BoardEntry {...props} /> : <BoardOverview {...props} />;
}
