// Shows the board beside a conversation several bots share. The board's code is not part of the first load.
export function showSharedBoard(threadId: string): void {
  import("../board/boardPanel.ts").then(({ openThreadBoard }) => openThreadBoard(threadId), () => undefined);
}
