// @vitest-environment jsdom
// The smaller places to write in: what was typed is there again after the page or dialog was away, and gone after Cancel.
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import type { BotProfile, ProactiveDraft, Project } from "@goat2/contracts-rs";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ProactiveDraftModal } from "../bot-home/ProactiveDraftModal.tsx";
import { NO_CHOICES } from "../cloud-agents/cloudSpawn.ts";
import { CloudHandoffDialog } from "../cloud-agents/CloudHandoffDialog.tsx";
import type { HandoffRequest } from "../cloud-agents/cloudHandoffState.ts";
import { CloudThreadView } from "../cloud-agents/CloudThreadView.tsx";
import { V1StartedThreadDetailsProvider } from "../details/V1ThreadDetailsPopover.tsx";
import { ReportProblemDialog } from "../help/ReportProblemDialog.tsx";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { V1I18n } from "../i18n.tsx";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { useBotDrafts } from "../settings/bot/useBotDrafts.ts";
import { ProjectScriptsCard } from "../settings/projects/ProjectScriptsCard.tsx";
import { UserMessageInlineEditor } from "../timeline/UserMessageInlineEditor.tsx";
import { useKeptEdit, type KeptEdit } from "./keptText.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
let end = () => {};
beforeEach(() => setWebLocaleForTest("en"));
afterEach(() => { end(); setWebLocaleForTest(null); document.body.innerHTML = ""; });

function app() {
  const fake = new FakeHost(demoWorld(), { connect: "open", latency: 0, now: () => "2026-12-12T08:30:00.000Z" });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  end = () => { act(() => root.unmount()); client.close(); fake.close(); };
  const show = (node: ReactNode) => act(async () => {
    root.render(<HostProvider value={{ client, now: () => new Date("2026-12-12T08:30:00.000Z"), desktop: false, build: null }}><V1I18n>{node}</V1I18n></HostProvider>);
    // discipline-allow: test-fixed-sleep 0ms macrotask turns for FakeHost answers and React act()
    for (let turn = 0; turn < 8; turn += 1) await new Promise((resolve) => setTimeout(resolve, 0));
  });
  return { fake, client, show };
}
const field = (selector: string) => document.body.querySelector<HTMLTextAreaElement | HTMLInputElement>(selector);
const type = (selector: string, value: string) => act(async () => {
  const element = field(selector)!;
  const proto = element instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
  Object.getOwnPropertyDescriptor(proto, "value")!.set!.call(element, value);
  element.dispatchEvent(new Event("input", { bubbles: true }));
});
const press = (label: string) => act(async () => { [...document.body.querySelectorAll("button")].find((b) => b.textContent?.trim() === label)!.click(); });

it("leaves the choice to the person when an edit is back at its start and somebody saved another text", async () => {
  const { show } = app();
  let edit!: KeptEdit;
  function Field({ saved }: { saved: string }) { edit = useKeptEdit("field", saved); return <p>{edit.text}</p>; }
  await show(<Field saved="one" />);
  await act(async () => edit.write("one!"));
  await show(<Field saved="two" />);
  await act(async () => edit.write("one"));
  expect(edit).toMatchObject({ text: "one", edited: true, newer: true });
  await act(async () => edit.write("two"));
  expect(edit).toMatchObject({ text: "two", edited: false });
});

it("names a newer version of an edited text, and goes on from a saved one", async () => {
  const { show } = app();
  let edit!: KeptEdit;
  function Field({ saved }: { saved: string | null }) { edit = useKeptEdit("field", saved); return <p>{edit.text}</p>; }
  await show(<Field saved="one" />);
  await act(async () => edit.write("mine"));
  await show(<Field saved={null} />);
  // Not known is not changed.
  expect(edit).toMatchObject({ text: "mine", edited: true, newer: false });
  await show(<Field saved="two" />);
  expect(edit).toMatchObject({ text: "mine", newer: true });
  // Saved meanwhile, with more typed after it.
  await act(async () => edit.write("mine and more"));
  await act(async () => edit.saved("mine"));
  await show(<Field saved="mine" />);
  expect(edit).toMatchObject({ text: "mine and more", newer: false });
  await act(async () => edit.saved("mine and more"));
  await show(<Field saved="mine and more" />);
  expect(edit.edited).toBe(false);
});

const script = (command: string) => ({ id: "build", name: "Build", command, icon: "build", runOnWorktreeCreate: false });
const project = (scripts: ReadonlyArray<ReturnType<typeof script>>) => ({ id: "p1", title: "goat", workspaceRoot: "/repo", scripts, repositoryActionsEnabled: true }) as unknown as Project;
const scripts = (value: Project) => <ProjectScriptsCard project={value} allScriptIds={["build"]} busy={false} onSaveScripts={async () => true} onSaveRepositoryActions={async () => {}} />;

it("a project script", async () => {
  const { show } = app();
  await show(scripts(project([script("make")])));
  await press("Edit");
  await type("[data-script-editor] textarea", "make release");
  await show(null);
  await show(scripts(project([script("make")])));
  expect(field("[data-script-editor] textarea")?.value).toBe("make release");
  await show(scripts(project([script("make all")])));
  expect(document.body.textContent).toContain("This changed while you were writing.");
  await press("Use the new version");
  expect(field("[data-script-editor] textarea")?.value).toBe("make all");
  await type("[data-script-editor] textarea", "dropped");
  await press("Cancel");
  await show(null);
  await show(scripts(project([script("make all")])));
  expect(field("[data-script-editor] textarea")).toBeNull();
});

it("a project script that was removed meanwhile is added again, and its text is not lost", async () => {
  const { show } = app();
  const saved = vi.fn(async (_scripts: ReadonlyArray<{ readonly id: string; readonly command: string }>) => true);
  const card = (value: Project) => <ProjectScriptsCard project={value} allScriptIds={value.scripts.map((item) => item.id)} busy={false} onSaveScripts={saved} onSaveRepositoryActions={async () => {}} />;
  await show(card(project([script("make")])));
  await press("Edit");
  await type("[data-script-editor] textarea", "make release");
  const other = { ...script("pnpm lint"), id: "lint", name: "Lint" };
  await show(card(project([other])));
  expect(field("[data-script-editor] textarea")?.value).toBe("make release");
  expect(document.body.textContent).toContain("This script was deleted.");
  await press("Save as new script");
  expect(saved.mock.calls[0]?.[0].map(({ id, command }) => [id, command])).toEqual([["lint", "pnpm lint"], ["build", "make release"]]);
});

it("a project script that is written further while it is being saved", async () => {
  const { show } = app();
  let done = () => {};
  const card = (value: Project) => <ProjectScriptsCard project={value} allScriptIds={["build"]} busy={false} onSaveScripts={() => new Promise((resolve) => { done = () => resolve(true); })} onSaveRepositoryActions={async () => {}} />;
  await show(card(project([script("make")])));
  await press("Edit");
  await type("[data-script-editor] textarea", "make release");
  await press("Save script");
  await show(null);
  await show(card(project([script("make")])));
  await type("[data-script-editor] textarea", "make release --fast");
  await act(async () => done());
  await show(card(project([script("make release")])));
  expect(field("[data-script-editor] textarea")?.value).toBe("make release --fast");
  // Its own save is not somebody else's change.
  expect(document.body.textContent).not.toContain("This changed while you were writing.");
});

it("a problem report", async () => {
  const { show } = app();
  const report = <ReportProblemDialog open activeThreadId={null} build={null} />;
  await show(report);
  await type("[data-report-problem-dialog] textarea", "It froze after");
  await show(null);
  await show(report);
  expect(field("[data-report-problem-dialog] textarea")?.value).toBe("It froze after");
});

it("a sent message being edited", async () => {
  const { show } = app();
  const onConfirm = vi.fn(async (): Promise<{ sent?: boolean } | void> => {});
  const editor = (messageId: string) => <UserMessageInlineEditor key={messageId} request={{ threadId: "t1", targetRunId: "r1", messageId, messageText: "Old text", checkpointTurn: null }} isWorking={false} busy={false} checkpointPending={null} onCancel={() => {}} onConfirm={onConfirm} onRestoreFilesOnly={async () => {}} />;
  const text = () => field("[data-user-message-editor] textarea")?.value;
  await show(editor("m1"));
  await type("[data-user-message-editor] textarea", "Better text");
  await show(editor("m2"));
  expect(text()).toBe("Old text");
  await show(editor("m1"));
  expect(text()).toBe("Better text");
  const send = () => act(async () => { field("[data-user-message-editor] textarea")!.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", metaKey: true, bubbles: true, cancelable: true })); });
  await send();
  expect(onConfirm).toHaveBeenCalledTimes(1);
  expect(text()).toBe("Better text");
  onConfirm.mockResolvedValue({ sent: true });
  await send();
  expect(text()).toBe("Old text");
});

it("a proactive reply", async () => {
  const { show } = app();
  const draft = (draftText: string) => ({ id: "d1", platform: "slack", channelId: "C1", channelName: "ops", draftText, status: "pending" }) as unknown as ProactiveDraft;
  const modal = (text: string) => <ProactiveDraftModal draft={draft(text)} onClose={() => {}} />;
  await show(modal("Done."));
  await type("[data-proactive-draft-textarea]", "Done, see the log.");
  await show(null);
  await show(modal("Done."));
  expect(field("[data-proactive-draft-textarea]")?.value).toBe("Done, see the log.");
});

it("the task of a handoff to the cloud", async () => {
  const { client, show } = app();
  const request = (prompt: string) => ({ checkout: { cwd: "/repo", machine: null, remoteName: "origin", remoteUrl: null }, target: null, choices: { limit: "", model: "" }, prompt, title: "T", thread: "t1", without: null, done: () => {} }) as unknown as HandoffRequest;
  const task = () => field('textarea[aria-label="Task for the agent"]')?.value;
  await show(<CloudHandoffDialog client={client} request={request("Fix it")} />);
  expect(task()).toBe("Fix it");
  await type('textarea[aria-label="Task for the agent"]', "Fix it and add a test");
  await show(null);
  await show(<CloudHandoffDialog client={client} request={request("Fix it")} />);
  expect(task()).toBe("Fix it and add a test");
  await show(null);
  await show(<CloudHandoffDialog client={client} request={request("Another task")} />);
  expect(task()).toBe("Another task");
});

it("asks about a key in the task of a handoff before anything starts", async () => {
  const { client, show } = app();
  const command = vi.spyOn(client, "command");
  const target = { providerId: "devinCloud", providerInstanceId: "p1", machine: null };
  const request = { checkout: { cwd: "/repo", machine: null, remoteName: "origin", remoteUrl: null }, target, choices: NO_CHOICES, prompt: "use ghp_abcdefghij1234567890klmnop", title: "T", thread: "t1", without: { remoteUrl: "https://example.com/r.git", branch: "main" }, done: () => {} } as unknown as HandoffRequest;
  await show(<CloudHandoffDialog client={client} request={request} />);
  const click = (selector: string) => act(async () => { document.body.querySelector<HTMLButtonElement>(selector)!.click(); await vi.dynamicImportSettled(); });
  const starts = () => command.mock.calls.map(([body]) => JSON.stringify(body)).filter((body) => body.includes("use "));
  // The branch is pushed, so its name says nothing of the key.
  expect(document.body.querySelector("[data-cloud-handoff-branch]")!.textContent).toMatch(/^goat-handoff\/t-\w+$/);
  await click("[data-cloud-handoff-without]");
  expect(starts()).toEqual([]);
  await click('[data-shield-action="redact"]');
  expect(starts()).toEqual([expect.stringContaining('"use [REDACTED:github-token]"')]);
});

it("a message to a cloud session", async () => {
  const { fake, client, show } = app();
  fake.serveCloudAgents();
  const dialog = (id: string) => <V1StartedThreadDetailsProvider><CloudThreadView key={id} client={client} sessionRef={{ id, machine: null }} onStartNew={() => {}} /></V1StartedThreadDetailsProvider>;
  const editor = () => document.body.querySelector<HTMLElement & { editor?: { commands: { insertContent: (text: string) => void } } }>("[data-chat-composer-area] [data-goat2-composer-editor]");
  await show(dialog("s-wait"));
  await vi.waitFor(() => expect(editor()?.editor).toBeDefined());
  await act(async () => { editor()?.editor?.commands.insertContent("Euro, please"); });
  await show(null);
  await show(dialog("s-pr"));
  await vi.waitFor(() => expect(editor()?.textContent).toBe(""));
  await show(dialog("s-wait"));
  await vi.waitFor(() => expect(editor()?.textContent).toBe("Euro, please"));
});

it("the edits of a bot, for its machine alone", async () => {
  const { show } = app();
  const bots = {} as Readonly<Record<string, BotProfile>>;
  let drafts!: ReturnType<typeof useBotDrafts>;
  function Page({ machine }: { machine: string | null }) { drafts = useBotDrafts(bots, machine); return null; }
  await show(<Page machine="studio" />);
  await act(async () => drafts.updateDraft("scout", "instructions")(() => ({ value: "For the studio", base: "" })));
  await show(<Page machine={null} />);
  expect(drafts.drafts).toEqual({});
  await show(<Page machine="studio" />);
  expect(drafts.drafts.scout?.instructions?.value).toBe("For the studio");
});
