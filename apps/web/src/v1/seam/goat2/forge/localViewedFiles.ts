import { loadStoredJson, saveStoredJson } from "@goat2/client";
import { useState } from "react";
import { browserLocalStorage } from "../../../../host/outbox";
import { useWebT } from "../../../../i18n/index";
import { toastManager } from "../../../components/ui/toast";

const STORAGE_KEY = "goat2.pullRequest.localViewed.v1";
const MAX_SCOPES = 100;
const MAX_PATHS = 2000;
type Entry = { scope: string; paths: string[] };

function readEntries(): Entry[] {
  const value = loadStoredJson<unknown>(browserLocalStorage, STORAGE_KEY, () => []);
  if (!Array.isArray(value)) return [];
  return value.filter((entry): entry is Entry => entry !== null && typeof entry === "object" && typeof entry.scope === "string" && Array.isArray(entry.paths) && entry.paths.every((path: unknown) => typeof path === "string")).slice(-MAX_SCOPES).map((entry) => ({ scope: entry.scope, paths: entry.paths.slice(-MAX_PATHS) }));
}

/** Device-local marks, scoped to machine, repository, pull request and immutable head. */
export function useLocalViewedFiles(scope: string | null) {
  const t = useWebT();
  const [state, setState] = useState(() => ({ scope, paths: scope ? readEntries().find((entry) => entry.scope === scope)?.paths ?? [] : [] }));
  if (state.scope !== scope) setState({ scope, paths: scope ? readEntries().find((entry) => entry.scope === scope)?.paths ?? [] : [] });
  const paths = state.scope === scope ? state.paths : [];
  const update = (changed: string[], viewed: boolean) => {
    if (!scope) return;
    const next = new Set(paths);
    for (const path of changed) { if (viewed) next.add(path); else next.delete(path); }
    const bounded = [...next].slice(-MAX_PATHS);
    setState({ scope, paths: bounded });
    const entries = readEntries().filter((entry) => entry.scope !== scope);
    if (!saveStoredJson(browserLocalStorage, STORAGE_KEY, [...entries, { scope, paths: bounded }].slice(-MAX_SCOPES))) {
      toastManager.add({ type: "error", title: t("pullRequestPanel.actionFailed") });
    }
  };
  return { paths, update };
}
