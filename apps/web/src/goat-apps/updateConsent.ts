// The question whether an app may be updated, while it is open. ReleaseUpdateDialog.tsx shows it.
import { create } from "zustand";
import type { AppUpdateDiff } from "./appUpdateDiff.ts";
import { goatAppsStore } from "./GoatAppsStore.ts";

export interface UpdateQuestion {
  readonly name: string;
  readonly diff: AppUpdateDiff;
}

interface UpdateConsentState {
  /** It stays while the dialog closes, so that its words do not go before it. */
  readonly question: UpdateQuestion | null;
  readonly answer: ((agrees: boolean) => void) | null;
}

export const useUpdateConsent = create<UpdateConsentState>()(() => ({ question: null, answer: null }));

let last: Promise<unknown> = Promise.resolve();

/** One question after the other. False: the person stays with the installed version, or the host is another one by now. */
export function askForUpdateConsent(question: UpdateQuestion): Promise<boolean> {
  const { generation } = goatAppsStore;
  const asked = last.then(() => new Promise<boolean>((resolve) => {
    if (generation !== goatAppsStore.generation) return resolve(false);
    const stop = goatAppsStore.subscribe(() => { if (generation !== goatAppsStore.generation) answer(false); });
    const answer = (agrees: boolean) => {
      stop();
      useUpdateConsent.setState({ answer: null });
      resolve(agrees);
    };
    useUpdateConsent.setState({ question, answer });
  }));
  last = asked;
  return asked;
}
