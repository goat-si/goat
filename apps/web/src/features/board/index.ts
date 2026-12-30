// Thread board data layer (Cycle 06): the board_ws/1 model, the shared per-board store and its React hooks. Pure logic
// and packages only (frontend lattice L3); the board UI lives in src/board/ and loads lazily (src/board/lazy.ts).
export {
  actionableAttention,
  boardIdOf,
  deliveryOf,
  firstNewSeq,
  groupEvents,
  resolveMemberCard,
  splitSeqRefs,
  type AttentionItem,
  type BoardView,
} from "./boardModel.ts";
export { boardSourceFor, runBoardAction, isBoardSource, type BoardSource } from "./boardSource.ts";
export { type BoardSnapshot, type BoardStore, type ResolveState, type ShownAttention } from "./boardState.ts";
export { boardStoreOfThread, useBoard, useBoardSelector } from "./useBoard.ts";
export { useBoardAttention, useBoardAttentionCount } from "./useBoardAttention.ts";
export { useMemberCard, type BoardHostClient } from "./boardClient.ts";
