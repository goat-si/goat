import { useGT } from "gt-react";
import {
  AcpRegistryOperationError,
  AuthOrchestrationOperateScope,
  AuthProvidersManageScope,
  AuthOrchestrationReadScope,
} from "@goat/contracts";
import { useEnvironmentScope, readEnvironmentScope } from "~/state/session";
import type {
  AcpRegistryConfigurableProvider,
  AcpRegistrySession,
  EnvironmentId,
  ProjectId,
  ProviderInstanceId,
  ServerProvider,
} from "@goat/contracts";
import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
  type AtomCommandResult,
} from "@goat/client-runtime/state/runtime";
import * as Schema from "effect/Schema";
import { useLayoutEffect, useRef, useState } from "react";

import { ensureLocalApi } from "../../localApi";
import { serverEnvironment } from "../../state/server";
import { useAtomCommand } from "../../state/use-atom-command";
import { Button } from "../ui/button";
import { Input } from "../ui/input";
import { Select, SelectItem, SelectPopup, SelectTrigger, SelectValue } from "../ui/select";
import { toastManager } from "../ui/toast";
import { SettingsRow } from "./settingsLayout";

interface AcpSessionProject {
  readonly id: ProjectId;
  readonly title: string;
  readonly workspaceRoot: string;
}

const isAcpRegistryOperationError = Schema.is(AcpRegistryOperationError);

function reportFailure(
  gt: ReturnType<typeof useGT>,
  title: string,
  result: AtomCommandResult<unknown, unknown>,
) {
  if (result._tag !== "Failure" || isAtomCommandInterrupted(result)) return;
  const error = squashAtomCommandFailure(result);
  toastManager.add({
    type: "error",
    title,
    description: error instanceof Error ? error.message : gt("The ACP operation failed."),
  });
}

function parseProviderHeaders(
  text: string,
  gt: ReturnType<typeof useGT>,
):
  | { readonly ok: true; readonly headers: Record<string, string> | undefined }
  | { readonly ok: false; readonly error: string } {
  if (text.trim().length === 0) return { ok: true, headers: undefined };
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    return { ok: false, error: gt("Headers must be valid JSON.") };
  }
  if (
    typeof parsed !== "object" ||
    parsed === null ||
    Array.isArray(parsed) ||
    !Object.values(parsed).every((value) => typeof value === "string")
  ) {
    return { ok: false, error: gt("Headers must be a JSON object with string values.") };
  }
  return { ok: true, headers: parsed as Record<string, string> };
}

interface AcpSessionManagementProps {
  readonly environmentId: EnvironmentId;
  readonly instanceId: ProviderInstanceId;
  readonly provider: ServerProvider;
  readonly projects: ReadonlyArray<AcpSessionProject>;
  readonly readOnly: boolean;
}

export function AcpSessionManagementSection(props: AcpSessionManagementProps) {
  const [selectedProjectId, setSelectedProjectId] = useState<ProjectId | null>(null);
  const projectId =
    props.projects.find((project) => project.id === selectedProjectId)?.id ??
    props.projects[0]?.id ??
    null;
  if (selectedProjectId !== projectId) setSelectedProjectId(projectId);

  return (
    <InstanceSessionManagement
      key={JSON.stringify([props.environmentId, props.instanceId])}
      {...props}
      projectId={projectId}
      onProjectChange={setSelectedProjectId}
    />
  );
}

function InstanceSessionManagement(
  props: AcpSessionManagementProps & {
    readonly projectId: ProjectId | null;
    readonly onProjectChange: (projectId: ProjectId) => void;
  },
) {
  const gt = useGT();
  const canOperate = useEnvironmentScope(props.environmentId, AuthOrchestrationOperateScope);
  const canRead = useEnvironmentScope(props.environmentId, AuthOrchestrationReadScope);
  const { projectId } = props;
  const projectGeneration = useRef(0);
  const deletionsDuringList = useRef<Set<string> | null>(null);
  // oxlint-disable-next-line goat/react-effect-budget -- Late continuations must not act on a replaced project scope.
  useLayoutEffect(() => {
    return () => {
      projectGeneration.current += 1;
      deletionsDuringList.current = null;
    };
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- Retiring a project invalidates its pending operations even when the instance stays mounted.
  }, [projectId]);
  const [sessions, setSessions] = useState<ReadonlyArray<AcpRegistrySession>>([]);
  const [nextCursor, setNextCursor] = useState<string | null>(null);
  const [continuation, setContinuation] = useState<string | null>(null);
  const [truncatedNotice, setTruncatedNotice] = useState(false);
  const [expiredNotice, setExpiredNotice] = useState(false);
  const [loading, setLoading] = useState(false);
  const [importingSessionId, setImportingSessionId] = useState<string | null>(null);
  const [deletingSessionId, setDeletingSessionId] = useState<string | null>(null);
  const [loggingOut, setLoggingOut] = useState(false);
  const [providers, setProviders] = useState<ReadonlyArray<AcpRegistryConfigurableProvider>>([]);
  const [loadingProviders, setLoadingProviders] = useState(false);
  const [savingProviderId, setSavingProviderId] = useState<string | null>(null);
  const [providerDrafts, setProviderDrafts] = useState<
    Readonly<Record<string, { apiType: string; baseUrl: string; headers: string }>>
  >({});
  const [previousProjectId, setPreviousProjectId] = useState(projectId);
  if (previousProjectId !== projectId) {
    setPreviousProjectId(projectId);
    setSessions([]);
    setNextCursor(null);
    setContinuation(null);
    setTruncatedNotice(false);
    setExpiredNotice(false);
    setLoading(false);
    setImportingSessionId(null);
    setDeletingSessionId(null);
    setProviders([]);
    setLoadingProviders(false);
    setSavingProviderId(null);
    setProviderDrafts({});
  }
  const listSessions = useAtomCommand(serverEnvironment.listAcpRegistrySessions, {
    reportFailure: false,
  });
  const importSession = useAtomCommand(serverEnvironment.importAcpRegistrySession, {
    reportFailure: false,
  });
  const deleteSession = useAtomCommand(serverEnvironment.deleteAcpRegistrySession, {
    reportFailure: false,
  });
  const listProviders = useAtomCommand(serverEnvironment.listAcpRegistryProviders, {
    reportFailure: false,
  });
  const setProvider = useAtomCommand(serverEnvironment.setAcpRegistryProvider, {
    reportFailure: false,
  });
  const disableProvider = useAtomCommand(serverEnvironment.disableAcpRegistryProvider, {
    reportFailure: false,
  });
  const logout = useAtomCommand(serverEnvironment.logoutAcpRegistry, { reportFailure: false });
  const canList = props.provider.nativeSessions?.canList === true;
  const canImport =
    props.provider.nativeSessions?.canLoad === true ||
    props.provider.nativeSessions?.canResume === true;
  const canLogout =
    props.provider.auth.canLogout === true && !props.provider.setup?.canAuthenticate;
  const canDelete = props.provider.nativeSessions?.canDelete === true;
  const canConfigureProviders = props.provider.configurableProviders === true;
  const projectOperationPending =
    loading ||
    importingSessionId !== null ||
    deletingSessionId !== null ||
    loadingProviders ||
    savingProviderId !== null;

  if (!canList && !canLogout && !canConfigureProviders) return null;

  const clearSessionList = () => {
    setSessions([]);
    setNextCursor(null);
    setContinuation(null);
    setTruncatedNotice(false);
    setExpiredNotice(false);
  };

  const loadSessions = async (page?: {
    readonly cursor?: string;
    readonly continuation?: string;
  }) => {
    const generation = projectGeneration.current;
    if (projectId === null || loading || loggingOut) return;
    const paging = page?.continuation !== undefined || page?.cursor !== undefined;
    if (!paging) clearSessionList();
    const deletedSessionIds = new Set<string>();
    deletionsDuringList.current = deletedSessionIds;
    setLoading(true);
    const result = await listSessions({
      environmentId: props.environmentId,
      input: {
        instanceId: props.instanceId,
        projectId,
        ...(page?.continuation !== undefined
          ? { continuation: page.continuation }
          : page?.cursor !== undefined
            ? { cursor: page.cursor }
            : {}),
      },
    });
    if (generation !== projectGeneration.current) return;
    deletionsDuringList.current = null;
    setLoading(false);
    if (result._tag === "Success") {
      // A pending list can return a snapshot taken before a deletion completed.
      const listedSessions = result.value.sessions.filter(
        (session) => !deletedSessionIds.has(session.sessionId),
      );
      setSessions((current) => (paging ? [...current, ...listedSessions] : listedSessions));
      setNextCursor(result.value.nextCursor);
      setContinuation(result.value.continuation ?? null);
      if (result.value.truncated === true) setTruncatedNotice(true);
      setExpiredNotice(false);
      return;
    }
    const failure = squashAtomCommandFailure(result);
    if (isAcpRegistryOperationError(failure) && failure.reason === "continuation_unavailable") {
      setContinuation(null);
      setExpiredNotice(true);
      return;
    }
    reportFailure(gt, gt("Could not list ACP sessions"), result);
  };

  const importNativeSession = async (session: AcpRegistrySession) => {
    const generation = projectGeneration.current;
    if (
      !readEnvironmentScope(props.environmentId, AuthOrchestrationOperateScope) ||
      projectId === null ||
      importingSessionId !== null
    )
      return;
    setImportingSessionId(session.sessionId);
    const result = await importSession({
      environmentId: props.environmentId,
      input: {
        instanceId: props.instanceId,
        projectId,
        sessionId: session.sessionId,
        title: session.title,
        updatedAt: session.updatedAt,
      },
    });
    if (generation !== projectGeneration.current) return;
    setImportingSessionId(null);
    if (result._tag === "Success") {
      const { threadId, imported, nativeHistoryPending, nativeHistoryError } = result.value;
      setSessions((current) =>
        current.map((candidate) =>
          candidate.sessionId === session.sessionId
            ? {
                ...candidate,
                importedThreadId: threadId,
                nativeHistoryPending: nativeHistoryPending === true,
              }
            : candidate,
        ),
      );
      if (nativeHistoryPending === true) {
        toastManager.add({
          type: "warning",
          title: gt("ACP session linked"),
          description:
            nativeHistoryError ??
            gt("Earlier history could not be copied. Select Import history to retry."),
        });
      } else {
        toastManager.add({
          type: "success",
          title: imported ? gt("ACP session imported") : gt("ACP session already imported"),
        });
      }
      return;
    }
    reportFailure(gt, gt("Could not import ACP session"), result);
  };

  const deleteNativeSession = async (session: AcpRegistrySession) => {
    const generation = projectGeneration.current;
    if (projectId === null || deletingSessionId !== null || session.importedThreadId !== null)
      return;
    const confirmed = await ensureLocalApi().dialogs.confirm(
      gt('Permanently delete native ACP session "{name}"?', {
        name: session.title ?? session.sessionId,
      }),
      { variant: "destructive" },
    );
    if (
      generation !== projectGeneration.current ||
      !confirmed ||
      !readEnvironmentScope(props.environmentId, AuthOrchestrationOperateScope)
    )
      return;
    setDeletingSessionId(session.sessionId);
    const result = await deleteSession({
      environmentId: props.environmentId,
      input: { instanceId: props.instanceId, projectId, sessionId: session.sessionId },
    });
    if (generation !== projectGeneration.current) return;
    setDeletingSessionId(null);
    if (result._tag === "Success") {
      deletionsDuringList.current?.add(session.sessionId);
      setSessions((current) =>
        current.filter((candidate) => candidate.sessionId !== session.sessionId),
      );
      toastManager.add({ type: "success", title: gt("ACP session deleted") });
      return;
    }
    reportFailure(gt, gt("Could not delete ACP session"), result);
  };

  const loadProviders = async (resetProviderId?: string) => {
    const generation = projectGeneration.current;
    if (projectId === null || loadingProviders) return;
    setLoadingProviders(true);
    const result = await listProviders({
      environmentId: props.environmentId,
      input: { instanceId: props.instanceId, projectId },
    });
    if (generation !== projectGeneration.current) return;
    setLoadingProviders(false);
    if (result._tag === "Success") {
      setProviders(result.value.providers);
      setProviderDrafts((current) =>
        Object.fromEntries(
          result.value.providers.map((provider) => [
            provider.providerId,
            (resetProviderId !== undefined && provider.providerId !== resetProviderId
              ? current[provider.providerId]
              : undefined) ?? {
              apiType: provider.current?.apiType ?? provider.supported[0] ?? "",
              baseUrl: provider.current?.baseUrl ?? "",
              headers: "",
            },
          ]),
        ),
      );
      return;
    }
    reportFailure(gt, gt("Could not list ACP providers"), result);
  };

  const saveProvider = async (provider: AcpRegistryConfigurableProvider) => {
    const generation = projectGeneration.current;
    if (
      !readEnvironmentScope(props.environmentId, AuthProvidersManageScope) ||
      projectId === null ||
      savingProviderId !== null ||
      loadingProviders
    )
      return;
    const draft = providerDrafts[provider.providerId];
    if (draft === undefined || draft.apiType.length === 0 || draft.baseUrl.length === 0) return;
    const parsedHeaders = parseProviderHeaders(draft.headers, gt);
    if (!parsedHeaders.ok) {
      toastManager.add({
        type: "error",
        title: gt("Invalid provider headers"),
        description: parsedHeaders.error,
      });
      return;
    }
    const headers = parsedHeaders.headers;
    setSavingProviderId(provider.providerId);
    const result = await setProvider({
      environmentId: props.environmentId,
      input: {
        instanceId: props.instanceId,
        projectId,
        providerId: provider.providerId,
        apiType: draft.apiType,
        baseUrl: draft.baseUrl,
        ...(headers === undefined ? {} : { headers }),
      },
    });
    if (generation !== projectGeneration.current) return;
    setSavingProviderId(null);
    if (result._tag === "Success") {
      toastManager.add({ type: "success", title: gt("ACP provider configured") });
      await loadProviders(provider.providerId);
      return;
    }
    reportFailure(gt, gt("Could not configure ACP provider"), result);
  };

  const disableConfiguredProvider = async (provider: AcpRegistryConfigurableProvider) => {
    const generation = projectGeneration.current;
    if (projectId === null || savingProviderId !== null || loadingProviders || provider.required)
      return;
    const confirmed = await ensureLocalApi().dialogs.confirm(
      gt('Disable ACP provider "{name}"?', { name: provider.providerId }),
      { variant: "destructive" },
    );
    if (
      generation !== projectGeneration.current ||
      !confirmed ||
      !readEnvironmentScope(props.environmentId, AuthProvidersManageScope)
    )
      return;
    setSavingProviderId(provider.providerId);
    const result = await disableProvider({
      environmentId: props.environmentId,
      input: { instanceId: props.instanceId, projectId, providerId: provider.providerId },
    });
    if (generation !== projectGeneration.current) return;
    setSavingProviderId(null);
    if (result._tag === "Success") {
      toastManager.add({ type: "success", title: gt("ACP provider disabled") });
      await loadProviders(provider.providerId);
      return;
    }
    reportFailure(gt, gt("Could not disable ACP provider"), result);
  };

  const logoutProvider = async () => {
    if (
      loggingOut ||
      loading ||
      !readEnvironmentScope(props.environmentId, AuthProvidersManageScope)
    )
      return;
    setLoggingOut(true);
    const result = await logout({
      environmentId: props.environmentId,
      input: { instanceId: props.instanceId },
    });
    setLoggingOut(false);
    if (result._tag === "Success") {
      clearSessionList();
      toastManager.add({ type: "success", title: gt("Logged out of ACP agent") });
      return;
    }
    reportFailure(gt, gt("Could not log out of ACP agent"), result);
  };

  return (
    <div className="grid gap-3">
      <SettingsRow
        title={gt("Native sessions")}
        description={gt("Resume agent-owned conversations as GOAT threads.")}
        status={
          canList && props.projects.length === 0
            ? gt("Add a project before importing sessions.")
            : undefined
        }
        control={
          <div className="flex flex-wrap items-center gap-2">
            {canLogout ? (
              <Button
                type="button"
                size="sm"
                variant="outline"
                disabled={props.readOnly || loggingOut || loading}
                onClick={() => void logoutProvider()}
              >
                {loggingOut ? gt("Logging out") : gt("Log out")}
              </Button>
            ) : null}
            {canList && props.projects.length > 0 ? (
              <>
                <Select
                  value={projectId ?? ""}
                  disabled={!canRead || projectOperationPending}
                  onValueChange={(value) => {
                    if (value === null) return;
                    props.onProjectChange(value as ProjectId);
                  }}
                >
                  <SelectTrigger
                    aria-label={gt("Project for ACP sessions")}
                    className="w-40"
                    size="sm"
                  >
                    <SelectValue>
                      {props.projects.find((project) => project.id === projectId)?.title}
                    </SelectValue>
                  </SelectTrigger>
                  <SelectPopup>
                    {props.projects.map((project) => (
                      <SelectItem key={project.id} value={project.id}>
                        {project.title}
                      </SelectItem>
                    ))}
                  </SelectPopup>
                </Select>
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  disabled={!canRead || loading || loggingOut || projectId === null}
                  onClick={() => void loadSessions()}
                >
                  {loading
                    ? gt("Loading")
                    : sessions.length === 0
                      ? gt("List sessions")
                      : gt("Refresh")}
                </Button>
              </>
            ) : null}
          </div>
        }
      >
        {canList &&
        (sessions.length > 0 ||
          nextCursor !== null ||
          continuation !== null ||
          truncatedNotice ||
          expiredNotice) ? (
          <>
            {sessions.length > 0 ? (
              <div className="divide-y divide-border/60 border-y border-border/60">
                {sessions.map((session) => (
                  <div
                    key={session.sessionId}
                    className="flex min-w-0 items-center justify-between gap-3 py-2"
                  >
                    <div className="min-w-0">
                      <p className="truncate text-xs text-foreground">
                        {session.title ?? session.sessionId}
                      </p>
                      <code className="block truncate text-3xs text-muted-foreground">
                        {session.sessionId}
                      </code>
                    </div>
                    <div className="flex shrink-0 items-center gap-1">
                      <Button
                        type="button"
                        size="xs"
                        variant="ghost-muted"
                        disabled={
                          !canOperate ||
                          !canImport ||
                          (session.importedThreadId !== null &&
                            session.nativeHistoryPending !== true) ||
                          importingSessionId !== null
                        }
                        onClick={() => void importNativeSession(session)}
                      >
                        {importingSessionId === session.sessionId
                          ? gt("Importing")
                          : session.nativeHistoryPending
                            ? gt("Import history")
                            : session.importedThreadId === null
                              ? gt("Import")
                              : gt("Imported")}
                      </Button>
                      {canDelete ? (
                        <Button
                          type="button"
                          size="xs"
                          variant="ghost-muted"
                          disabled={
                            !canOperate ||
                            session.importedThreadId !== null ||
                            deletingSessionId !== null
                          }
                          onClick={() => void deleteNativeSession(session)}
                        >
                          {deletingSessionId === session.sessionId ? gt("Deleting") : gt("Delete")}
                        </Button>
                      ) : null}
                    </div>
                  </div>
                ))}
              </div>
            ) : null}

            {truncatedNotice ? (
              <p className="text-xs text-muted-foreground">
                {gt("Some sessions could not be shown.")}
              </p>
            ) : null}
            {expiredNotice ? (
              <p className="text-xs text-muted-foreground">
                {gt("This session list expired. Refresh to list sessions again.")}
              </p>
            ) : null}

            {continuation !== null || nextCursor !== null ? (
              <div className="w-fit">
                <Button
                  type="button"
                  size="xs"
                  variant="ghost-muted"
                  disabled={!canRead || loading || loggingOut}
                  onClick={() => {
                    if (continuation !== null) void loadSessions({ continuation });
                    else if (nextCursor !== null) void loadSessions({ cursor: nextCursor });
                  }}
                >
                  {loading ? gt("Loading") : gt("Load more")}
                </Button>
              </div>
            ) : null}
          </>
        ) : null}
      </SettingsRow>

      {canConfigureProviders ? (
        <div className="grid gap-3 border-t border-border/60 px-3 py-3 sm:px-4">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div>
              <p className="text-xs font-medium text-foreground">{gt("Agent providers")}</p>
              <p className="text-xs text-muted-foreground">
                {gt("Configure non-secret routing. Headers are write-only.")}
              </p>
            </div>
            <Button
              type="button"
              size="xs"
              variant="outline"
              disabled={
                !canRead || loadingProviders || savingProviderId !== null || projectId === null
              }
              onClick={() => void loadProviders()}
            >
              {loadingProviders
                ? gt("Loading")
                : providers.length === 0
                  ? gt("List providers")
                  : gt("Refresh")}
            </Button>
          </div>

          {!canList && props.projects.length > 1 ? (
            <Select
              value={projectId ?? ""}
              disabled={!canRead || projectOperationPending}
              onValueChange={(value) => {
                if (value === null) return;
                props.onProjectChange(value as ProjectId);
              }}
            >
              <SelectTrigger
                aria-label={gt("Project for ACP providers")}
                className="min-w-48"
                size="xs"
              >
                <SelectValue>
                  {props.projects.find((project) => project.id === projectId)?.title}
                </SelectValue>
              </SelectTrigger>
              <SelectPopup>
                {props.projects.map((project) => (
                  <SelectItem key={project.id} value={project.id}>
                    {project.title}
                  </SelectItem>
                ))}
              </SelectPopup>
            </Select>
          ) : null}

          {providers.length > 0 ? (
            <div className="divide-y divide-border/60 border-y border-border/60">
              {providers.map((provider) => {
                const draft = providerDrafts[provider.providerId] ?? {
                  apiType: provider.current?.apiType ?? provider.supported[0] ?? "",
                  baseUrl: provider.current?.baseUrl ?? "",
                  headers: "",
                };
                const updateDraft = (update: Partial<typeof draft>) =>
                  setProviderDrafts((current) => ({
                    ...current,
                    [provider.providerId]: { ...draft, ...update },
                  }));
                return (
                  <div key={provider.providerId} className="grid gap-2 py-3">
                    <div className="flex items-center justify-between gap-2">
                      <div className="min-w-0">
                        <p className="truncate text-xs font-medium text-foreground">
                          {provider.providerId}
                        </p>
                        <p className="text-3xs text-muted-foreground">
                          {provider.current === null ? gt("Disabled") : gt("Configured")}
                          {provider.required ? ` · ${gt("Required")}` : ""}
                        </p>
                      </div>
                      <div className="flex items-center gap-1">
                        <Button
                          type="button"
                          size="xs"
                          variant="outline"
                          disabled={
                            props.readOnly ||
                            savingProviderId !== null ||
                            loadingProviders ||
                            draft.apiType.length === 0 ||
                            draft.baseUrl.length === 0
                          }
                          onClick={() => void saveProvider(provider)}
                        >
                          {savingProviderId === provider.providerId ? gt("Saving") : gt("Save")}
                        </Button>
                        {!provider.required && provider.current !== null ? (
                          <Button
                            type="button"
                            size="xs"
                            variant="ghost-muted"
                            disabled={
                              props.readOnly || savingProviderId !== null || loadingProviders
                            }
                            onClick={() => void disableConfiguredProvider(provider)}
                          >
                            {gt("Disable")}
                          </Button>
                        ) : null}
                      </div>
                    </div>
                    <div className="grid gap-2 sm:grid-cols-[9rem_minmax(0,1fr)]">
                      <Select
                        value={draft.apiType}
                        disabled={props.readOnly || savingProviderId !== null}
                        onValueChange={(value) => {
                          if (value !== null) updateDraft({ apiType: value });
                        }}
                      >
                        <SelectTrigger
                          aria-label={gt("{provider} protocol", { provider: provider.providerId })}
                          size="sm"
                        >
                          <SelectValue>{draft.apiType}</SelectValue>
                        </SelectTrigger>
                        <SelectPopup>
                          {provider.supported.map((protocol) => (
                            <SelectItem key={protocol} value={protocol}>
                              {protocol}
                            </SelectItem>
                          ))}
                        </SelectPopup>
                      </Select>
                      <Input
                        size="sm"
                        type="url"
                        aria-label={gt("{provider} base URL", { provider: provider.providerId })}
                        placeholder="https://api.example.com"
                        value={draft.baseUrl}
                        disabled={props.readOnly || savingProviderId !== null}
                        onValueChange={(value) => updateDraft({ baseUrl: value })}
                      />
                    </div>
                    <Input
                      size="sm"
                      type="password"
                      aria-label={gt("{provider} write-only headers JSON", {
                        provider: provider.providerId,
                      })}
                      placeholder={gt("Write-only headers JSON, e.g. {example}", {
                        example: '{"Authorization":"Bearer …"}',
                      })}
                      value={draft.headers}
                      disabled={props.readOnly || savingProviderId !== null}
                      onValueChange={(value) => updateDraft({ headers: value })}
                    />
                  </div>
                );
              })}
            </div>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
