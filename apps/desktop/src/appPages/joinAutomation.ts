// The browser tabs of a thread and the pages of its apps behind one port. What a call names decides where it goes, and a call
// that names no app goes to the browser, which knows no page of an app.
import type { AutomationPort } from "../preview/automation/AutomationPort.ts";
import { changedApp, namesApp } from "./appPageRelay.ts";

interface Source {
  readonly epoch: string;
  portFor(threadKey: string): AutomationPort;
  openAgentTabs?(): ReturnType<NonNullable<import("../screen/ScreenRelay.ts").ScreenRelayDeps["automation"]["openAgentTabs"]>>;
}

type StepStarts = (threadKey: string, page: string) => (() => void) | undefined;

function joinPorts(browser: AutomationPort, apps: AutomationPort, stepStarts: (page: string) => (() => void) | undefined): AutomationPort {
  const both: Partial<AutomationPort> = {
    subscribe: (...args) => {
      const offs = [browser.subscribe(...args), apps.subscribe(...args)];
      return () => offs.forEach((off) => off());
    },
    stepStarts: (request) => {
      const page = changedApp(request);
      return page === null ? undefined : stepStarts(page);
    },
    dispose: () => [browser, apps].forEach((port) => port.dispose()),
    receipt: (id) => {
      const own = apps.receipt(id);
      return own.kind === "unknown" ? browser.receipt(id) : own;
    },
    // A run that ended lets go of the pages of apps as well.
    releaseClaimedTabs: (through) => {
      const released = [browser, apps].map((port) => port.releaseClaimedTabs?.(through) === true);
      return released.includes(true);
    },
  };
  return new Proxy(browser, {
    get(target, name: keyof AutomationPort) {
      const joined = both[name];
      if (joined !== undefined) return joined;
      const value: unknown = Reflect.get(target, name, target);
      if (typeof value !== "function") return value;
      return (...args: unknown[]) => {
        const port = args.some(namesApp) ? apps : target;
        return (port[name] as (...args: unknown[]) => unknown).apply(port, args);
      };
    },
  });
}

export function joinAutomation<Browser extends Source>(browser: Browser, apps: Source, stepStarts: StepStarts): Browser {
  return {
    ...browser,
    portFor: (threadKey: string) => joinPorts(browser.portFor(threadKey), apps.portFor(threadKey), (page) => stepStarts(threadKey, page)),
    openAgentTabs: () => [...(browser.openAgentTabs?.() ?? []), ...(apps.openAgentTabs?.() ?? [])],
  };
}
