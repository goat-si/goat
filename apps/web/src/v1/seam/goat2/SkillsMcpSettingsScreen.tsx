// GOAT 2's Settings › Skills & MCP page (/settings/integrations, W4-3):
// - AgentToolsSettings (agentToolListing, enableAgentThemeWrites, disabledBuiltInSkills via HostSettings / update_settings)
// - McpServersSettings (external MCP server validation & FileSecretStore-backed CRUD via upsert_mcp_server / remove_mcp_server)
// - GlobalSkillsSettings (<dataDir>/skills rescan, enable/disable toggle, and symlink-safe remove)
// Adapted from GOAT v1 @916b5ccc1b2: IntegrationsSettings.tsx, AgentToolsSettings.tsx,
// McpServersSettings.tsx, GlobalSkillsSettings.tsx (see docs/PROVENANCE.md).
import type {
  AgentToolListing,
  BuiltInSkillName,
  GlobalSkillEntry,
  McpServerConfig,
  McpServerInput,
} from "@goat2/contracts-rs";
import { useEffect, useRef, useState } from "react";
import {
  SettingsPageContainer,
  SettingsRow,
  SettingsSection,
} from "../../components/settings/settingsLayout";
import {
  AlertDialog,
  AlertDialogClose,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogPopup,
  AlertDialogTitle,
} from "../../components/ui/alert-dialog";
import { Badge } from "../../components/ui/badge";
import { Button } from "../../components/ui/button";
import {
  Dialog,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
} from "../../components/ui/dialog";
import { Input } from "../../components/ui/input";
import { Label } from "../../components/ui/label";
import {
  Select,
  SelectItem,
  SelectPopup,
  SelectTrigger,
  SelectValue,
} from "../../components/ui/select";
import { Switch } from "../../components/ui/switch";
import { Textarea } from "../../components/ui/textarea";
import { randomUUID } from "../../lib/utils";
import { FallbackToastProviders } from "./V1AppRootOverlay";
import { useHostSkillsMcpSettings, type HostSkillsMcpState } from "./skillsMcpHost";
import {
  AGENT_TOOL_LISTING_LABELS,
  BUILTIN_SKILL_ITEMS,
  SECRET_REDACTED,
  draftFor,
  goatMcpProviderName,
  inputFromDraft,
  safeUrlOrigin,
  supportedProviders,
  toggleConfigToInput,
  type McpDraft,
} from "./skillsMcpLogic";

const HOST_LOADING_MESSAGE = "Loading host settings…";
const HOST_UNAVAILABLE_MESSAGE = "Connect to the GOAT host to manage Skills & MCP settings.";

function HostInjectionNotice({ children }: { readonly children: string }) {
  return (
    <div
      data-mcp-injection-notice=""
      className="flex flex-wrap items-center gap-2 px-3 py-2 text-xs leading-relaxed text-muted-foreground sm:px-4"
    >
      <Badge variant="outline">Saved on host · Engine injection unavailable</Badge>
      <span>{children}</span>
    </div>
  );
}

export function SkillsMcpSettingsScreen() {
  const host = useHostSkillsMcpSettings();
  return (
    <FallbackToastProviders>
      <SettingsPageContainer>
        <AgentToolsSection host={host} />
        <McpServersSection host={host} />
        <GlobalSkillsSection host={host} />
      </SettingsPageContainer>
    </FallbackToastProviders>
  );
}

function AgentToolsSection({ host }: { readonly host: HostSkillsMcpState }) {
  const isLive = host.status === "live";
  const disabledBuiltIns = new Set<string>(host.settings.disabledBuiltInSkills);

  const toggleBuiltIn = (name: BuiltInSkillName, enabled: boolean) => {
    const next = new Set(disabledBuiltIns);
    if (enabled) next.delete(name);
    else next.add(name);
    void host.saveSettings("disabledBuiltInSkills", { disabledBuiltInSkills: [...next] });
  };

  return (
    <SettingsSection id="agent-tools" title="Agent tools">
      {isLive && !host.externalMcpInjectionEnabled ? (
        <HostInjectionNotice>
          Tool listing, theme-write, and built-in skill settings are saved on this host, but the
          connected host does not currently enable engine session injection. They will take effect
          when connected to a host with injection enabled.
        </HostInjectionNotice>
      ) : null}
      {!isLive ? (
        <SettingsRow
          title="Agent tools"
          description={host.status === "loading" ? HOST_LOADING_MESSAGE : HOST_UNAVAILABLE_MESSAGE}
        />
      ) : (
        <>
          <SettingsRow
            title="Agent tool listing"
            description="Controls what tools/list exposes to agents on this host. Every tool stays callable by name and through goat_call."
            control={
              <Select
                value={host.settings.agentToolListing}
                disabled={host.saving.agentToolListing === true}
                onValueChange={(value) => {
                  if (value === "core" || value === "full" || value === "core_eval") {
                    void host.saveSettings("agentToolListing", {
                      agentToolListing: value as AgentToolListing,
                    });
                  }
                }}
              >
                <SelectTrigger aria-label="Agent tool listing" className="w-44">
                  <SelectValue>
                    {(value: AgentToolListing | null) =>
                      AGENT_TOOL_LISTING_LABELS[value ?? host.settings.agentToolListing]
                    }
                  </SelectValue>
                </SelectTrigger>
                <SelectPopup alignItemWithTrigger={false}>
                  {(Object.keys(AGENT_TOOL_LISTING_LABELS) as AgentToolListing[]).map((key) => (
                    <SelectItem key={key} value={key}>
                      {AGENT_TOOL_LISTING_LABELS[key]}
                    </SelectItem>
                  ))}
                </SelectPopup>
              </Select>
            }
          />
          {host.errors.agentToolListing ? (
            <p role="alert" className="px-4 py-1 text-sm text-destructive">
              {host.errors.agentToolListing}
            </p>
          ) : null}

          <SettingsRow
            title="Agent theme changes"
            description="Allow agents with settings access to publish environment themes."
            control={
              <Switch
                aria-label="Agent theme changes"
                checked={host.settings.enableAgentThemeWrites}
                disabled={host.saving.enableAgentThemeWrites === true}
                onCheckedChange={(checked) =>
                  void host.saveSettings("enableAgentThemeWrites", {
                    enableAgentThemeWrites: Boolean(checked),
                  })
                }
              />
            }
          />
          {host.errors.enableAgentThemeWrites ? (
            <p role="alert" className="px-4 py-1 text-sm text-destructive">
              {host.errors.enableAgentThemeWrites}
            </p>
          ) : null}

          {BUILTIN_SKILL_ITEMS.map((skill) => (
            <SettingsRow
              key={skill.name}
              title={skill.label}
              description={skill.description}
              control={
                <Switch
                  aria-label={`Enable ${skill.label}`}
                  checked={!disabledBuiltIns.has(skill.name)}
                  disabled={host.saving.disabledBuiltInSkills === true}
                  onCheckedChange={(checked) => toggleBuiltIn(skill.name, Boolean(checked))}
                />
              }
            />
          ))}
          {host.errors.disabledBuiltInSkills ? (
            <p role="alert" className="px-4 py-1 text-sm text-destructive">
              {host.errors.disabledBuiltInSkills}
            </p>
          ) : null}
        </>
      )}
    </SettingsSection>
  );
}

function McpServersSection({ host }: { readonly host: HostSkillsMcpState }) {
  const isLive = host.status === "live";
  const servers = host.settings.mcpServers;
  const serverEntries = Object.entries(servers);

  const [editing, setEditing] = useState<{ readonly name?: string } | null>(null);
  const [removing, setRemoving] = useState<string | null>(null);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const saveServer = async (name: string, input: McpServerInput): Promise<boolean> => {
    if (!isLive || pending) return false;
    setPending(true);
    setError(null);
    const outcome = await host.upsertMcpServer(name, input);
    setPending(false);
    if (!outcome.ok) {
      setError(outcome.error);
      return false;
    }
    return true;
  };

  const deleteServer = async (name: string): Promise<boolean> => {
    if (!isLive || pending) return false;
    setPending(true);
    setError(null);
    const outcome = await host.removeMcpServer(name);
    setPending(false);
    if (!outcome.ok) {
      setError(outcome.error);
      return false;
    }
    return true;
  };

  return (
    <SettingsSection id="mcp-servers" title="MCP servers">
      {isLive && !host.externalMcpInjectionEnabled ? (
        <HostInjectionNotice>
          External MCP server configurations and secrets (stored in the owner-only host secret
          store, 0600, never written to settings.json) are validated and saved on this host, but the
          connected host does not currently enable external MCP server injection into new agent
          sessions.
        </HostInjectionNotice>
      ) : null}
      {!isLive ? (
        <SettingsRow
          title="MCP servers"
          description={host.status === "loading" ? HOST_LOADING_MESSAGE : HOST_UNAVAILABLE_MESSAGE}
        />
      ) : (
        <>
          <SettingsRow
            title="Manage servers"
            description="Configure external stdio or HTTP MCP servers on this host. Secret environment variables and headers are kept in the owner-only host secret store (0600, never written to settings.json)."
            control={
              <Button
                size="sm"
                variant="outline"
                disabled={pending}
                onClick={() => {
                  setError(null);
                  setEditing({});
                }}
              >
                Add server
              </Button>
            }
          />
          {serverEntries.length === 0 ? (
            <SettingsRow
              title="No external MCP servers configured"
              description="Add a stdio or HTTP MCP server to save its configuration on this host."
            />
          ) : null}
          {serverEntries.map(([name, server]) => {
            const secretCount = Object.keys(
              server.transport === "stdio" ? server.env : server.headers,
            ).length;
            return (
              <SettingsRow
                key={name}
                title={name}
                description={
                  <span>
                    {server.transport} ·{" "}
                    {server.transport === "stdio" ? server.command : safeUrlOrigin(server.url)}
                    {secretCount > 0
                      ? ` · ${secretCount} ${server.transport === "stdio" ? "env" : "header"} ${secretCount === 1 ? "secret" : "secrets"} stored`
                      : ""}
                    <br />
                    Agents see it as {goatMcpProviderName(name)} ·{" "}
                    {supportedProviders(server.transport)}
                  </span>
                }
                control={
                  <div className="flex items-center gap-2">
                    <Switch
                      aria-label={`Enable ${name}`}
                      checked={server.enabled}
                      disabled={pending}
                      onCheckedChange={(enabled) =>
                        void saveServer(name, toggleConfigToInput(server, Boolean(enabled)))
                      }
                    />
                    <Button
                      size="xs"
                      variant="outline"
                      disabled={pending}
                      onClick={() => {
                        setError(null);
                        setEditing({ name });
                      }}
                    >
                      Edit
                    </Button>
                    <Button
                      size="xs"
                      variant="outline"
                      disabled={pending}
                      onClick={() => {
                        setError(null);
                        setRemoving(name);
                      }}
                    >
                      Remove
                    </Button>
                  </div>
                }
              />
            );
          })}
          {error && editing === null && removing === null ? (
            <p role="alert" className="px-4 py-1 text-sm text-destructive">
              {error}
            </p>
          ) : null}

          {editing !== null ? (
            <McpServerDialog
              key={editing.name ?? "__new__"}
              originalName={editing.name}
              initialConfig={editing.name ? servers[editing.name] : undefined}
              existingNames={new Set(Object.keys(servers))}
              pending={pending}
              serverError={error}
              onClose={() => {
                if (!pending) {
                  setError(null);
                  setEditing(null);
                }
              }}
              onSave={async (name, input) => {
                const ok = await saveServer(name, input);
                if (ok) setEditing(null);
              }}
            />
          ) : null}

          <AlertDialog
            open={removing !== null}
            onOpenChange={(open) => {
              if (!open && !pending) {
                setError(null);
                setRemoving(null);
              }
            }}
          >
            <AlertDialogPopup>
              <AlertDialogHeader>
                <AlertDialogTitle>Remove {removing}?</AlertDialogTitle>
                <AlertDialogDescription>
                  This removes the server configuration and deletes its stored environment variables
                  or headers from this host.
                </AlertDialogDescription>
              </AlertDialogHeader>
              {error ? (
                <p role="alert" className="px-6 pb-2 text-sm text-destructive">
                  {error}
                </p>
              ) : null}
              <AlertDialogFooter>
                <AlertDialogClose render={<Button variant="outline" />}>Cancel</AlertDialogClose>
                <Button
                  variant="destructive"
                  disabled={pending}
                  onClick={() => {
                    const target = removing;
                    if (target) {
                      void deleteServer(target).then((ok) => {
                        if (ok) setRemoving(null);
                      });
                    }
                  }}
                >
                  Remove
                </Button>
              </AlertDialogFooter>
            </AlertDialogPopup>
          </AlertDialog>
        </>
      )}
    </SettingsSection>
  );
}

function McpServerDialog({
  originalName,
  initialConfig,
  existingNames,
  pending,
  serverError,
  onClose,
  onSave,
}: {
  readonly originalName?: string | undefined;
  readonly initialConfig?: McpServerConfig | undefined;
  readonly existingNames: ReadonlySet<string>;
  readonly pending: boolean;
  readonly serverError: string | null;
  readonly onClose: () => void;
  readonly onSave: (name: string, input: McpServerInput) => Promise<void>;
}) {
  const [draft, setDraft] = useState<McpDraft>(() => draftFor(originalName ?? "", initialConfig));
  const [error, setError] = useState<string | null>(null);

  const change = (patch: Partial<McpDraft>) => {
    setError(null);
    setDraft((prev) => ({ ...prev, ...patch }));
  };

  const handleSubmit = (event: React.FormEvent) => {
    event.preventDefault();
    const parsed = inputFromDraft(draft, existingNames, originalName);
    if ("error" in parsed) {
      setError(parsed.error);
      return;
    }
    void onSave(parsed.name, parsed.server);
  };

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
    >
      <DialogPopup>
        <DialogHeader>
          <DialogTitle>
            {originalName ? `Edit ${originalName}` : "Add MCP server"}
          </DialogTitle>
          <DialogDescription>
            The name &apos;goat&apos; is reserved for GOAT&apos;s built-in MCP server. Secret values
            are stored only in the owner-only host secret store (0600, never written to
            settings.json).
          </DialogDescription>
        </DialogHeader>
        <DialogPanel>
          <form id="mcp-server-form" className="grid gap-4" onSubmit={handleSubmit}>
            <div className="grid gap-1">
              <Label htmlFor="mcp-name">Name</Label>
              <Input
                id="mcp-name"
                disabled={Boolean(originalName)}
                placeholder="linear"
                value={draft.name}
                onChange={(event) => change({ name: event.target.value })}
              />
            </div>

            <fieldset className="grid gap-1">
              <legend className="text-sm font-medium">Transport</legend>
              <div className="flex gap-4 text-sm">
                <label className="flex items-center gap-1.5">
                  <input
                    type="radio"
                    name="mcp-transport"
                    checked={draft.transport === "stdio"}
                    onChange={() => change({ transport: "stdio", entries: [] })}
                  />
                  stdio
                </label>
                <label className="flex items-center gap-1.5">
                  <input
                    type="radio"
                    name="mcp-transport"
                    checked={draft.transport === "http"}
                    onChange={() => change({ transport: "http", entries: [] })}
                  />
                  HTTP
                </label>
              </div>
            </fieldset>

            {draft.transport === "stdio" ? (
              <>
                <div className="grid gap-1">
                  <Label htmlFor="mcp-command">Command</Label>
                  <Input
                    id="mcp-command"
                    placeholder="npx"
                    value={draft.command}
                    onChange={(event) => change({ command: event.target.value })}
                  />
                </div>
                <div className="grid gap-1">
                  <Label htmlFor="mcp-args">Arguments, one per line</Label>
                  <Textarea
                    id="mcp-args"
                    placeholder={"-y\n@modelcontextprotocol/server-filesystem"}
                    value={draft.args}
                    onChange={(event) => change({ args: event.target.value })}
                  />
                </div>
              </>
            ) : (
              <div className="grid gap-1">
                <Label htmlFor="mcp-url">URL</Label>
                <Input
                  id="mcp-url"
                  placeholder="https://mcp.example.com/sse"
                  value={draft.url}
                  onChange={(event) => change({ url: event.target.value })}
                />
                <p className="text-xs text-muted-foreground">
                  Don&apos;t put secrets in the URL; add them as headers.
                </p>
              </div>
            )}

            <fieldset className="grid gap-2">
              <legend className="text-sm font-medium">
                {draft.transport === "stdio" ? "Environment variables" : "Headers"}
              </legend>
              {draft.entries.map((entry, index) => (
                <div key={entry.id} className="flex gap-2">
                  <Input
                    aria-label={`Key ${index + 1}`}
                    placeholder={draft.transport === "stdio" ? "API_KEY" : "Authorization"}
                    disabled={entry.existing && entry.value === SECRET_REDACTED}
                    value={entry.key}
                    onChange={(event) =>
                      change({
                        entries: draft.entries.map((row, i) =>
                          i === index ? { ...row, key: event.target.value } : row,
                        ),
                      })
                    }
                  />
                  <Input
                    aria-label={`Value ${index + 1}`}
                    type="password"
                    placeholder="Secret value"
                    value={entry.value}
                    onChange={(event) =>
                      change({
                        entries: draft.entries.map((row, i) =>
                          i === index ? { ...row, value: event.target.value } : row,
                        ),
                      })
                    }
                  />
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    onClick={() =>
                      change({ entries: draft.entries.filter((_, i) => i !== index) })
                    }
                  >
                    Remove
                  </Button>
                </div>
              ))}
              <div>
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  onClick={() =>
                    change({
                      entries: [
                        ...draft.entries,
                        { id: randomUUID(), key: "", value: "", existing: false },
                      ],
                    })
                  }
                >
                  Add key
                </Button>
              </div>
            </fieldset>

            {error || serverError ? (
              <p role="alert" className="text-sm text-destructive">
                {error || serverError}
              </p>
            ) : null}
          </form>
        </DialogPanel>
        <DialogFooter>
          <Button variant="outline" onClick={onClose} disabled={pending}>
            Cancel
          </Button>
          <Button type="submit" form="mcp-server-form" disabled={pending}>
            Save
          </Button>
        </DialogFooter>
      </DialogPopup>
    </Dialog>
  );
}

function GlobalSkillsSection({ host }: { readonly host: HostSkillsMcpState }) {
  const isLive = host.status === "live";
  const [removing, setRemoving] = useState<GlobalSkillEntry | null>(null);
  const [copied, setCopied] = useState(false);
  const copyTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        clearTimeout(copyTimerRef.current);
        copyTimerRef.current = null;
      }
    };
  }, []);

  const folder = host.skillsInventory?.globalSkillsDir ?? null;
  // Settings › Global skills manages `<dataDir>/skills` (`goat:<folder>`) entries that can be
  // toggled and removed here; user-global/workspace skills appear in the composer `$` picker.
  const skills = (host.skillsInventory?.skills ?? []).filter(
    (skill) => skill.source === undefined || skill.source === "goat",
  );
  const disabledSet = new Set(host.settings.disabledGlobalSkills);
  const busy = host.skillsLoading || host.saving.disabledGlobalSkills === true;

  const copyFolder = () => {
    if (!folder) return;
    if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
      void navigator.clipboard.writeText(folder).then(() => {
        setCopied(true);
        if (copyTimerRef.current !== null) clearTimeout(copyTimerRef.current);
        copyTimerRef.current = setTimeout(() => {
          copyTimerRef.current = null;
          setCopied(false);
        }, 1500);
      });
    }
  };

  const setSkillEnabled = (name: string, enabled: boolean) => {
    const next = new Set(disabledSet);
    if (enabled) next.delete(name);
    else next.add(name);
    void host.saveSettings("disabledGlobalSkills", { disabledGlobalSkills: [...next] });
  };

  return (
    <SettingsSection id="global-skills" title="Global skills">
      {!isLive ? (
        <SettingsRow
          title="Global skills"
          description={host.status === "loading" ? HOST_LOADING_MESSAGE : HOST_UNAVAILABLE_MESSAGE}
        />
      ) : (
        <>
          <SettingsRow
            title="Skills folder"
            description={
              <span>
                Put a skill folder with a SKILL.md in this host&apos;s skills folder, then rescan.
                Call it in a message with <code>$goat:&lt;folder-name&gt;</code>.
                <br />
                {folder ? <code>{folder}</code> : "Rescan to show the folder path."}
              </span>
            }
            control={
              <div className="flex items-center gap-2">
                <Button size="sm" variant="outline" disabled={!folder} onClick={copyFolder}>
                  {copied ? "Copied" : "Copy path"}
                </Button>
                <Button
                  size="sm"
                  variant="outline"
                  disabled={busy}
                  onClick={() => void host.rescanGlobalSkills()}
                >
                  Rescan
                </Button>
              </div>
            }
          />
          {skills.length === 0 ? (
            <SettingsRow
              title="No GOAT skills yet"
              description="Add a skill folder containing SKILL.md, then rescan."
            />
          ) : null}
          {skills.map((skill) => (
            <SettingsRow
              key={skill.name}
              title={skill.displayName ? `${skill.displayName} (${skill.name})` : skill.name}
              description={skill.description ?? skill.path}
              control={
                <div className="flex items-center gap-2">
                  <Switch
                    aria-label={`Enable ${skill.name}`}
                    checked={!disabledSet.has(skill.name)}
                    disabled={busy}
                    onCheckedChange={(enabled) => setSkillEnabled(skill.name, Boolean(enabled))}
                  />
                  <Button
                    size="xs"
                    variant="outline"
                    disabled={busy}
                    onClick={() => setRemoving(skill)}
                  >
                    Remove
                  </Button>
                </div>
              }
            />
          ))}
          {host.skillsError || host.errors.disabledGlobalSkills ? (
            <p role="alert" className="px-4 py-1 text-sm text-destructive">
              {host.skillsError || host.errors.disabledGlobalSkills}
            </p>
          ) : null}

          <AlertDialog
            open={removing !== null}
            onOpenChange={(open) => {
              if (!open && !host.skillsLoading) setRemoving(null);
            }}
          >
            <AlertDialogPopup>
              <AlertDialogHeader>
                <AlertDialogTitle>Remove {removing?.name}?</AlertDialogTitle>
                <AlertDialogDescription>
                  This deletes the skill folder from this host. A linked folder is unlinked and its
                  target stays.
                </AlertDialogDescription>
              </AlertDialogHeader>
              {host.skillsError ? (
                <p role="alert" className="px-6 pb-2 text-sm text-destructive">
                  {host.skillsError}
                </p>
              ) : null}
              <AlertDialogFooter>
                <AlertDialogClose render={<Button variant="outline" />}>Cancel</AlertDialogClose>
                <Button
                  variant="destructive"
                  disabled={host.skillsLoading}
                  onClick={() => {
                    const target = removing;
                    if (target) {
                      void host.removeGlobalSkill(target.name).then((outcome) => {
                        if (outcome.ok) setRemoving(null);
                      });
                    }
                  }}
                >
                  Remove
                </Button>
              </AlertDialogFooter>
            </AlertDialogPopup>
          </AlertDialog>
        </>
      )}
    </SettingsSection>
  );
}
