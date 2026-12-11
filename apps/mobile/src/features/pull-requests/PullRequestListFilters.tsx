import { useAtomValue } from "@effect/atom-react";
import type { SidebarProjectGroupingMode } from "@goat2/contracts";
import { Atom } from "effect/reactivity";
import { sortProjectsByGroupOrder } from "@goat2/client-runtime/state/project-grouping";
import { useMemo, type ReactNode } from "react";
import { Platform, ScrollView } from "react-native";
import type { MenuProps } from "../../components/ui/Menu.types";
import { useSafeGT } from "../../i18n/safeGT";
import { ListFilterMenu } from "../workspace/ListFilterMenu";
import { usePublishPullRequestFilterMenu } from "./PullRequestFilterMenuContext";
import { environmentProjects } from "../../state/projects";
import { environmentThreadShells } from "../../state/threads";
import { useMobileProjectGroupingSettings } from "../../state/project-grouping";
import { buildHomeProjectScopes, sortHomeProjectScopes } from "../home/homeThreadList";
import {
  DEFAULT_PR_LIST_CONTROLS,
  distinctIgnoringCase,
  includesIgnoringCase,
  pullRequestProjectOrderIsEqual,
  toggledPullRequestLabels,
  type PullRequestListControls,
} from "./pullRequestList";

// A 12dp inset keeps 16dp chips concentric with Android's 28dp ScreenContent corner.
const ROW_STYLE =
  Platform.OS === "android"
    ? { paddingHorizontal: 12, paddingTop: 12, paddingBottom: 8, gap: 8 }
    : { paddingHorizontal: 16, paddingTop: 2, paddingBottom: 10, gap: 8 };
const id = (field: string, value: string) => JSON.stringify([field, value]);
function choices(field: string, options: Readonly<Record<string, string>>, selected: string) {
  return Object.entries(options).map(([value, title]) => ({
    id: id(field, value),
    title,
    state: value === selected ? ("on" as const) : ("off" as const),
  }));
}

// Thread shells change on every agent tick; only a changed project order should reach the filters.
const sidebarProjectOrderFamily = Atom.family((mode: SidebarProjectGroupingMode) =>
  Atom.make((get) =>
    sortHomeProjectScopes({
      scopes: buildHomeProjectScopes({
        projects: get(environmentProjects.projectsAtom),
        environmentId: null,
        projectGroupingMode: mode,
      }),
      threads: get(environmentThreadShells.threadShellsAtom),
      pendingTasks: [],
      projectSortOrder: "updated_at",
    }).map((scope) => ({
      memberProjectRefs: scope.projectRefs,
      pinned: scope.pinned,
      archived: scope.archived,
    })),
  ).pipe(Atom.withEquality(pullRequestProjectOrderIsEqual)),
);

function useProjectsInSidebarOrder<Project extends { id: string; environmentId: string }>(
  projects: readonly Project[],
) {
  const { sidebarProjectGroupingMode } = useMobileProjectGroupingSettings();
  const scopes = useAtomValue(sidebarProjectOrderFamily(sidebarProjectGroupingMode));
  return useMemo(() => sortProjectsByGroupOrder(projects, scopes), [projects, scopes]);
}

export function PullRequestListFilters(props: {
  /** Android sidebar rows sit further in than full-width rows; the pills follow them. */
  readonly sidebar?: boolean;
  readonly savedViewsMenu: ReactNode;
  readonly environments: readonly { id: string; label: string }[];
  readonly environmentId: string | null;
  readonly onEnvironmentChange: (id: string | null) => void;
  readonly value: PullRequestListControls;
  readonly onChange: (value: PullRequestListControls) => void;
  readonly authors: readonly string[];
  readonly labels: readonly string[];
  /** Dot colors by lowercased label name, for the labels that have one. */
  readonly labelColors: Readonly<Record<string, string>>;
  readonly projects: readonly { id: string; title: string; environmentId: string }[];
  /** Opens a picker that searches the host, for a label or author no loaded row carries. */
  readonly onSearch: (kind: "labels" | "authors") => void;
}) {
  const gt = useSafeGT();
  const states = {
    open: gt("Open"),
    closed: gt("Closed"),
    merged: gt("Merged"),
    all: gt("All states"),
  } as const;
  const involvement = {
    all: gt("All PRs"),
    reviewing: gt("Your review"),
    authored: gt("By you"),
  } as const;
  const drafts = {
    all: gt("All drafts"),
    only: gt("Drafts only"),
    hide: gt("Hide drafts"),
  } as const;
  const reviews = {
    all: gt("All reviews"),
    approved: gt("Approved"),
    "changes-requested": gt("Changes requested"),
    "review-required": gt("Review required"),
    none: gt("No reviews"),
  } as const;
  const checks = {
    all: gt("All checks"),
    passing: gt("Passing"),
    failing: gt("Failing"),
  } as const;
  const sorts = {
    updated: gt("Recently updated"),
    created: gt("Newest created"),
    oldest: gt("Oldest updated"),
  } as const;
  const { value } = props;
  const projects = useProjectsInSidebarOrder(props.projects);
  const selectedLabels = distinctIgnoringCase(value.filters.labels?.flat() ?? []);
  const author = value.filters.author;
  const select = (event: string) => {
    let selection: unknown;
    try {
      selection = JSON.parse(event);
    } catch {
      return;
    }
    if (
      !Array.isArray(selection) ||
      selection.length !== 2 ||
      typeof selection[0] !== "string" ||
      typeof selection[1] !== "string"
    )
      return;
    const [field, next] = selection;
    switch (field) {
      case "environment":
        if (next === "") props.onEnvironmentChange(null);
        else if (props.environments.some((environment) => environment.id === next))
          props.onEnvironmentChange(next);
        break;
      case "reset":
        props.onChange(DEFAULT_PR_LIST_CONTROLS);
        // The Android header menu also holds the environment, so its reset clears that too.
        if (next === "environment") props.onEnvironmentChange(null);
        break;
      case "state":
        props.onChange({ ...value, state: next as PullRequestListControls["state"] });
        break;
      case "involvement":
        props.onChange({ ...value, involvement: next as PullRequestListControls["involvement"] });
        break;
      case "sort":
        props.onChange({ ...value, sort: next as PullRequestListControls["sort"] });
        break;
      case "upstream":
        props.onChange({ ...value, includeUpstream: next === "include" ? true : undefined });
        break;
      case "project": {
        const project = projects.find(
          (project) => JSON.stringify([project.environmentId, project.id]) === next,
        );
        props.onChange({
          ...value,
          projectId: project?.id,
          projectEnvironmentId: project?.environmentId,
        });
        break;
      }
      case "label": {
        const labels = toggledPullRequestLabels(selectedLabels, next);
        props.onChange({
          ...value,
          filters: {
            ...value.filters,
            labels: labels.length ? labels.map((label) => [label]) : undefined,
          },
        });
        break;
      }
      case "labels":
        props.onChange({ ...value, filters: { ...value.filters, labels: undefined } });
        break;
      case "author":
        props.onChange({ ...value, filters: { ...value.filters, author: next || undefined } });
        break;
      case "search":
        if (next === "labels" || next === "authors") props.onSearch(next);
        break;
      case "draft":
        props.onChange({
          ...value,
          filters: {
            ...value.filters,
            draft: next === "all" ? undefined : (next as "only" | "hide"),
          },
        });
        break;
      case "review":
        props.onChange({
          ...value,
          filters: {
            ...value.filters,
            review:
              next === "all"
                ? undefined
                : (next as NonNullable<PullRequestListControls["filters"]["review"]>),
          },
        });
        break;
      case "checks":
        props.onChange({
          ...value,
          filters: {
            ...value.filters,
            checks: next === "all" ? undefined : (next as "passing" | "failing"),
          },
        });
        break;
    }
  };
  const count =
    Number(value.state !== "open") +
    Number(value.involvement !== "all") +
    Number(Boolean(author)) +
    selectedLabels.length +
    Number(Boolean(value.filters.draft)) +
    Number(Boolean(value.filters.review)) +
    Number(Boolean(value.filters.checks)) +
    Number(Boolean(value.projectId)) +
    Number(Boolean(value.includeUpstream));
  const more: MenuProps["actions"] = [
    {
      id: "drafts",
      title: value.filters.draft ? drafts[value.filters.draft] : gt("Drafts"),
      subactions: choices("draft", drafts, value.filters.draft ?? "all"),
    },
    {
      id: "reviews",
      title: value.filters.review ? reviews[value.filters.review] : gt("Reviews"),
      subactions: choices("review", reviews, value.filters.review ?? "all"),
    },
    {
      id: "checks",
      title: value.filters.checks
        ? value.filters.checks === "passing"
          ? gt("Passing checks")
          : gt("Failing checks")
        : gt("Checks"),
      subactions: choices("checks", checks, value.filters.checks ?? "all"),
    },
    {
      id: "projects",
      title:
        projects.find(
          (project) =>
            project.id === value.projectId && project.environmentId === value.projectEnvironmentId,
        )?.title ?? gt("Project"),
      subactions: choices(
        "project",
        Object.fromEntries([
          ["", gt("All projects")],
          ...projects.map((project) => [
            JSON.stringify([project.environmentId, project.id]),
            project.title,
          ]),
        ]),
        value.projectId ? JSON.stringify([value.projectEnvironmentId, value.projectId]) : "",
      ),
    },
    {
      id: id("upstream", value.includeUpstream ? "" : "include"),
      title: gt("Include upstream repos"),
      state: value.includeUpstream ? "on" : "off",
    },
    { id: "sort", title: sorts[value.sort], subactions: choices("sort", sorts, value.sort) },
  ];
  const reset = (withEnvironment: boolean): MenuProps["actions"][number] => ({
    id: id("reset", withEnvironment ? "environment" : ""),
    title: gt("Reset filters"),
    attributes: {
      disabled:
        count === 0 &&
        value.sort === "updated" &&
        (!withEnvironment || props.environmentId === null),
    },
  });
  const labels = distinctIgnoringCase([...selectedLabels, ...props.labels]).slice(0, 60);
  const authors = distinctIgnoringCase([
    ...(author && author !== "me" ? [author] : []),
    ...props.authors,
  ]).slice(0, 60);
  const environmentActions = choices(
    "environment",
    Object.fromEntries([
      ["", gt("All environments")],
      ...props.environments.map((environment) => [environment.id, environment.label]),
    ]),
    props.environmentId ?? "",
  );
  const stateActions = choices("state", states, value.state);
  const involvementActions = choices("involvement", involvement, value.involvement);
  const labelActions: MenuProps["actions"] = [
    { id: id("search", "labels"), title: gt("Search labels…"), image: "magnifyingglass" },
    {
      id: id("labels", ""),
      title: gt("All labels"),
      state: selectedLabels.length ? "off" : "on",
    },
    ...labels.map((label) => {
      const color = props.labelColors[label.toLowerCase()];
      return {
        id: id("label", label),
        title: label,
        state: includesIgnoringCase(selectedLabels, label) ? ("on" as const) : ("off" as const),
        ...(color ? { image: "circle.fill", imageColor: color } : {}),
      };
    }),
  ];
  const authorActions: MenuProps["actions"] = [
    { id: id("search", "authors"), title: gt("Search authors…"), image: "magnifyingglass" },
    ...choices(
      "author",
      Object.fromEntries([
        ["", gt("All authors")],
        ["me", gt("Me")],
        ...authors.map((login) => [login, login]),
      ]),
      author ?? "",
    ),
  ];
  const customized = count > 0 || value.sort !== "updated" || props.environmentId !== null;
  // The Android header's filter button opens every filter.
  const headerMenu =
    Platform.OS === "android"
      ? {
          actions: [
            { id: "environment", title: gt("Environment"), subactions: environmentActions },
            { id: "state", title: gt("State"), subactions: stateActions },
            { id: "involvement", title: gt("Involvement"), subactions: involvementActions },
            { id: "labels", title: gt("Labels"), subactions: labelActions },
            { id: "author", title: gt("Author"), subactions: authorActions },
            ...more,
            reset(true),
          ],
          onSelect: select,
          customized,
        }
      : null;
  usePublishPullRequestFilterMenu(headerMenu);
  return (
    <ScrollView
      horizontal
      showsHorizontalScrollIndicator={false}
      // In the Android sidebar the first pill lines up with the rows' content instead
      // (8dp row margin + 12dp padding).
      contentContainerStyle={
        props.sidebar && Platform.OS === "android"
          ? { ...ROW_STYLE, paddingHorizontal: 20 }
          : ROW_STYLE
      }
    >
      {props.savedViewsMenu}
      {Platform.OS === "android" ? null : (
        <ListFilterMenu
          label={count ? String(count) : gt("Filters")}
          icon
          active={count > 0}
          accessibilityLabel={
            count ? gt("Filters, {count} active", { count }) : gt("More filters")
          }
          actions={[...more, reset(false)]}
          onSelect={select}
        />
      )}
      {props.environments.length > 1 ? (
        <ListFilterMenu
          label={
            props.environments.find((environment) => environment.id === props.environmentId)
              ?.label ?? gt("All environments")
          }
          accessibilityLabel={gt("Choose pull request environment")}
          actions={environmentActions}
          onSelect={select}
        />
      ) : null}
      <ListFilterMenu
        label={states[value.state]}
        active={value.state !== "open"}
        accessibilityLabel={gt("Filter by state")}
        actions={stateActions}
        onSelect={select}
      />
      <ListFilterMenu
        label={involvement[value.involvement]}
        active={value.involvement !== "all"}
        accessibilityLabel={gt("Filter by involvement")}
        actions={involvementActions}
        onSelect={select}
      />
      <ListFilterMenu
        label={
          selectedLabels.length
            ? gt("Labels {count}", { count: selectedLabels.length })
            : gt("Labels")
        }
        active={selectedLabels.length > 0}
        accessibilityLabel={gt("Filter by label")}
        actions={labelActions}
        onSelect={select}
      />
      <ListFilterMenu
        label={author === "me" ? gt("By you") : (author ?? gt("Author"))}
        active={Boolean(author)}
        accessibilityLabel={gt("Filter by author")}
        actions={authorActions}
        onSelect={select}
      />
    </ScrollView>
  );
}
