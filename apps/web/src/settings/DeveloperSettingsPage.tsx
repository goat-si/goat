// Settings › Developer (#6D): live client & host diagnostics inside the [data-v1] boundary,
// fed exclusively from live GOAT 2 host selectors, host context, projects feed, and provider entries.
import { useLayoutEffect, useMemo } from "react";
import { setV1Location, V1Boundary } from "@v1/surfaces";
import { DeveloperSettingsScreen, type DeveloperDiagnosticsData } from "@v1/surfaces/settings";
import { useHostContext, useHostSelector } from "../host/HostProvider.tsx";
import { useHostProjects } from "../host/useHostProjects.ts";
import { useProviderEntries, useProvidersRefused } from "../providers/context.tsx";
import { SETTINGS_DEVELOPER_PATH, SETTINGS_PROVIDERS_PATH } from "./SettingsMode.tsx";

export { SETTINGS_DEVELOPER_PATH };

export function DeveloperSettingsMain() {
  const { build, desktop } = useHostContext();
  const snapshot = useHostSelector((s) => ({
    connection: s.connection,
    demo: s.demo,
    everConnected: s.everConnected ?? false,
    disconnectCount: s.disconnectCount ?? 0,
    outboxLength: s.outbox.length,
    fromCache: s.fromCache,
    cardsCaughtUp: s.state.cardsCaughtUp,
    cards: s.state.cards,
    bots: s.state.bots,
  }));
  const { projects, unavailable: projectsUnavailable } = useHostProjects();
  const providerEntries = useProviderEntries();
  const providersRefused = useProvidersRefused();

  useLayoutEffect(() => {
    setV1Location({ pathname: SETTINGS_DEVELOPER_PATH });
    return () => setV1Location({ pathname: SETTINGS_PROVIDERS_PATH });
  }, []);

  const data = useMemo<DeveloperDiagnosticsData>(() => {
    const cards = Object.values(snapshot.cards);
    let activeRunningThreads = 0;
    let needsYouThreads = 0;
    let queuedThreads = 0;
    let failedThreads = 0;
    for (const card of cards) {
      if (card.status === "running") activeRunningThreads += 1;
      else if (card.status === "needs_you") needsYouThreads += 1;
      else if (card.status === "queued") queuedThreads += 1;
      else if (card.status === "failed") failedThreads += 1;
    }

    return {
      transportState: snapshot.connection,
      demoMode: snapshot.demo !== null,
      desktop,
      everConnected: snapshot.everConnected,
      disconnectCount: snapshot.disconnectCount,
      outboxLength: snapshot.outboxLength,
      fromCache: snapshot.fromCache,
      cardsCaughtUp: snapshot.cardsCaughtUp,
      build: build
        ? {
            commit: build.commit,
            branch: build.branch,
            builtAt: build.builtAt,
            ...(build.dirty !== undefined ? { dirty: build.dirty } : {}),
          }
        : null,
      store: {
        threads: cards.length,
        activeRunningThreads,
        needsYouThreads,
        queuedThreads,
        failedThreads,
        bots: Object.keys(snapshot.bots).length,
        projects: projects.length,
        projectsAvailable: projectsUnavailable === null,
      },
      providers:
        providerEntries === null
          ? null
          : providerEntries.map((entry) => ({
              driver: entry.driver,
              enabled: entry.enabled,
              installed: entry.probe.installed,
              probeStatus: entry.probe.status,
              authStatus: entry.probe.auth.status,
            })),
      providersUnavailable: providersRefused !== null,
    };
  }, [build, desktop, projects.length, projectsUnavailable, providerEntries, providersRefused, snapshot]);

  return (
    <V1Boundary
      data-settings-page="developer"
      style={{
        backgroundColor: "var(--background)",
        display: "flex",
        flex: "1 1 0%",
        flexDirection: "column",
        minHeight: 0,
        minWidth: 0,
        overflow: "auto",
        paddingBlock: 28,
      }}
    >
      <DeveloperSettingsScreen data={data} />
    </V1Boundary>
  );
}
