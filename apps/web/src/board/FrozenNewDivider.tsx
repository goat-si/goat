// The "new" divider (Cycle 06): placed before the first event after the read position pinned when the board opened.
// The pin never moves while the board stays open, so reading does not make the divider jump.
import { useWebT } from "../i18n/index.ts";

export function FrozenNewDivider({ frozenSeq }: { readonly frozenSeq: number }) {
  const t = useWebT();
  return (
    <div className="board-new-divider" role="separator" aria-label={t("board.new")} data-board-new-divider={frozenSeq}>
      <span className="board-new-divider__label">{t("board.new")}</span>
    </div>
  );
}

