// One question before a thread's or a bot's session is started over from a menu or a button (clear_session): the context
// cannot be brought back, and a run that is going is stopped with it (host actor/clear_session.rs stop_for_reset). The
// typed /clear command does not ask.
import { cardRunGoing } from "../host/cardSelectors.ts";
import { confirmWithDialogFallback, isConfirmDialogActive } from "../confirmDialog.ts";
import { webT } from "../i18n/index.ts";
import "../i18n/groups/threadMenu.ts";

export async function confirmClearSession(input: {
  /** The thread's title or the bot's name. */
  readonly title: string;
  /** The words of the button that was pressed. */
  readonly action: string;
  /** Reads the card when asked, so the question says what is true at that moment. */
  readonly card: () => Parameters<typeof cardRunGoing>[0];
}): Promise<boolean> {
  if (isConfirmDialogActive()) return false;
  const title = input.title.trim() || webT("thread.confirm.fallbackTitle");
  for (;;) {
    const working = cardRunGoing(input.card());
    const confirmed = await confirmWithDialogFallback(webT(working ? "threadMenu.confirmClearWorking" : "threadMenu.confirmClear", { title }), {
      variant: "destructive",
      labels: { confirm: input.action },
    });
    if (!confirmed) return false;
    // Work that began while the question was open was not named in it.
    if (working || !cardRunGoing(input.card())) return true;
  }
}
