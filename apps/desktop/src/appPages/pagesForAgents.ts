// Which page of an app the agent of a thread has, and what GOAT's window hears of its steps there.
import type { BrowserWindow, WebContents } from "electron";
import { runtimeTabIdFor } from "../preview/automation/AutomationPortsContract.ts";
import type { PreviewManager } from "../preview/Manager.ts";

export interface AgentPage {
  readonly owner: WebContents;
  /** What the code for agents gets to see of its contents. */
  readonly guest: WebContents;
  /** The id an agent of its thread reaches it by. */
  readonly tabId: string | null;
  loaded: boolean;
  /** GOAT's window ends it. Another page of the thread, in another window, is the one for agents then. */
  finishing: boolean;
  /** An agent acted there, and the person has not since. */
  isAgents: boolean;
}

/** The longest that a page counts as busy with one step of an agent, which can wait 20 seconds for its target alone. */
const STEP_MS = 60_000;

export function pagesForAgents<Page extends AgentPage>({ agents, pages, windowOf, tell, failed }: {
  readonly agents: Pick<PreviewManager, "setMainWindow" | "createTab" | "registerWebview" | "closeTab" | "setZoomFactor" | "subscribeStateChanges">;
  readonly pages: ReadonlyMap<string, Page>;
  readonly windowOf: (contents: WebContents) => BrowserWindow | null;
  readonly tell: (page: Page, type: "stepStarts" | "stepEnds") => void;
  readonly failed: (what: string) => (error: unknown) => void;
}) {
  const byTab = new Map<string, Page>();
  let agentWindow: BrowserWindow | undefined;
  /** The tabs that the person has now. Every step of an agent is refused there. */
  const ofPerson = new Set<string>();
  agents.subscribeStateChanges((tabId, { controller }) => void (controller === "human" ? ofPerson.add(tabId) : ofPerson.delete(tabId)));
  /** Two windows can show one thread. Its agent works in the page that opened last and goes on. */
  const bindLatest = async (tabId: string): Promise<void> => {
    const ofTab = [...pages.values()].filter((each) => each.tabId === tabId && each.loaded);
    const page = ofTab.findLast(({ finishing }) => !finishing) ?? ofTab.at(-1);
    const bound = byTab.get(tabId);
    if (bound === page) return;
    if (bound) {
      byTab.delete(tabId);
      ofPerson.delete(tabId);
      await agents.closeTab(tabId).catch(failed("letting go of a page"));
      return bindLatest(tabId);
    }
    const win = !page || page.owner.isDestroyed() ? null : windowOf(page.owner);
    if (!page || !win) return;
    byTab.set(tabId, page);
    if (win !== agentWindow) agents.setMainWindow(win);
    agentWindow = win;
    try {
      await agents.createTab(tabId);
      // All pages of apps have one zoom, as pages of one site have. A rounded one would be seen in the page on screen.
      await agents.setZoomFactor(tabId, page.owner.getZoomFactor(), "exact");
      await agents.registerWebview(tabId, page.guest.id);
    } catch (error) {
      failed("opening a page for agents")(error);
    }
  };
  let binding = Promise.resolve();
  const isWithPerson = ({ tabId }: Page) => tabId !== null && ofPerson.has(tabId);
  return {
    isWithPerson,
    /** After a page opened, ended or changed. One after the other, or the tab of one page could close that of the next. */
    bind: ({ tabId }: Page): void => {
      if (tabId !== null) binding = binding.then(() => bindLatest(tabId)).catch(failed("finding the page for agents"));
    },
    /** An agent is about to change something in its page. The page itself cannot tell that from the person, and sees nothing of
        what a script sets. */
    stepStarts: (thread: string, id: string): (() => void) | undefined => {
      const page = byTab.get(runtimeTabIdFor(thread, id) ?? "");
      // A step that is refused is none. Counted as one, it would make what the person types meanwhile the agent's.
      if (!page || isWithPerson(page)) return undefined;
      page.isAgents = true;
      tell(page, "stepStarts");
      let isOver = false;
      const ends = () => {
        clearTimeout(late);
        if (!isOver) tell(page, "stepEnds");
        isOver = true;
      };
      // A page that hangs may never answer, and no limit could end it while an agent is at work there.
      const late = setTimeout(ends, STEP_MS);
      return ends;
    },
  };
}
