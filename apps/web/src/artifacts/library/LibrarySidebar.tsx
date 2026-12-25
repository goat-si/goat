// The Artifacts page's sidebar while browsing: the four views, and what the library holds by purpose, kind, project and
// machine, each with the number of artifacts it would show.
import { useState, type ReactNode } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import { ARTIFACT_LIBRARY_VIEWS } from "../../host/artifacts.ts";
import { useWebLocale, useWebT } from "../../i18n/index.ts";
import { ArtifactKindIcon, ArtifactStarIcon } from "../ArtifactIcons.tsx";
import { LibraryArchiveIcon, LibraryClockIcon, LibraryGridIcon } from "./LibraryIcons.tsx";
import { kindName, purposeName } from "./libraryNames.ts";
import { machineKey, sameProject, type LibraryCounts } from "./libraryModel.ts";
import { setLibraryState, type LibraryState } from "./libraryState.ts";

const SHORT = 6;
const VIEW_ICONS = { all: <LibraryGridIcon />, opened: <LibraryClockIcon />, starred: <ArtifactStarIcon size={16} />, archived: <LibraryArchiveIcon /> } as const;

interface Choice {
  readonly key: string;
  readonly label: string;
  /** Undefined while it is not known. */
  readonly count: number | undefined;
  readonly icon?: ReactNode;
  readonly pressed: boolean;
  readonly choose: () => void;
}

function ChoiceRow({ choice }: { readonly choice: Choice }) {
  const locale = useWebLocale();
  return (
    <li>
      <button type="button" className="library-choice" data-library-choice={choice.key} aria-pressed={choice.pressed} data-empty={choice.count === 0 ? "" : undefined} onClick={choice.choose}>
        {choice.icon}
        <span className="library-choice-label">{choice.label}</span>
        <span className="library-choice-count">{choice.count?.toLocaleString(locale)}</span>
      </button>
    </li>
  );
}

function ChoiceSection({ title, choices }: { readonly title: string; readonly choices: readonly Choice[] }) {
  const t = useWebT();
  const [all, setAll] = useState(false);
  if (choices.length === 0) return null;
  // The chosen one stays in sight in the short list.
  const shown = all || choices.length <= SHORT + 1 ? choices : choices.filter((choice, i) => i < SHORT || choice.pressed);
  return (
    <section>
      <h3 className="library-section">{title}</h3>
      <ul>
        {shown.map((choice) => <ChoiceRow key={choice.key} choice={choice} />)}
        {choices.length > SHORT + 1 ? (
          <li><button type="button" className="library-choice library-choice-more" aria-expanded={all} onClick={() => setAll(!all)}>{all ? t("artifacts.library.less") : t("artifacts.library.more", { count: choices.length - shown.length })}</button></li>
        ) : null}
      </ul>
    </section>
  );
}

interface LibrarySidebarProps {
  readonly state: LibraryState;
  readonly counts: LibraryCounts | null;
  readonly machines: readonly (MachineRef | null)[];
}

export function LibrarySidebar({ state, counts, machines }: LibrarySidebarProps) {
  const t = useWebT();
  /** The counted values, and the chosen one when nothing is counted for it. */
  const valuesOf = (counted: readonly { readonly value: string; readonly count: number }[] | undefined, chosen: string) => {
    const values = counted ?? [];
    return chosen === "" || values.some((one) => one.value === chosen) ? values : [...values, { value: chosen, count: 0 }];
  };
  const purposes = valuesOf(counts?.byPurpose, state.purpose).map(({ value, count }): Choice => ({
    key: "purpose:" + value, label: purposeName(value, t), count, pressed: state.purpose === value,
    choose: () => setLibraryState({ purpose: state.purpose === value ? "" : value }),
  }));
  const kinds = valuesOf(counts?.byKind, state.kind).map(({ value, count }): Choice => ({
    key: "kind:" + value, label: kindName(value, t), count, icon: <ArtifactKindIcon kind={value} size={16} />, pressed: state.kind === value,
    choose: () => setLibraryState({ kind: state.kind === value ? "" : value }),
  }));
  const counted = counts?.projects ?? [];
  const chosen = state.project;
  const projects = (chosen === null || counted.some((one) => sameProject(one, chosen)) ? counted : [...counted, { ...chosen, count: 0 }]).map((project): Choice => ({
    key: "project:" + project.key, label: project.title, count: project.count, pressed: chosen !== null && sameProject(project, chosen),
    choose: () => setLibraryState({ project: chosen !== null && sameProject(project, chosen) ? null : { key: project.key, title: project.title, ids: project.ids } }),
  }));
  const places = machines.length < 2 ? [] : machines.map((machine): Choice => {
    const key = machineKey(machine);
    return {
      key: "machine:" + key, label: machine === null ? t("artifacts.list.thisMachine") : machine.name || machine.nodeId, count: counts?.byMachine.get(key), pressed: state.machine === key,
      choose: () => setLibraryState({ machine: state.machine === key ? "" : key }),
    };
  });
  return (
    <nav className="library-sidebar" data-artifacts-sidebar="" aria-label={t("artifacts.library.browse")}>
      <ul>
        {ARTIFACT_LIBRARY_VIEWS.map((view) => (
          <ChoiceRow key={view} choice={{ key: "view:" + view, label: t(`artifacts.library.view.${view}`), count: counts?.byView.get(view), icon: VIEW_ICONS[view], pressed: state.view === view, choose: () => setLibraryState({ view }) }} />
        ))}
      </ul>
      <ChoiceSection title={t("artifacts.library.section.purpose")} choices={purposes} />
      <ChoiceSection title={t("artifacts.filters.kind")} choices={kinds} />
      <ChoiceSection title={t("artifacts.filters.project")} choices={projects} />
      <ChoiceSection title={t("artifacts.filters.machine")} choices={places} />
    </nav>
  );
}
