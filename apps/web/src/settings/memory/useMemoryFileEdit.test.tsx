// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it } from "vitest";
import type { MemoryCommandOutcome, MemoryWriteFileOutcome } from "@goat2/client";
import { HostClient } from "../../host/client.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import type { MemoryFileDocument } from "../../host/memory.ts";
import { memoryStorage } from "../../host/outbox.ts";
import { OfflineTransport } from "../../host/transport.ts";
import { joinKept, leftOfKept } from "../../ui-state/joinKept.ts";
import { createKeptStore, keptStoreOf } from "../../ui-state/keptText.ts";
import { memoryPlaces, memorySaves } from "./memorySaves.ts";
import { useMemoryFileEdit } from "./useMemoryFileEdit.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
type Outcome = MemoryCommandOutcome<MemoryWriteFileOutcome>;
interface Sent { readonly text: string; readonly base: string | undefined; readonly shown: string | null; outcome?: Outcome; readonly answer: (outcome: Outcome) => void }

let root: Root, client: HostClient, visit = 0;
let edit!: ReturnType<typeof useMemoryFileEdit>;
let host: { text: string; sent: Sent[] };

function Page({ node, path }: { node: string | null; path: string }) { edit = useMemoryFileEdit(client, node, path); return null; }
const renderPage = (node: string | null, path: string, key: number) => act(async () => root.render(
  <HostProvider value={{ client, now: () => new Date(0), desktop: false, build: null }}><Page key={key} node={node} path={path} /></HostProvider>));
const open = (node: string | null = null, path = "USER.md") => renderPage(node, path, (visit += 1));

const rev = (text: string) => (text === "" ? "" : "rev:" + text);
const fileOf = (text: string) => ({ path: "USER.md", content: text, revision: rev(text) }) as MemoryFileDocument;
const run = (save: Sent) => {
  if (save.base !== undefined && save.base !== rev(host.text)) save.outcome = { ok: true, value: { status: "conflict", currentRevision: rev(host.text), currentContent: host.text } };
  else { host.text = save.text; save.outcome = { ok: true, value: { status: "ok", edit: { revision: rev(save.text) } as never } }; }
};
const answer = (save: Sent, outcome: Outcome = save.outcome!) => act(async () => save.answer(outcome));
const finish = (i = 0, outcome?: Outcome) => { run(host.sent[i]!); return answer(host.sent[i]!, outcome); };
const reply = (i = 0, outcome?: Outcome) => answer(host.sent[i]!, outcome);

const LOST: Outcome = { ok: false, kind: "failed", message: "No answer from the host yet." };
const FULL: Outcome = { ok: false, kind: "budget_full", message: "Memory is full." };
const CLOSED: Outcome = { ok: false, kind: "failed", message: "Lost the connection before the host answered." };
const SHRINK: Outcome = { ok: true, value: { status: "shrink_refused", path: "USER.md", oldBytes: 9000, newBytes: 90, dropPercent: 99 } };
const CONFLICT = { currentRevision: "rev:A foreign", currentContent: "A foreign" };

const openEditor = () => act(async () => edit.start(rev(host.text), host.text));
const write = (text: string) => act(async () => { edit.write(text, fileOf(edit.baseContent)); });
const text = () => edit.edit?.text ?? edit.baseContent;
const save = async (answers?: { readonly currentRevision: string; readonly currentContent: string }) => {
  const mine = text(), shown = answers?.currentContent ?? null;
  await act(async () => edit.save({
    text: mine, baseRevision: answers?.currentRevision ?? edit.baseRevision ?? undefined, saved: () => {},
    send: (base) => new Promise<Outcome>((resolve) => host.sent.push({ text: mine, base, shown, answer: resolve })),
  }));
};
const cancel = () => act(async () => { edit.drop(); edit.close(); });
const theirs = () => act(async () => { const { currentRevision, currentContent } = edit.problem.conflict!; edit.drop(); edit.start(currentRevision, currentContent); });
const keepMine = () => save(edit.problem.conflict!);
const startEdit = async (draft?: string, doSave = false) => { await openEditor(); if (draft !== undefined) await write(draft); if (doSave) await save(); };
const restart = async (draft?: string, doSave = false) => { await cancel(); await startEdit(draft, doSave); };
const savedAndBack = async () => { await startEdit("A one", true); await open(); };
const notedAndSaved = async (draft = "A one two") => { await savedAndBack(); await write(draft); await save(); };
const lostLanded = async () => { await savedAndBack(); await finish(0, LOST); };
const conflict = async (foreign = "A foreign") => { await savedAndBack(); host.text = foreign; await finish(0); };
const keptMine = async () => { await conflict(); await keepMine(); };
const saveAndFinish = async (i: number) => { await save(); await finish(i); };
const keepAndFinish = async (i: number) => { await keepMine(); await finish(i); };

beforeEach(async () => {
  client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
  root = createRoot(document.createElement("div"));
  host = { text: "A", sent: [] };
  await open();
});
afterEach(() => { act(() => root.unmount()); client.close(); });

it("names a file that was not saved only on the page of its machine", async () => {
  await open("studio");
  await startEdit("A one", true);
  await reply(0, FULL);
  expect(edit).toMatchObject({ notSaved: ["USER.md"], problem: { error: "Memory is full." } });
  await open(null);
  expect(edit).toMatchObject({ notSaved: [], edit: undefined });
  await open("studio", "MEMORY.md");
  expect(edit.notSaved).toEqual(["USER.md"]);
});

it("names no file whose edit was thrown away before its save failed", async () => {
  await savedAndBack();
  await cancel();
  await reply(0, FULL);
  expect(edit).toMatchObject({ notSaved: [], editing: false });
});

it("sends one save at a time and what was noted meanwhile once, on the revision of the answer", async () => {
  await notedAndSaved();
  expect(host.sent).toHaveLength(1);
  expect(edit.saving).toBe(true);
  await finish(0);
  expect(host.sent.map(({ text: sent, base }) => [sent, base])).toEqual([["A one", "rev:A"], ["A one two", "rev:A one"]]);
  await finish(1);
  expect(edit).toMatchObject({ editing: false, saving: false, notSaved: [] });
  expect(host).toMatchObject({ text: "A one two", sent: { length: 2 } });
});

it.each([["a conflict", undefined], ["a failure", FULL], ["no answer", LOST]] as const)("sends nothing more after %s, and the text stays", async (_name, outcome) => {
  await notedAndSaved();
  host.text = "A foreign";
  await finish(0, outcome);
  expect(host).toMatchObject({ text: "A foreign", sent: { length: 1 } });
  expect(edit).toMatchObject({ saving: false, edit: { text: "A one two" }, notSaved: ["USER.md"] });
  expect(edit.problem.conflict?.currentContent ?? edit.problem.error).toBe(outcome ? outcome.ok ? "" : outcome.message : "A foreign");
});

it("never sends the save of a cancelled edit again on the version another device saved", async () => {
  await savedAndBack();
  host.text = "A foreign";
  await restart("A foreign two");
  await finish(0);
  expect(host).toMatchObject({ text: "A foreign", sent: { length: 1 } });
  expect(edit).toMatchObject({ edit: { text: "A foreign two" }, problem: { conflict: null, waited: false }, notSaved: [] });
  await saveAndFinish(1);
  expect(host.text).toBe("A foreign two");
  expect(edit.editing).toBe(false);
});

it("does not send the next save again after Load theirs", async () => {
  await notedAndSaved();
  host.text = "A foreign";
  await finish(0);
  await theirs();
  expect(edit).toMatchObject({ edit: undefined, baseContent: "A foreign", editing: true, notSaved: [] });
  await write("A foreign two");
  expect(host).toMatchObject({ text: "A foreign", sent: { length: 1 } });
});

it.each(["Cancel", "another edit"])("does not send what was noted before %s", async (way) => {
  await notedAndSaved();
  await open();
  if (way === "Cancel") await cancel(); else await openEditor();
  await finish(0);
  expect(host).toMatchObject({ text: "A one", sent: { length: 1 } });
});

it("tells another edit that waited for a save which failed that its text did not go out", async () => {
  await savedAndBack();
  host.text = "A foreign";
  await restart("A foreign two", true);
  await finish(0);
  expect(edit).toMatchObject({ saving: false, edit: { text: "A foreign two" }, problem: { waited: true, conflict: null }, notSaved: ["USER.md"] });
  await saveAndFinish(1);
  expect(host.text).toBe("A foreign two");
});

it("sends another edit on its own version when the save before it is older", async () => {
  await savedAndBack();
  run(host.sent[0]!);
  host.text = "A one foreign";
  await restart("A one foreign two", true);
  await reply(0);
  expect(host.sent[1]).toMatchObject({ base: "rev:A one foreign" });
});

it("sends another edit of the same version on the revision of the save before it", async () => {
  await savedAndBack();
  await restart("A two", true);
  await finish(0);
  await finish(1);
  expect(host.text).toBe("A two");
  expect(edit.editing).toBe(false);
});

it("lets a late good answer change only the edit it was sent for", async () => {
  await savedAndBack();
  run(host.sent[0]!);
  host.text = "A one foreign";
  await restart("A one foreign two");
  await reply(0);
  expect(edit).toMatchObject({ baseRevision: "rev:A one foreign", edit: { text: "A one foreign two" } });
  await restart();
  expect(edit).toMatchObject({ editing: true, edit: undefined });
});

it("keeps an editor open that was opened after the save of a cancelled edit", async () => {
  await savedAndBack();
  await restart();
  await finish(0);
  expect(edit).toMatchObject({ editing: true, baseRevision: "rev:A" });
});

it("goes on with a line that was taken back while its save ran", async () => {
  await savedAndBack();
  await write("A");
  expect(edit.edit?.text).toBe("A");
  await finish(0);
  expect(edit).toMatchObject({ editing: true, baseRevision: "rev:A one", edit: { text: "A" } });
  await saveAndFinish(1);
  expect(host.text).toBe("A");
  expect(edit.editing).toBe(false);
});

it("keeps a line taken back after its save got no answer, and drops one taken back otherwise", async () => {
  await savedAndBack();
  await reply(0, LOST);
  await write("A");
  expect(edit.edit?.text).toBe("A");
  await restart("A one");
  await write("A");
  expect(edit).toMatchObject({ edit: undefined, editing: true, baseContent: "A" });
});

it("sees its own save in a conflict with a text whose answer was lost", async () => {
  await lostLanded();
  await write("A one two");
  await saveAndFinish(1);
  expect(host.sent).toHaveLength(2);
  expect(edit).toMatchObject({ baseRevision: "rev:A one", edit: { text: "A one two" }, problem: { conflict: null, waited: true } });
  await save();
  expect(edit.problem.waited).toBe(false);
  await finish(2);
  expect(host.text).toBe("A one two");
  expect(edit.editing).toBe(false);
});

it("offers Done again when it was Keep mine whose answer was lost", async () => {
  await keptMine();
  await finish(1, LOST);
  await write("A one two");
  await keepAndFinish(2);
  expect(edit).toMatchObject({ baseRevision: "rev:A one", problem: { conflict: null, waited: true } });
});

it("keeps the text of the first save when a noted one goes out after it", async () => {
  await notedAndSaved();
  await open();
  await write("A one");
  await finish(0);
  await finish(1);
  expect(host.text).toBe("A one two");
  expect(edit).toMatchObject({ editing: true, baseRevision: "rev:A one two", edit: { text: "A one" } });
});

it("forgets which file was edited last when all of its text was saved, and only then", async () => {
  const store = keptStoreOf(client), last = memoryPlaces(null, null).editedFile;
  await savedAndBack();
  store.update(last, () => "USER.md");
  await write("A one two");
  await finish(0);
  expect(store.get(last)).toBe("USER.md");
  await saveAndFinish(1);
  expect(store.get(last)).toBeUndefined();
});

it("does not send a noted text that was saved already", async () => {
  await savedAndBack();
  await saveAndFinish(0);
  expect(host.sent).toHaveLength(1);
  expect(edit).toMatchObject({ editing: false, saving: false });
});

it("lets the host compare another edit when the text of the save before it came from another device", async () => {
  await savedAndBack();
  await restart("A two", true);
  host.text = "A one";
  await finish(0);
  await finish(1);
  expect(host.text).toBe("A one");
  expect(edit.problem.conflict?.currentContent).toBe("A one");
});

it("goes on with a line of another edit that was taken back while its text is noted", async () => {
  await savedAndBack();
  await restart("A two", true);
  await open();
  await write("A");
  expect(edit.edit?.text).toBe("A");
});

it("drops a line taken back after the host refused its save", async () => {
  await savedAndBack();
  await reply(0, FULL);
  await write("A");
  expect(edit).toMatchObject({ edit: undefined, editing: true });
});

it("lets the editor of a page that was opened while a save runs go on, and saves another machine's file beside it", async () => {
  await startEdit("A one", true);
  expect(edit.saving).toBe(true);
  await open();
  expect(edit.saving).toBe(false);
  await open("studio");
  await startEdit("A studio", true);
  expect(host.sent).toHaveLength(2);
});

it("never takes the open editor of one file for another file", async () => {
  await openEditor();
  await renderPage(null, "MEMORY.md", visit);
  expect(edit).toMatchObject({ editing: false, baseRevision: null });
});

it("still asks when another device saved after a save whose answer was lost", async () => {
  await lostLanded();
  host.text = "A one foreign";
  await write("A one two");
  await saveAndFinish(1);
  expect(edit.problem).toMatchObject({ waited: false, conflict: { currentContent: "A one foreign" } });
});

it("takes a conflict with the very text it sent as saved", async () => {
  await lostLanded();
  await saveAndFinish(1);
  expect(edit).toMatchObject({ editing: false, notSaved: [] });
});

it("never replaces a file that was written again after Keep mine on a deleted one", async () => {
  await conflict("");
  expect(edit.problem.conflict).toEqual({ currentRevision: "", currentContent: "" });
  host.text = "From an agent";
  await keepAndFinish(1);
  expect(host.text).toBe("From an agent");
  expect(edit).toMatchObject({ edit: { text: "A one" }, problem: { conflict: { currentContent: "From an agent" } } });
});

it("never replaces a newer Keep mine with an earlier one that arrives late", async () => {
  await conflict("");
  await keepMine();
  await reply(1, LOST);
  await write("A one two");
  await keepAndFinish(2);
  run(host.sent[1]!);
  expect(host.text).toBe("A one two");
  expect(edit.editing).toBe(false);
});

it("asks about a deleted file also when the text is empty", async () => {
  await startEdit("", true);
  host.text = "";
  await reply(0, LOST);
  await saveAndFinish(1);
  expect(edit).toMatchObject({ editing: true, problem: { waited: false, conflict: { currentRevision: "" } } });
  await cancel();
  host.text = "A";
  await startEdit("", true);
  host.text = "";
  await finish(2);
  expect(edit.problem.conflict).toEqual({ currentRevision: "", currentContent: "" });
});

it("takes back what it said about unsaved text when nothing is left to save", async () => {
  await savedAndBack();
  await restart("A two", true);
  await reply(0, LOST);
  expect(edit).toMatchObject({ problem: { waited: true }, notSaved: ["USER.md"] });
  await write("A");
  expect(edit).toMatchObject({ editing: true, edit: undefined, problem: { waited: false }, notSaved: [] });
});

it.each(["before", "after"])("has nothing left to save when the text is typed back to an arrived save %s the answer", async (when) => {
  await lostLanded();
  await write("A one two");
  await save();
  await open();
  if (when === "before") await write("A one");
  await finish(1);
  if (when === "after") {
    expect(edit).toMatchObject({ problem: { waited: true }, notSaved: ["USER.md"] });
    await write("A one");
  }
  expect(edit).toMatchObject({ edit: undefined, problem: { waited: false }, notSaved: [] });
  expect(host).toMatchObject({ text: "A one", sent: { length: 2 } });
});

it("still says that another device saved when the change is taken back", async () => {
  await conflict();
  await write("A");
  expect(edit).toMatchObject({ editing: true, edit: undefined, problem: { conflict: { currentContent: "A foreign" } } });
});

it("says why a save failed in an editor without a change of its own", async () => {
  await startEdit(undefined, true);
  await reply(0, FULL);
  expect(edit).toMatchObject({ editing: true, edit: undefined, saving: false, problem: { error: "Memory is full." } });
});

it("offers no choice about a conflict any more while Keep mine is on its way", async () => {
  await keptMine();
  await open();
  expect(edit).toMatchObject({ edit: { text: "A one" }, problem: { conflict: null } });
  await reply(1, LOST);
  await keepMine();
  expect(host.sent[2]).toMatchObject({ text: "A one", base: "rev:A foreign" });
});

it.each([["was refused", FULL], ["got no answer", LOST], ["lost its connection", CLOSED], ["raised a question", SHRINK]] as const)("has the conflict and its own version back when Keep mine %s", async (_name, outcome) => {
  await keptMine();
  expect(edit).toMatchObject({ baseRevision: "rev:A", baseContent: "A" });
  await reply(1, outcome);
  expect(edit).toMatchObject({ baseRevision: "rev:A", edit: { text: "A one" }, notSaved: ["USER.md"], problem: { conflict: CONFLICT, shrink: outcome === SHRINK, error: outcome.ok ? null : outcome.message } });
  await act(async () => edit.dismissShrink());
  await write("A one two");
  expect(edit.problem).toMatchObject({ conflict: CONFLICT, shrink: false });
  await saveAndFinish(2);
  expect(host.text).toBe("A foreign");
  await keepAndFinish(3);
  expect(host.text).toBe("A one two");
  expect(edit).toMatchObject({ editing: false, notSaved: [] });
});

it("has the conflict back in an editor without a change of its own when Keep mine failed", async () => {
  await startEdit(undefined, true);
  host.text = "A foreign";
  await finish(0);
  await keepMine();
  await reply(1, FULL);
  expect(edit).toMatchObject({ edit: undefined, baseRevision: "rev:A", problem: { conflict: CONFLICT, error: "Memory is full." } });
});

it("does not send what was noted behind a Keep mine that failed", async () => {
  await keptMine();
  await open();
  await write("A one two");
  await save();
  await reply(1, FULL);
  expect(host).toMatchObject({ text: "A foreign", sent: { length: 2 } });
  expect(edit).toMatchObject({ baseRevision: "rev:A", edit: { text: "A one two" }, problem: { conflict: CONFLICT } });
});

it("says nothing about unsaved text when the edit that waited was typed back to its start", async () => {
  const store = keptStoreOf(client), last = memoryPlaces(null, null).editedFile;
  await savedAndBack();
  await restart("A two");
  store.update(last, () => "USER.md");
  await save();
  await open();
  await write("A");
  host.text = "A foreign";
  await finish(0);
  expect(edit).toMatchObject({ editing: true, edit: undefined, problem: { waited: false, conflict: null }, notSaved: [] });
  expect(store.get(last)).toBeUndefined();
  expect(host.sent).toHaveLength(1);
});

it("forgets an unanswered save once a later one succeeded", async () => {
  await savedAndBack();
  await reply(0, LOST);
  await write("A one two");
  await save();
  await open();
  await write("A one two three");
  await finish(1);
  expect(edit.edit?.text).toBe("A one two three");
  await write("A one two");
  expect(edit).toMatchObject({ editing: true, edit: undefined });
});

it("leaves the save of another client alone when an earlier one ends", async () => {
  const later = createKeptStore<unknown>(), first = createKeptStore<unknown>();
  const sent: Array<{ text: string; base: string | undefined; answer: (outcome: Outcome) => void }> = [];
  const ask = (store: typeof later, saved: string) => memorySaves(store, null, "USER.md").request({
    editId: 1, text: saved, baseRevision: "rev:A", conflict: null, page: 1, saved: () => {},
    send: (base) => new Promise<Outcome>((resolve) => sent.push({ text: saved, base, answer: resolve })),
  });
  const ok = (saved: string): Outcome => ({ ok: true, value: { status: "ok", edit: { revision: rev(saved) } as never } });
  ask(later, "A one");
  ask(first, "A two");
  first.moveTo(later, joinKept, leftOfKept);
  ask(later, "A two three");
  await act(async () => sent[0]!.answer(ok("A one")));
  expect(sent.map((item) => item.text)).toEqual(["A one", "A two"]);
  ask(later, "A two three four");
  expect(sent).toHaveLength(2);
  await act(async () => sent[1]!.answer(ok("A two")));
  expect(sent.slice(2).map(({ text: words, base }) => [words, base])).toEqual([["A two three four", "rev:A two"]]);
});

it("never loses a line of another device, sends once for one Done and keeps what is not saved, in every order", async () => {
  let seed = 7;
  const random = (count: number) => { seed = (seed * 1103515245 + 12345) % 2147483648; return Math.floor(seed / 65536) % count; };
  for (let walk = 0; walk < 1000; walk += 1) {
    await open(null, "walk-" + String(walk) + ".md");
    host = { text: "A", sent: [] };
    const foreign: string[] = [], steps: string[] = [], answered = new Set<Sent>(), landed = new Set<string>();
    let dones = 0, words = 0, lines = 0, unsaved: string | null = null;
    const check = () => {
      const story = steps.join(", ");
      for (const line of foreign) expect(host.text, story).toContain(line);
      expect(host.sent.length, story).toBeLessThanOrEqual(dones);
      expect(host.sent.filter((sent) => !answered.has(sent)).length, story).toBeLessThanOrEqual(1);
      if (unsaved !== null) expect([edit.edit?.text, ...landed], story).toContain(unsaved);
    };
    const land = (sent: Sent) => {
      run(sent);
      if (!sent.outcome?.ok || sent.outcome.value.status !== "ok") return;
      landed.add(sent.text);
      foreign.splice(0, foreign.length, ...foreign.filter((line) => !sent.shown?.includes(line)));
    };
    const refuse = async (sent: Sent, outcome: Outcome) => { sent.outcome = outcome; answered.add(sent); await answer(sent); };
    const begin = walk % 2 === 1 ? ["edit", "write", "foreign", "done", "answer", "mine"] : [];
    for (let step = 0; step < begin.length + 16; step += 1) {
      const waiting = host.sent.find((sent) => !answered.has(sent)), late = host.sent.find((sent) => !sent.outcome);
      const can: Record<string, (() => Promise<unknown> | void) | false> = {
        write: edit.editing && !edit.saving && (async () => { words += 1; unsaved = text() + " w" + String(words) + "."; await write(unsaved); }),
        undo: edit.edit !== undefined && !edit.saving && (async () => { await write(edit.baseContent); unsaved = edit.edit?.text ?? null; }),
        done: edit.editing && !edit.saving && (edit.problem.conflict === null || edit.problem.shrink) && (async () => { dones += 1; await save(); }),
        leave: () => open(null, "walk-" + String(walk) + ".md"),
        cancel: edit.editing && !edit.saving && (async () => { unsaved = null; await cancel(); }),
        edit: !edit.editing && host.text !== "" && (() => openEditor()),
        vanish: () => { foreign.length = 0; host.text = ""; },
        mine: edit.problem.conflict !== null && !edit.problem.shrink && !edit.saving && (async () => { dones += 1; await keepMine(); }),
        anyway: edit.problem.shrink && !edit.saving && (async () => { dones += 1; await save(edit.problem.conflict ?? undefined); }),
        goOn: edit.problem.shrink && !edit.saving && (() => act(async () => edit.dismissShrink())),
        full: waiting !== undefined && !waiting.outcome && (() => refuse(waiting, FULL)),
        question: waiting !== undefined && !waiting.outcome && (() => refuse(waiting, SHRINK)),
        theirs: edit.problem.conflict !== null && !edit.problem.shrink && edit.problem.conflict.currentRevision !== "" && !edit.saving && (async () => { unsaved = null; await theirs(); }),
        foreign: () => { lines += 1; foreign.push(" f" + String(lines) + "."); host.text += foreign.at(-1)!; },
        land: late !== undefined && (() => land(late)),
        answer: waiting !== undefined && (async () => { if (!waiting.outcome) land(waiting); answered.add(waiting); await answer(waiting); }),
        lose: waiting !== undefined && (async () => { answered.add(waiting); await answer(waiting, LOST); }),
      };
      const possible = Object.keys(can).filter((name) => can[name]);
      const name = begin[step] ?? possible[random(possible.length)]!;
      steps.push(name);
      await (can[name] as () => Promise<unknown> | void)();
      check();
    }
  }
}, 60_000);
