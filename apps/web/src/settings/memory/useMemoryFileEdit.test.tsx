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
let root: Root, client: HostClient, visit = 0;
let edit!: ReturnType<typeof useMemoryFileEdit>;
function Page({ node, path }: { node: string | null; path: string }) { edit = useMemoryFileEdit(client, node, path); return null; }
/** Opens the page anew, as after another page. */
const open = (node: string | null = null, path = "USER.md") => act(async () => root.render(
  <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><Page key={(visit += 1)} node={node} path={path} /></HostProvider>));

/** One file on a host that names a text by its content, as the real one does, and takes a save only on the text it holds. */
interface Sent { readonly text: string; readonly base: string | undefined; readonly shown: string | null; outcome?: Outcome; readonly answer: (outcome: Outcome) => void }
let host: { text: string; sent: Sent[] };
/** A deleted file is the empty text here, and has the empty revision. */
const rev = (text: string) => (text === "" ? "" : "rev:" + text);
const fileOf = (text: string) => ({ path: "USER.md", content: text, revision: rev(text) }) as MemoryFileDocument;
/** The host runs the save. */
const run = (save: Sent) => {
  // Without a base the host replaces whatever is there.
  if (save.base !== undefined && save.base !== rev(host.text)) save.outcome = { ok: true, value: { status: "conflict", currentRevision: rev(host.text), currentContent: host.text } };
  else {
    host.text = save.text;
    save.outcome = { ok: true, value: { status: "ok", edit: { revision: rev(save.text) } as never } };
  }
};
const answer = (save: Sent, outcome: Outcome = save.outcome!) => act(async () => save.answer(outcome));
const LOST: Outcome = { ok: false, kind: "failed", message: "No answer from the host yet." };
const FULL: Outcome = { ok: false, kind: "budget_full", message: "Memory is full." };
const CLOSED: Outcome = { ok: false, kind: "failed", message: "Lost the connection before the host answered." };
const SHRINK: Outcome = { ok: true, value: { status: "shrink_refused", path: "USER.md", oldBytes: 9000, newBytes: 90, dropPercent: 99 } };

const openEditor = () => act(async () => edit.start(rev(host.text), host.text));
const write = (text: string) => act(async () => { edit.write(text, fileOf(edit.baseContent)); });
const text = () => edit.edit?.text ?? edit.baseContent;
/** Keep mine passes the conflict it answers. */
const save = async (answers?: { readonly currentRevision: string; readonly currentContent: string }) => {
  const mine = text(), shown = answers?.currentContent ?? null;
  await act(async () => edit.save({
    text: mine, baseRevision: answers?.currentRevision ?? edit.baseRevision ?? undefined, saved: () => {},
    send: (base) => new Promise<Outcome>((resolve) => host.sent.push({ text: mine, base, shown, answer: resolve })),
  }));
};
const cancel = () => act(async () => { edit.drop(); edit.close(); });
const theirs = () => act(async () => { const { currentRevision, currentContent } = edit.problem.conflict!; edit.drop(); edit.start(currentRevision, currentContent); });

beforeEach(async () => {
  client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
  root = createRoot(document.createElement("div"));
  host = { text: "A", sent: [] };
  await open();
});
afterEach(() => { act(() => root.unmount()); client.close(); });

const keepMine = () => save(edit.problem.conflict!);

/** An edit whose save is on its way while the page was left and opened again. */
const savedAndBack = async () => {
  await openEditor();
  await write("A one");
  await save();
  await open();
};

it("names a file that was not saved only on the page of its machine", async () => {
  await open("studio");
  await openEditor();
  await write("A one");
  await save();
  await answer(host.sent[0]!, FULL);
  expect(edit.notSaved).toEqual(["USER.md"]);
  expect(edit.problem.error).toBe("Memory is full.");
  await open(null);
  expect(edit.notSaved).toEqual([]);
  expect(edit.edit).toBeUndefined();
  await open("studio", "MEMORY.md");
  expect(edit.notSaved).toEqual(["USER.md"]);
});

it("names no file whose edit was thrown away before its save failed", async () => {
  await savedAndBack();
  await cancel();
  await answer(host.sent[0]!, FULL);
  expect(edit).toMatchObject({ notSaved: [], editing: false });
});

it("sends one save at a time and what was noted meanwhile once, on the revision of the answer", async () => {
  await savedAndBack();
  await write("A one two");
  await save();
  expect(host.sent).toHaveLength(1);
  expect(edit.saving).toBe(true);
  run(host.sent[0]!);
  await answer(host.sent[0]!);
  expect(host.sent.map(({ text: sent, base }) => [sent, base])).toEqual([["A one", "rev:A"], ["A one two", "rev:A one"]]);
  run(host.sent[1]!);
  await answer(host.sent[1]!);
  expect(edit).toMatchObject({ editing: false, saving: false, notSaved: [] });
  expect(host).toMatchObject({ text: "A one two", sent: { length: 2 } });
});

it.each([["a conflict", undefined], ["a failure", FULL], ["no answer", LOST]] as const)("sends nothing more after %s, and the text stays", async (_name, outcome) => {
  await savedAndBack();
  await write("A one two");
  await save();
  host.text = "A foreign";
  run(host.sent[0]!);
  await answer(host.sent[0]!, outcome);
  expect(host).toMatchObject({ text: "A foreign", sent: { length: 1 } });
  expect(edit).toMatchObject({ saving: false, edit: { text: "A one two" }, notSaved: ["USER.md"] });
  expect(edit.problem.conflict?.currentContent ?? edit.problem.error).toBe(outcome ? outcome.ok ? "" : outcome.message : "A foreign");
});

it("never sends the save of a cancelled edit again on the version another device saved", async () => {
  await savedAndBack();
  host.text = "A foreign";
  await cancel();
  await openEditor();
  await write("A foreign two");
  run(host.sent[0]!);
  await answer(host.sent[0]!);
  expect(host).toMatchObject({ text: "A foreign", sent: { length: 1 } });
  // The old answer is not about this edit.
  expect(edit).toMatchObject({ edit: { text: "A foreign two" }, problem: { conflict: null, waited: false }, notSaved: [] });
  await save();
  run(host.sent[1]!);
  await answer(host.sent[1]!);
  expect(host.text).toBe("A foreign two");
  expect(edit.editing).toBe(false);
});

it("does not send the next save again after Load theirs", async () => {
  await savedAndBack();
  await write("A one two");
  await save();
  host.text = "A foreign";
  run(host.sent[0]!);
  await answer(host.sent[0]!);
  await theirs();
  expect(edit).toMatchObject({ edit: undefined, baseContent: "A foreign", editing: true, notSaved: [] });
  await write("A foreign two");
  expect(host).toMatchObject({ text: "A foreign", sent: { length: 1 } });
});

it.each(["Cancel", "another edit"])("does not send what was noted before %s", async (way) => {
  await savedAndBack();
  await write("A one two");
  await save();
  await open();
  if (way === "Cancel") await cancel(); else await openEditor();
  run(host.sent[0]!);
  await answer(host.sent[0]!);
  expect(host).toMatchObject({ text: "A one", sent: { length: 1 } });
});

it("tells another edit that waited for a save which failed that its text did not go out", async () => {
  await savedAndBack();
  host.text = "A foreign";
  await cancel();
  await openEditor();
  await write("A foreign two");
  await save();
  run(host.sent[0]!);
  await answer(host.sent[0]!);
  expect(edit).toMatchObject({ saving: false, edit: { text: "A foreign two" }, problem: { waited: true, conflict: null }, notSaved: ["USER.md"] });
  await save();
  run(host.sent[1]!);
  await answer(host.sent[1]!);
  expect(host.text).toBe("A foreign two");
});

it("sends another edit on its own version when the save before it is older", async () => {
  await savedAndBack();
  run(host.sent[0]!);
  host.text = "A one foreign";
  await cancel();
  await openEditor();
  await write("A one foreign two");
  await save();
  await answer(host.sent[0]!);
  expect(host.sent[1]).toMatchObject({ base: "rev:A one foreign" });
});

it("sends another edit of the same version on the revision of the save before it", async () => {
  await savedAndBack();
  await cancel();
  await openEditor();
  await write("A two");
  await save();
  run(host.sent[0]!);
  await answer(host.sent[0]!);
  run(host.sent[1]!);
  await answer(host.sent[1]!);
  expect(host.text).toBe("A two");
  expect(edit.editing).toBe(false);
});

it("lets a late good answer change only the edit it was sent for", async () => {
  await savedAndBack();
  run(host.sent[0]!);
  host.text = "A one foreign";
  await cancel();
  await openEditor();
  await write("A one foreign two");
  await answer(host.sent[0]!);
  expect(edit).toMatchObject({ baseRevision: "rev:A one foreign", edit: { text: "A one foreign two" } });
  // Nor does it close an editor in which nothing is written yet.
  await cancel();
  await openEditor();
  expect(edit).toMatchObject({ editing: true, edit: undefined });
});

it("keeps an editor open that was opened after the save of a cancelled edit", async () => {
  await savedAndBack();
  await cancel();
  await openEditor();
  run(host.sent[0]!);
  await answer(host.sent[0]!);
  expect(edit).toMatchObject({ editing: true, baseRevision: "rev:A" });
});

it("goes on with a line that was taken back while its save ran", async () => {
  await savedAndBack();
  await write("A");
  expect(edit.edit?.text).toBe("A");
  run(host.sent[0]!);
  await answer(host.sent[0]!);
  expect(edit).toMatchObject({ editing: true, baseRevision: "rev:A one", edit: { text: "A" } });
  await save();
  run(host.sent[1]!);
  await answer(host.sent[1]!);
  expect(host.text).toBe("A");
  expect(edit.editing).toBe(false);
});

it("keeps a line taken back after its save got no answer, and drops one taken back otherwise", async () => {
  await savedAndBack();
  await answer(host.sent[0]!, LOST);
  await write("A");
  expect(edit.edit?.text).toBe("A");
  await cancel();
  await openEditor();
  await write("A one");
  await write("A");
  expect(edit).toMatchObject({ edit: undefined, editing: true, baseContent: "A" });
});

it("sees its own save in a conflict with a text whose answer was lost", async () => {
  await savedAndBack();
  run(host.sent[0]!);
  await answer(host.sent[0]!, LOST);
  await write("A one two");
  await save();
  run(host.sent[1]!);
  await answer(host.sent[1]!);
  // One Done sends once. The person is told, and no other device is named.
  expect(host.sent).toHaveLength(2);
  expect(edit).toMatchObject({ baseRevision: "rev:A one", edit: { text: "A one two" }, problem: { conflict: null, waited: true } });
  await save();
  expect(edit.problem.waited).toBe(false);
  run(host.sent[2]!);
  await answer(host.sent[2]!);
  expect(host.text).toBe("A one two");
  expect(edit.editing).toBe(false);
});

it("offers Done again when it was Keep mine whose answer was lost", async () => {
  await savedAndBack();
  host.text = "A foreign";
  run(host.sent[0]!);
  await answer(host.sent[0]!);
  await keepMine();
  run(host.sent[1]!);
  await answer(host.sent[1]!, LOST);
  await write("A one two");
  await keepMine();
  run(host.sent[2]!);
  await answer(host.sent[2]!);
  expect(edit).toMatchObject({ baseRevision: "rev:A one", problem: { conflict: null, waited: true } });
});

it("keeps the text of the first save when a noted one goes out after it", async () => {
  await savedAndBack();
  await write("A one two");
  await save();
  await open();
  await write("A one");
  run(host.sent[0]!);
  await answer(host.sent[0]!);
  run(host.sent[1]!);
  await answer(host.sent[1]!);
  expect(host.text).toBe("A one two");
  expect(edit).toMatchObject({ editing: true, baseRevision: "rev:A one two", edit: { text: "A one" } });
});

it("forgets which file was edited last when all of its text was saved, and only then", async () => {
  const store = keptStoreOf(client), last = memoryPlaces(null, null).editedFile;
  await savedAndBack();
  store.update(last, () => "USER.md");
  await write("A one two");
  run(host.sent[0]!);
  await answer(host.sent[0]!);
  expect(store.get(last)).toBe("USER.md");
  await save();
  run(host.sent[1]!);
  await answer(host.sent[1]!);
  expect(store.get(last)).toBeUndefined();
});

it("does not send a noted text that was saved already", async () => {
  await savedAndBack();
  await save();
  run(host.sent[0]!);
  await answer(host.sent[0]!);
  expect(host.sent).toHaveLength(1);
  expect(edit).toMatchObject({ editing: false, saving: false });
});

it("lets the host compare another edit when the text of the save before it came from another device", async () => {
  await savedAndBack();
  await cancel();
  await openEditor();
  await write("A two");
  await save();
  // Another device saved the very words of the cancelled edit.
  host.text = "A one";
  run(host.sent[0]!);
  await answer(host.sent[0]!);
  run(host.sent[1]!);
  await answer(host.sent[1]!);
  expect(host.text).toBe("A one");
  expect(edit.problem.conflict?.currentContent).toBe("A one");
});

it("goes on with a line of another edit that was taken back while its text is noted", async () => {
  await savedAndBack();
  await cancel();
  await openEditor();
  await write("A two");
  await save();
  await open();
  await write("A");
  expect(edit.edit?.text).toBe("A");
});

it("drops a line taken back after the host refused its save", async () => {
  await savedAndBack();
  await answer(host.sent[0]!, FULL);
  await write("A");
  expect(edit).toMatchObject({ edit: undefined, editing: true });
});

it("lets the editor of a page that was opened while a save runs go on, and saves another machine's file beside it", async () => {
  await openEditor();
  await write("A one");
  await save();
  expect(edit.saving).toBe(true);
  await open();
  expect(edit.saving).toBe(false);
  await open("studio");
  await openEditor();
  await write("A studio");
  await save();
  expect(host.sent).toHaveLength(2);
});

it("never takes the open editor of one file for another file", async () => {
  await openEditor();
  await act(async () => root.render(
    <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><Page key={visit} node={null} path="MEMORY.md" /></HostProvider>));
  expect(edit).toMatchObject({ editing: false, baseRevision: null });
});

it("still asks when another device saved after a save whose answer was lost", async () => {
  await savedAndBack();
  run(host.sent[0]!);
  await answer(host.sent[0]!, LOST);
  host.text = "A one foreign";
  await write("A one two");
  await save();
  run(host.sent[1]!);
  await answer(host.sent[1]!);
  expect(edit.problem).toMatchObject({ waited: false, conflict: { currentContent: "A one foreign" } });
});

it("takes a conflict with the very text it sent as saved", async () => {
  await savedAndBack();
  run(host.sent[0]!);
  await answer(host.sent[0]!, LOST);
  await save();
  run(host.sent[1]!);
  await answer(host.sent[1]!);
  expect(edit).toMatchObject({ editing: false, notSaved: [] });
});

it("never replaces a file that was written again after Keep mine on a deleted one", async () => {
  await savedAndBack();
  host.text = "";
  run(host.sent[0]!);
  await answer(host.sent[0]!);
  expect(edit.problem.conflict).toEqual({ currentRevision: "", currentContent: "" });
  host.text = "From an agent";
  await keepMine();
  run(host.sent[1]!);
  await answer(host.sent[1]!);
  expect(host.text).toBe("From an agent");
  expect(edit).toMatchObject({ edit: { text: "A one" }, problem: { conflict: { currentContent: "From an agent" } } });
});

it("never replaces a newer Keep mine with an earlier one that arrives late", async () => {
  await savedAndBack();
  host.text = "";
  run(host.sent[0]!);
  await answer(host.sent[0]!);
  await keepMine();
  await answer(host.sent[1]!, LOST);
  await write("A one two");
  await keepMine();
  run(host.sent[2]!);
  await answer(host.sent[2]!);
  run(host.sent[1]!);
  expect(host.text).toBe("A one two");
  expect(edit.editing).toBe(false);
});

it("asks about a deleted file also when the text is empty", async () => {
  await openEditor();
  await write("");
  await save();
  host.text = "";
  await answer(host.sent[0]!, LOST);
  await save();
  run(host.sent[1]!);
  await answer(host.sent[1]!);
  expect(edit).toMatchObject({ editing: true, problem: { waited: false, conflict: { currentRevision: "" } } });
  // The same without a save before it whose answer was lost.
  await cancel();
  host.text = "A";
  await openEditor();
  await write("");
  await save();
  host.text = "";
  run(host.sent[2]!);
  await answer(host.sent[2]!);
  expect(edit.problem.conflict).toEqual({ currentRevision: "", currentContent: "" });
});

it("takes back what it said about unsaved text when nothing is left to save", async () => {
  // Another edit waited, and its change is taken back.
  await savedAndBack();
  await cancel();
  await openEditor();
  await write("A two");
  await save();
  await answer(host.sent[0]!, LOST);
  expect(edit).toMatchObject({ problem: { waited: true }, notSaved: ["USER.md"] });
  await write("A");
  expect(edit).toMatchObject({ editing: true, edit: undefined, problem: { waited: false }, notSaved: [] });
});

it.each(["before", "after"])("has nothing left to save when the text is typed back to an arrived save %s the answer", async (when) => {
  await savedAndBack();
  run(host.sent[0]!);
  await answer(host.sent[0]!, LOST);
  await write("A one two");
  await save();
  await open();
  if (when === "before") await write("A one");
  run(host.sent[1]!);
  await answer(host.sent[1]!);
  if (when === "after") {
    expect(edit).toMatchObject({ problem: { waited: true }, notSaved: ["USER.md"] });
    await write("A one");
  }
  expect(edit).toMatchObject({ edit: undefined, problem: { waited: false }, notSaved: [] });
  expect(host).toMatchObject({ text: "A one", sent: { length: 2 } });
});

it("still says that another device saved when the change is taken back", async () => {
  await savedAndBack();
  host.text = "A foreign";
  run(host.sent[0]!);
  await answer(host.sent[0]!);
  await write("A");
  expect(edit).toMatchObject({ editing: true, edit: undefined, problem: { conflict: { currentContent: "A foreign" } } });
});

it("says why a save failed in an editor without a change of its own", async () => {
  await openEditor();
  await save();
  await answer(host.sent[0]!, FULL);
  expect(edit).toMatchObject({ editing: true, edit: undefined, saving: false, problem: { error: "Memory is full." } });
});

it("offers no choice about a conflict any more while Keep mine is on its way", async () => {
  await savedAndBack();
  host.text = "A foreign";
  run(host.sent[0]!);
  await answer(host.sent[0]!);
  await keepMine();
  await open();
  expect(edit).toMatchObject({ edit: { text: "A one" }, problem: { conflict: null } });
  // Without an answer the choice is back, and Keep mine sends it again on the version the person saw.
  await answer(host.sent[1]!, LOST);
  await keepMine();
  expect(host.sent[2]).toMatchObject({ text: "A one", base: "rev:A foreign" });
});

/** Another device added a line, and the person chose Keep mine on it. */
const keptMine = async () => {
  await savedAndBack();
  host.text = "A foreign";
  run(host.sent[0]!);
  await answer(host.sent[0]!);
  await keepMine();
};
const CONFLICT = { currentRevision: "rev:A foreign", currentContent: "A foreign" };

it.each([["was refused", FULL], ["got no answer", LOST], ["lost its connection", CLOSED], ["raised a question", SHRINK]] as const)("has the conflict and its own version back when Keep mine %s", async (_name, outcome) => {
  await keptMine();
  // The edit is on the version of the other device only once its text replaced it.
  expect(edit).toMatchObject({ baseRevision: "rev:A", baseContent: "A" });
  await answer(host.sent[1]!, outcome);
  expect(edit).toMatchObject({ baseRevision: "rev:A", edit: { text: "A one" }, notSaved: ["USER.md"], problem: { conflict: CONFLICT, shrink: outcome === SHRINK, error: outcome.ok ? null : outcome.message } });
  await act(async () => edit.dismissShrink());
  await write("A one two");
  expect(edit.problem).toMatchObject({ conflict: CONFLICT, shrink: false });
  // Even a Done, which the page does not offer now, cannot replace the line of the other device.
  await save();
  run(host.sent[2]!);
  await answer(host.sent[2]!);
  expect(host.text).toBe("A foreign");
  await keepMine();
  run(host.sent[3]!);
  await answer(host.sent[3]!);
  expect(host.text).toBe("A one two");
  expect(edit).toMatchObject({ editing: false, notSaved: [] });
});

it("has the conflict back in an editor without a change of its own when Keep mine failed", async () => {
  await openEditor();
  await save();
  host.text = "A foreign";
  run(host.sent[0]!);
  await answer(host.sent[0]!);
  await keepMine();
  await answer(host.sent[1]!, FULL);
  expect(edit).toMatchObject({ edit: undefined, baseRevision: "rev:A", problem: { conflict: CONFLICT, error: "Memory is full." } });
});

it("does not send what was noted behind a Keep mine that failed", async () => {
  await keptMine();
  await open();
  await write("A one two");
  await save();
  await answer(host.sent[1]!, FULL);
  expect(host).toMatchObject({ text: "A foreign", sent: { length: 2 } });
  expect(edit).toMatchObject({ baseRevision: "rev:A", edit: { text: "A one two" }, problem: { conflict: CONFLICT } });
});

it("says nothing about unsaved text when the edit that waited was typed back to its start", async () => {
  const store = keptStoreOf(client), last = memoryPlaces(null, null).editedFile;
  await savedAndBack();
  await cancel();
  await openEditor();
  await write("A two");
  store.update(last, () => "USER.md");
  await save();
  await open();
  await write("A");
  host.text = "A foreign";
  run(host.sent[0]!);
  await answer(host.sent[0]!);
  expect(edit).toMatchObject({ editing: true, edit: undefined, problem: { waited: false, conflict: null }, notSaved: [] });
  expect(store.get(last)).toBeUndefined();
  expect(host.sent).toHaveLength(1);
});

it("forgets an unanswered save once a later one succeeded", async () => {
  await savedAndBack();
  await answer(host.sent[0]!, LOST);
  await write("A one two");
  await save();
  await open();
  await write("A one two three");
  run(host.sent[1]!);
  await answer(host.sent[1]!);
  expect(edit.edit?.text).toBe("A one two three");
  await write("A one two");
  expect(edit).toMatchObject({ editing: true, edit: undefined });
});

it("leaves the save of another client alone when an earlier one ends", async () => {
  // The same person's text moves to the next client while both still save this file.
  const later = createKeptStore<unknown>(), first = createKeptStore<unknown>();
  const sent: Array<{ text: string; base: string | undefined; answer: (outcome: Outcome) => void }> = [];
  const ask = (store: typeof later, saved: string) => memorySaves(store, null, "USER.md").request({
    editId: 1, text: saved, baseRevision: "rev:A", conflict: null, page: 1, saved: () => {},
    send: (base) => new Promise<Outcome>((resolve) => sent.push({ text: saved, base, answer: resolve })),
  });
  ask(later, "A one");
  ask(first, "A two");
  first.moveTo(later, joinKept, leftOfKept);
  ask(later, "A two three");
  const ok = (saved: string): Outcome => ({ ok: true, value: { status: "ok", edit: { revision: rev(saved) } as never } });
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
    const foreign: string[] = [], steps: string[] = [];
    let dones = 0, words = 0, lines = 0, unsaved: string | null = null;
    const check = () => {
      const story = steps.join(", ");
      for (const line of foreign) expect(host.text, story).toContain(line);
      expect(host.sent.length, story).toBeLessThanOrEqual(dones);
      expect(host.sent.filter((sent) => !answered.has(sent)).length, story).toBeLessThanOrEqual(1);
      if (unsaved !== null) expect([edit.edit?.text, ...landed], story).toContain(unsaved);
    };
    const answered = new Set<Sent>(), landed = new Set<string>();
    const land = (sent: Sent) => {
      run(sent);
      if (!sent.outcome?.ok || sent.outcome.value.status !== "ok") return;
      landed.add(sent.text);
      // Only a Keep mine that succeeded gives up lines of another device: those the person was shown, and no other.
      foreign.splice(0, foreign.length, ...foreign.filter((line) => !sent.shown?.includes(line)));
    };
    /** The host does not save, and says so. */
    const refuse = async (sent: Sent, outcome: Outcome) => { sent.outcome = outcome; answered.add(sent); await answer(sent); };
    // Every second walk begins with a Keep mine on its way, which steps chosen by chance hardly ever reach.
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
        // Another device deletes the file. What it writes after that makes a new one.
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
