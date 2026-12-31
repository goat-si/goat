import { useId, useState, type CSSProperties } from "react";
import { useHostSettingsFeed } from "../hostSettingsFeed.ts";
import { useWebLocale, useWebT } from "../i18n/index.ts";
import { FAINT, INK, MUTED, text } from "../providers/ui.tsx";
import {
  CARD_STYLE,
  INPUT_STYLE,
  PAGE_SHELL,
  PRIMARY_BUTTON,
  SECONDARY_BUTTON,
  SUBTLE_BOX_STYLE,
} from "./projects/styles.tsx";
import { getRoutinesCopy } from "./routines/copy.ts";
import { createHostRoutinesStore } from "./routines/hostAdapter.ts";
import { GateScriptSection } from "./routines/GateScriptSection.tsx";
import { botsForRoutine } from "./routines/routineForm.ts";
import { RoutineCreatePanel, routineEditStatus } from "./routines/RoutineCreatePanel.tsx";
import { RoutineCreationCard, type RoutineCreationCardProps } from "./routines/RoutineCreationCard.tsx";
import {
  RoutinesGlobalSettingsMain,
  type RoutinesGlobalSettingsMainProps,
} from "./routines/RoutinesGlobalSettingsMain.tsx";
import { PublicWebhookBaseContext } from "./routines/publicWebhookBase.ts";
import { RoutineRowCard } from "./routines/RoutineRowCard.tsx";
import { ComputerHeading, ComputerProblems, ElsewhereList, RemoteRoutineClient, UnreachableComputer, routineComputerGroups, routineCountText, routinesEmptyTitle } from "./routines/RoutinesComputersView.tsx";
import { RoutinesComputerPicker, type RoutinesElsewhere, type RoutinesScope } from "./routines/useRoutinesComputers.tsx";
import { threadKey } from "../host/threadIdentity.ts";
import { TeamRoutinesPanel } from "./routines/TeamRoutinesPanel.tsx";
import { getRoutineStarterTemplates } from "./routines/starterTemplates.ts";
import {
  useRoutinesController,
  type RoutinesController,
} from "./routines/useRoutinesController.ts";
import { SETTINGS_ROUTINES_PATH } from "./SettingsMode.tsx";
import "./routines/routines.css";
import {
  formatRoutineSchedule,
  MIN_ROUTINE_INTERVAL_MS,
  validateTimeOfDay,
  type CreateRoutineInput,
  type RoutineBotOption,
  type RoutineCreatorKind,
  type RoutineEntry,
  type RoutineFixedTimeSchedule,
  type RoutineIntervalSchedule,
  type RoutineLastRunStatus,
  type RoutineNotificationPolicy,
  type RoutineSchedule,
  type RoutineScheduleType,
  type RoutinesListResult,
  type RoutinesMutationResult,
  type RoutinesStorePort,
  type RoutineStatusFilter,
  type RoutineWebhookSchedule,
  type UpdateRoutineInput,
} from "./routines/types.ts";

export {
  createHostRoutinesStore,
  formatRoutineSchedule,
  MIN_ROUTINE_INTERVAL_MS,
  RoutineCreationCard,
  RoutinesGlobalSettingsMain,
  SETTINGS_ROUTINES_PATH,
  validateTimeOfDay,
  type CreateRoutineInput,
  type RoutineBotOption,
  type RoutineCreationCardProps,
  type RoutinesGlobalSettingsMainProps,
  type RoutineCreatorKind,
  type RoutineEntry,
  type RoutineFixedTimeSchedule,
  type RoutineIntervalSchedule,
  type RoutineLastRunStatus,
  type RoutineNotificationPolicy,
  type RoutineSchedule,
  type RoutineScheduleType,
  type RoutinesListResult,
  type RoutinesMutationResult,
  type RoutinesStorePort,
  type RoutineStatusFilter,
  type RoutineWebhookSchedule,
  type UpdateRoutineInput,
};

const WIDE_PAGE_COLUMN: CSSProperties = {
  boxSizing: "border-box",
  width: "100%",
  maxWidth: 960,
  padding: "28px 32px 48px",
  display: "flex",
  flexDirection: "column",
  gap: 18,
};

const STATUS_FILTERS: readonly RoutineStatusFilter[] = ["active", "paused", "all"];

export interface RoutinesSettingsMainProps {
  readonly store?: RoutinesStorePort;
  readonly onOpenThread?: (threadId: string) => void;
  /** Bots a routine can belong to (Main Bot and active members); each row says which one owns it. */
  readonly bots?: readonly RoutineBotOption[];
  /** Opened from a bot's New routine: the new routine form opens bound to this bot chat. */
  readonly draftBotThreadId?: string | null;
  /** The draft was used (saved or cancelled), so a later visit opens no form. */
  readonly onDraftDone?: () => void;
  /** Optional return link when Routines was entered from a bot chat. */
  readonly returnBanner?: {
    readonly targetId: string;
    readonly label: string;
    readonly onReturn: () => void;
    readonly onDismiss: () => void;
  } | null;
  /** External controller supplied by RoutinesMode so the Left Sidebar and main floating well stay in sync. */
  readonly controller?: RoutinesController;
  /** Suppresses duplicate inline search when RoutinesSidebar owns navigation. */
  readonly sidebarManaged?: boolean;
  /** Which computers' routines show; null when only this one's can. */
  readonly scope?: RoutinesScope | null;
  /** Other computers that have routines, when the shown one has none. */
  readonly elsewhere?: readonly RoutinesElsewhere[];
}

function RoutinesLoadingSkeleton({ label }: { readonly label: string }) {
  return (
    <div role="status" aria-live="polite" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
      <span style={text(12, MUTED)}>{label}</span>
      {[0, 1, 2].map((index) => (
        <div
          key={index}
          aria-hidden="true"
          style={{
            ...CARD_STYLE,
            gap: 10,
            opacity: 0.65,
          }}
        >
          <div style={{ display: "flex", justifyContent: "space-between", gap: 12 }}>
            <div
              style={{
                width: "38%",
                height: 16,
                borderRadius: "var(--radius-mark)",
                backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
              }}
            />
            <div
              style={{
                width: 150,
                height: 22,
                borderRadius: "var(--radius-mark)",
                backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
              }}
            />
          </div>
          <div
            style={{
              width: "64%",
              height: 12,
              borderRadius: "var(--radius-mark)",
              backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
            }}
          />
        </div>
      ))}
    </div>
  );
}

interface RoutinesSettingsViewProps extends Omit<RoutinesSettingsMainProps, "controller"> {
  readonly controller: RoutinesController;
}

function RoutinesSettingsView({
  controller,
  onOpenThread,
  bots = [],
  draftBotThreadId = null,
  returnBanner = null,
  sidebarManaged = false,
  scope = null,
  elsewhere = [],
}: RoutinesSettingsViewProps) {
  const locale = useWebLocale();
  const webT = useWebT();
  const copy = getRoutinesCopy(locale);
  const searchId = useId();
  const publicWebhookBase = useHostSettingsFeed({ localOnly: true }).liveSettings?.publicWebhookBaseUrl ?? null;
  const [editing, setEditing] = useState<RoutineEntry | null>(null);
  const [defaultsOpen, setDefaultsOpen] = useState(false);
  const [surfaceTab, setSurfaceTab] = useState<"routines" | "team">("routines");

  const {
    loadState,
    routines,
    filteredRoutines,
    summary,
    statusFilter,
    searchQuery,
    selectedRoutine,
    createOpen,
    selectedTemplate,
    canCreate,
    statusNotice,
    setStatusFilter,
    setSearchQuery,
    openCreate,
    openCreateWithTemplate,
    closeCreate,
    toggleCreate,
    clearFilters,
    retry,
    setStatusNotice,
    handleCreateRoutine,
    handleUpdateRoutine,
  } = controller;

  const filterCounts = { ...summary, all: summary.total };

  const noActive = statusFilter === "active" && summary.active === 0 && !searchQuery.trim();
  const showingSingleDetail = sidebarManaged && !createOpen && selectedRoutine !== null;
  const visibleRoutines = showingSingleDetail ? [selectedRoutine] : filteredRoutines;
  const computers = loadState.kind === "ready" ? loadState.computers ?? [] : [];
  const botsOf = (routine: RoutineEntry) => botsForRoutine(routine, computers, bots);
  const formComputers = computers
    .filter((item) => item.problem === null)
    .map((item) => ({ nodeId: item.computer.nodeId, name: item.computer.name, isLocal: item.computer.isLocal, bots: item.bots ?? bots }));
  const remoteOnly = scope?.computer != null && !scope.computer.isLocal;
  const showsAll = scope !== null && scope.computer === null;
  const renderRoutine = (routine: RoutineEntry) => {
    const remote = routine.computer !== undefined && !routine.computer.isLocal ? routine.computer : null;
    const card = (
      <RoutineRowCard
        key={routine.id}
        routine={routine}
        locale={locale}
        copy={copy}
        onToggleEnabled={controller.handleToggleEnabled}
        onRunNow={controller.handleRunNow}
        onDelete={controller.handleDelete}
        bots={botsOf(routine)}
        onEdit={setEditing}
        onUpdate={handleUpdateRoutine}
        // The webhook's address and secrets stay on their computer, so nothing here can show or replace them.
        {...(remote ? {} : {
          onRotateWebhookSecret: controller.handleRotateWebhookSecret,
          onReplaceWebhookSigningSecret: controller.handleReplaceWebhookSigningSecret,
          onToggleCaptureMode: controller.handleToggleCaptureMode,
        })}
        onSendWebhookTestEvent={controller.handleSendWebhookTestEvent}
        onListWebhookDeliveries={controller.handleListWebhookDeliveries}
        onGetWebhookDelivery={controller.handleGetWebhookDelivery}
        onReplayWebhookDelivery={controller.handleReplayWebhookDelivery}
        preCheckSlot={
          <GateScriptSection
            mode="routine"
            routineId={routine.id}
            gateScript={routine.gateScript}
            gateTimeoutMs={routine.gateTimeoutMs}
            onSave={handleUpdateRoutine}
            onTest={controller.handleTestGateScript}
          />
        }
        {...(onOpenThread ? { onOpenThread: (threadId: string) => onOpenThread(remote ? threadKey(threadId, remote.ref) : threadId) } : {})}
      />
    );
    return remote && scope ? <RemoteRoutineClient key={routine.id} client={scope.client} computer={remote}>{card}</RemoteRoutineClient> : card;
  };

  return (
    <main data-routines-settings="" aria-label={copy.pageTitle} style={PAGE_SHELL}>
      {editing && (
        <RoutineCreatePanel locale={locale} copy={copy} editing={editing} bots={botsOf(editing)}
          {...routineEditStatus(editing, controller)}
          onUpdate={handleUpdateRoutine} onCancel={() => setEditing(null)} />
      )}
      <div style={WIDE_PAGE_COLUMN}>
        {returnBanner ? (
          <div
            role="navigation"
            aria-label={webT("settings.nav.backTo", { target: returnBanner.label })}
            data-return-banner={returnBanner.targetId}
            style={{ display: "flex", alignItems: "center", gap: 6 }}
          >
            <button
              type="button"
              data-return-banner-back=""
              onClick={returnBanner.onReturn}
              style={{ ...SECONDARY_BUTTON, display: "inline-flex", alignItems: "center", gap: 6, borderRadius: "max(1px, calc(var(--radius-control) - 2px))" }}
            >
              <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true">
                <path d="M19 12H5m6-6-6 6 6 6" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
              </svg>
              <span>{webT("settings.nav.backTo", { target: returnBanner.label })}</span>
            </button>
            <button
              type="button"
              data-return-banner-dismiss=""
              aria-label={webT("botSidebar.returnDismiss")}
              onClick={returnBanner.onDismiss}
              style={{ ...SECONDARY_BUTTON, padding: "5px 7px", borderRadius: "max(1px, calc(var(--radius-control) - 2px))" }}
            >
              <svg width="12" height="12" viewBox="0 0 24 24" aria-hidden="true">
                <path d="M6 6l12 12M18 6 6 18" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" />
              </svg>
            </button>
          </div>
        ) : null}

        {scope ? <RoutinesComputerPicker /> : null}

        <header
          style={{
            display: "flex",
            alignItems: "flex-start",
            justifyContent: "space-between",
            gap: 16,
            flexWrap: "wrap",
          }}
        >
          <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0 }}>
            {showingSingleDetail ? (
              <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                <button
                  type="button"
                  data-routine-btn="secondary"
                  data-routines-back-to-all=""
                  onClick={clearFilters}
                  style={{ ...SECONDARY_BUTTON, display: "inline-flex", alignItems: "center", gap: 5, padding: "4px 9px" }}
                >
                  <svg width="13" height="13" viewBox="0 0 24 24" aria-hidden="true">
                    <path d="M19 12H5m6-6-6 6 6 6" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
                  </svg>
                  <span>{webT("routines.sidebar.allRoutines")}</span>
                </button>
                <h1 style={{ ...text(18, INK, 600), margin: 0 }}>{selectedRoutine.title}</h1>
                {showsAll && selectedRoutine.computer ? <span data-routines-detail-computer="" style={text(13, MUTED)}>{selectedRoutine.computer.name}</span> : null}
              </div>
            ) : (
              <>
                <h1 style={{ ...text(20, INK, 600), margin: 0 }}>{copy.pageTitle}</h1>
                <p style={{ ...text(13, MUTED), margin: 0, maxWidth: "65ch" }}>{copy.pageSubtitle}</p>
              </>
            )}
          </div>
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            {!showingSingleDetail ? (
              <div
                role="tablist"
                aria-label={copy.pageTitle}
                data-routines-surface-tabs=""
                className="goat2-segmented"
              >
                <button
                  type="button"
                  role="tab"
                  aria-selected={createOpen || surfaceTab === "routines"}
                  data-routines-surface-tab="routines"
                  onClick={() => setSurfaceTab("routines")}
                  className="goat2-segment"
                >
                  {webT("settings.routines.team.viewTabSingle")}
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={!createOpen && surfaceTab === "team"}
                  disabled={createOpen}
                  data-routines-surface-tab="team"
                  onClick={() => {
                    if (!createOpen) setSurfaceTab("team");
                  }}
                  className="goat2-segment"
                >
                  {webT("settings.routines.team.viewTabTeam")}
                </button>
              </div>
            ) : null}
            <button
              type="button"
              aria-expanded={defaultsOpen}
              data-routines-defaults-toggle=""
              onClick={() => setDefaultsOpen((open) => !open)}
              style={SECONDARY_BUTTON}
            >
              {copy.globalDefaultsTitle}
            </button>
            {(createOpen || surfaceTab === "routines") && canCreate && (!sidebarManaged || createOpen) ? (
              <button
                type="button"
                data-routine-btn={createOpen ? "secondary" : "primary"}
                onClick={toggleCreate}
                style={createOpen ? SECONDARY_BUTTON : PRIMARY_BUTTON}
              >
                {createOpen ? copy.closeFormButton : copy.createRoutineButton}
              </button>
            ) : null}
          </div>
        </header>

        {defaultsOpen ? (
          <div data-routines-defaults-sheet="" style={{ border: "1px solid var(--goat2-border, #ECECEC)", borderRadius: "var(--radius-row)", overflow: "hidden" }}>
            <RoutinesGlobalSettingsMain embedded />
          </div>
        ) : null}

        {statusNotice ? (
          <div
            role="status"
            aria-live="polite"
            style={{
              ...SUBTLE_BOX_STYLE,
              flexDirection: "row",
              alignItems: "center",
              justifyContent: "space-between",
              padding: "8px 12px",
            }}
          >
            <span style={text(12, INK)}>{statusNotice}</span>
            <button
              type="button"
              data-routine-btn="secondary"
              onClick={() => setStatusNotice(null)}
              style={{ ...SECONDARY_BUTTON, padding: "2px 8px" }}
            >
              {copy.closeFormButton}
            </button>
          </div>
        ) : null}

        {surfaceTab === "team" && !showingSingleDetail && !createOpen && remoteOnly ? (
          // Team routines are files on the computer that keeps them, so another computer's cannot show here.
          <p role="status" data-team-routines-elsewhere="" style={{ ...text(13, MUTED), margin: 0 }}>{webT("settings.routines.computers.teamThere")}</p>
        ) : surfaceTab === "team" && !showingSingleDetail && !createOpen ? (
          <TeamRoutinesPanel
            routines={routines.filter((routine) => routine.computer?.isLocal !== false)}
            bots={bots}
            locale={locale}
            onCreateScheduledRoutine={handleCreateRoutine}
            onToggleEnabled={controller.handleToggleEnabled}
            onRunNow={controller.handleRunNow}
            onDeleteScheduledRoutine={controller.handleDelete}
          />
        ) : (
          <>
        {createOpen && canCreate ? (
          <RoutineCreatePanel
            key={`${draftBotThreadId ?? ""}:${selectedTemplate?.id ?? ""}`}
            locale={locale}
            copy={copy}
            bots={bots}
            initialBotThreadId={draftBotThreadId}
            initialTemplate={selectedTemplate}
            computers={formComputers}
            onSubmit={handleCreateRoutine}
            onCancel={closeCreate}
          />
        ) : null}

        {loadState.kind === "loading" ? (
          <RoutinesLoadingSkeleton label={copy.loadingLabel} />
        ) : scope?.computer && !scope.computer.online ? (
          <UnreachableComputer computer={scope.computer} onShowAll={() => scope.select(null)} />
        ) : loadState.kind === "disconnected" ||
          loadState.kind === "unavailable" ||
          loadState.kind === "error" ? (
          <section
            role="alert"
            style={{
              ...CARD_STYLE,
              border:
                loadState.kind === "error"
                  ? "1px solid var(--goat2-danger-border, #F2C9C9)"
                  : "1px solid var(--goat2-border, #ECECEC)",
            }}
          >
            <div style={text(14, INK, 600)}>
              {loadState.kind === "disconnected"
                ? copy.disconnectedTitle
                : loadState.kind === "unavailable"
                  ? copy.unavailableTitle
                  : copy.errorTitle}
            </div>
            <p style={{ ...text(13, MUTED), margin: 0, maxWidth: "65ch" }}>
              {loadState.message ??
                (loadState.kind === "disconnected"
                  ? copy.disconnectedBody
                  : loadState.kind === "unavailable"
                    ? copy.unavailableBody
                    : copy.errorBody)}
            </p>
            <div>
              <button
                type="button"
                data-routine-btn="secondary"
                onClick={retry}
                style={SECONDARY_BUTTON}
              >
                {copy.retryButton}
              </button>
            </div>
          </section>
        ) : (
          <>
            {routines.length > 0 && !showingSingleDetail ? (
              <section
                aria-label={copy.statusFilterLabel}
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 12,
                  flexWrap: "wrap",
                }}
              >
                <div
                  role="group"
                  aria-label={copy.statusFilterLabel}
                  className="goat2-segmented" style={{ flexWrap: "wrap" }}
                >
                  {STATUS_FILTERS.map((filterItem) => {
                    const active = statusFilter === filterItem;
                    return (
                      <button
                        key={filterItem}
                        type="button"
                        data-routine-filter={filterItem}
                        aria-pressed={active}
                        onClick={() => setStatusFilter(filterItem)}
                        className="goat2-segment"
                      >
                        {copy.statusFilters[filterItem]}{" "}
                        <span style={text(12, MUTED)}>
                          ({routineCountText(filterCounts[filterItem], computers)})
                        </span>
                      </button>
                    );
                  })}
                </div>

                {!sidebarManaged && (summary.failed > 0 || statusFilter === "failed") ? (
                  <div className="goat2-segmented">
                    <button
                      type="button"
                      aria-pressed={statusFilter === "failed"}
                      data-routine-filter="failed"
                      onClick={() => setStatusFilter("failed")}
                      className="goat2-segment"
                    >
                      {copy.statusFilters.failed} ({summary.failed})
                    </button>
                  </div>
                ) : null}
                {!sidebarManaged ? (
                  <div style={{ flex: "1 1 220px", maxWidth: 320, minWidth: 0 }}>
                    <label
                      htmlFor={searchId}
                      style={{
                        position: "absolute",
                        width: 1,
                        height: 1,
                        overflow: "hidden",
                        clipPath: "inset(50%)",
                      }}
                    >
                      {copy.searchLabel}
                    </label>
                    <input
                      id={searchId}
                      type="search"
                      value={searchQuery}
                      placeholder={copy.searchPlaceholder}
                      onChange={(event) => setSearchQuery(event.target.value)}
                      style={{ ...INPUT_STYLE, width: "100%" }}
                    />
                  </div>
                ) : null}
              </section>
            ) : null}

            {!showingSingleDetail ? <ComputerProblems computers={computers} /> : null}
            {routines.length === 0 ? (
              <section data-routines-empty-page="" style={{ ...CARD_STYLE, padding: "24px 20px", gap: 16 }}>
                <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                  <div style={text(15, INK, 600)}>{routinesEmptyTitle(scope, computers, webT) ?? copy.emptyTitle}</div>
                  <p style={{ ...text(13, MUTED), margin: 0, maxWidth: "65ch" }}>{remoteOnly ? webT("settings.routines.computers.emptyBody") : copy.emptyBody}</p>
                </div>
                {scope ? <ElsewhereList elsewhere={elsewhere} onSelect={scope.select} /> : null}
                {canCreate && !createOpen ? (
                  <>
                    <div>
                      <button
                        type="button"
                        onClick={openCreate}
                        style={PRIMARY_BUTTON}
                      >
                        {copy.createRoutineButton}
                      </button>
                    </div>
                    <div
                      data-routine-starters=""
                      style={{
                        display: "flex",
                        flexDirection: "column",
                        gap: 10,
                        paddingTop: 14,
                        borderTop: "1px solid var(--goat2-border, #ECECEC)",
                      }}
                    >
                      <div style={text(12, FAINT, 600)}>{copy.starters.heading}</div>
                      <div
                        style={{
                          display: "grid",
                          gridTemplateColumns: "repeat(auto-fit, minmax(210px, 1fr))",
                          gap: 10,
                        }}
                      >
                        {getRoutineStarterTemplates(copy).map((template) => (
                          <button
                            key={template.id}
                            type="button"
                            data-routine-starter={template.id}
                            onClick={() => openCreateWithTemplate(template)}
                            className="rt-starter-card"
                          >
                            <span style={text(13, INK, 600)}>{template.title}</span>
                            <span style={{ ...text(12, MUTED), lineHeight: "17px" }}>
                              {template.description}
                            </span>
                            <div
                              style={{
                                marginTop: "auto",
                                paddingTop: 8,
                                display: "flex",
                                width: "100%",
                                alignItems: "center",
                                justifyContent: "space-between",
                                gap: 8,
                              }}
                            >
                              <span
                                style={{
                                  ...text(12, FAINT, 500),
                                  fontVariantNumeric: "tabular-nums",
                                }}
                              >
                                {template.scheduleBadge}
                              </span>
                              <span style={text(12, INK, 500)}>{copy.starters.useTemplate}</span>
                            </div>
                          </button>
                        ))}
                      </div>
                    </div>
                  </>
                ) : null}
              </section>
            ) : noActive ? (
              <section style={{ ...CARD_STYLE, alignItems: "flex-start" }}>
                <div style={text(14, INK, 600)}>{webT("settings.routines.noActive")}</div>
                <button type="button" data-view-paused="" onClick={() => setStatusFilter("paused")} style={SECONDARY_BUTTON}>
                  {webT("settings.routines.viewPaused", { count: summary.paused })}
                </button>
              </section>
            ) : visibleRoutines.length === 0 ? (
              <section style={CARD_STYLE}>
                <div style={text(14, INK, 600)}>{copy.filteredEmptyTitle}</div>
                <p style={{ ...text(13, MUTED), margin: 0, maxWidth: "65ch" }}>
                  {copy.filteredEmptyBody}
                </p>
                <div>
                  <button
                    type="button"
                    data-routine-btn="secondary"
                    onClick={clearFilters}
                    style={SECONDARY_BUTTON}
                  >
                    {copy.clearFiltersButton}
                  </button>
                </div>
              </section>
            ) : (
              <div
                data-routines-detail-view={showingSingleDetail ? selectedRoutine.id : undefined}
                style={{ display: "flex", flexDirection: "column", gap: showsAll && !showingSingleDetail ? 22 : 10 }}
              >
                <PublicWebhookBaseContext value={publicWebhookBase}>
                {showsAll && !showingSingleDetail
                  ? routineComputerGroups(visibleRoutines).map(({ computer, routines: group }) => (
                      <section key={computer.nodeId} data-routines-computer={computer.nodeId} aria-label={computer.name} style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                        <ComputerHeading computer={computer} count={group.length} />
                        {group.map(renderRoutine)}
                      </section>
                    ))
                  : visibleRoutines.map(renderRoutine)}
                </PublicWebhookBaseContext>
              </div>
            )}
          </>
        )}
          </>
        )}
      </div>
    </main>
  );
}

function StandaloneRoutinesSettingsMain(props: Omit<RoutinesSettingsMainProps, "controller">) {
  const controller = useRoutinesController({
    ...(props.store ? { store: props.store } : {}),
    ...(props.draftBotThreadId !== undefined ? { draftBotThreadId: props.draftBotThreadId } : {}),
    ...(props.onDraftDone ? { onDraftDone: props.onDraftDone } : {}),
  });
  return <RoutinesSettingsView {...props} controller={controller} />;
}

export function RoutinesSettingsMain(props: RoutinesSettingsMainProps = {}) {
  if (props.controller) {
    const { controller, ...rest } = props;
    return <RoutinesSettingsView {...rest} controller={controller} />;
  }
  return <StandaloneRoutinesSettingsMain {...props} />;
}

export const RoutinesSettingsPage = RoutinesSettingsMain;
