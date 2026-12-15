// One lazy surface for the thread board (Cycle 06): the right panel's Board pane, its needs-you count and the post-move
// join offer load as one chunk, and the thread route holds one lazy component for every place (first-frame budget,
// apps/web/scripts/check-entry-bundle.mjs).
import { BoardOverview, type BoardOverviewProps } from "./BoardOverview.tsx";
import { BoardTabCount, type BoardTabCountProps } from "./BoardTabCount.tsx";

export { offerJoinBoard } from "./JoinBoardToast.tsx";

export type BoardSurfaceProps = ({ readonly part: "count" } & BoardTabCountProps) | ({ readonly part: "panel" } & BoardOverviewProps);

export default function BoardSurface(props: BoardSurfaceProps) {
  return props.part === "count" ? <BoardTabCount {...props} /> : <BoardOverview {...props} />;
}
