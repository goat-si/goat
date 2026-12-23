// Settings › Developer (#6D): live client & host diagnostics inside the [data-v1] boundary,
// fed exclusively from live GOAT 2 host selectors, host context, projects feed, and provider entries.
import { DeveloperSettingsScreen, V1Boundary, type DeveloperDiagnosticsData } from "../surfaces.ts";
import { useHostContext, useHostSelector, useOptionalHostClient } from "../host/HostProvider.tsx";
import { penDiagnostics, usePenImplStatus } from "./machines/PenImplLabsRow.tsx";
import { useHostProjects } from "../host/useHostProjects.ts";
import { useProviderEntries, useProvidersRefused } from "../providers/context.tsx";
import { SETTINGS_DEVELOPER_PATH } from "./SettingsMode.tsx";
import { useSettingsV1Location } from "./useSettingsV1Location.ts";

export { SETTINGS_DEVELOPER_PATH };

export function DeveloperSettingsMain({ embedded = false }: { readonly embedded?: boolean | undefined } = {}) {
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
  const pen = usePenImplStatus(useOptionalHostClient());

  useSettingsV1Location(SETTINGS_DEVELOPER_PATH);

  const data = ((): DeveloperDiagnosticsData => {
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
      pen: pen === null ? null : penDiagnostics(pen.status),
    };
  })();

  return (
    <V1Boundary
      data-settings-page="developer"
      style={{
        backgroundColor: "var(--surface-well, var(--background))",
        display: "flex",
        flexDirection: "column",
        minWidth: 0,
        ...(embedded ? { flex: "none" } : { flex: "1 1 0%", minHeight: 0, overflow: "auto" }),
        paddingBlock: embedded ? 16 : 28,
      }}
    >
      <DeveloperSettingsScreen data={data} />
    </V1Boundary>
  );
}
