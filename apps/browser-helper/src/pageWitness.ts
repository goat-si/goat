// In-page wait and action witness for headless tabs: the shared scripts from @goat2/secret-redaction, run in the
// helper's isolated world with awaitPromise. A failed or interrupted run (navigation, closed page) answers null.
import {
  pageWaitExpression,
  pageWitnessExpression,
  parsePageActionWitness,
  parsePageWaitResult,
  type PageActionWitness,
  type PageWaitArgs,
  type PageWaitResult,
  type PageWitnessArgs,
} from "@goat2/secret-redaction";

export function createPageWitnessMethods(runAwaited: (expression: string) => Promise<unknown>): {
  waitConditionInPage(args: PageWaitArgs): Promise<PageWaitResult | null>;
  actionWitness(args: PageWitnessArgs): Promise<PageActionWitness | null>;
} {
  return {
    async waitConditionInPage(args) {
      try {
        return parsePageWaitResult(await runAwaited(pageWaitExpression(args)));
      } catch {
        return null;
      }
    },
    async actionWitness(args) {
      try {
        return parsePageActionWitness(await runAwaited(pageWitnessExpression(args)));
      } catch {
        return null;
      }
    },
  };
}
