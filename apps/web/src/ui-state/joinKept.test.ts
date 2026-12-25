import { expect, it } from "vitest";
import { joinKept, leftOfKept } from "./joinKept.ts";
import { keptPlace } from "./keptText.ts";

it("puts the earlier text first, and does not repeat what the other one holds", () => {
  const place = keptPlace("issue-comment", 7);
  expect(joinKept(place, "first", "second")).toBe("first\n\nsecond");
  expect(joinKept(place, "", "second")).toBe("second");
  expect(joinKept(place, "first", " ")).toBe("first");
  expect(joinKept(place, "Summary:", "Summary: it fails")).toBe("Summary: it fails");
  expect(joinKept(place, "Summary: it fails", "Summary:")).toBe("Summary: it fails");
});

it("takes two texts for one only when the longer one goes on from the shorter one", () => {
  const place = keptPlace("issue-comment", 7);
  for (const [earlier, sent] of [["ship it", "Do not ship it before Monday"], ["ok", "look"]] as const) {
    expect(joinKept(place, earlier, sent)).toBe(earlier + "\n\n" + sent);
    expect(leftOfKept(place, earlier, sent)).toBe(earlier);
    expect(joinKept(place, sent, earlier)).toBe(sent + "\n\n" + earlier);
  }
  expect(leftOfKept(place, "ship it", "ship it on Monday")).toBeUndefined();
});

it("names every memory file that was not saved, before and after a restart", () => {
  const place = keptPlace("memory-not-saved", null);
  expect(joinKept(place, ["USER.md", "MEMORY.md"], ["MEMORY.md", "a.md"])).toEqual(["USER.md", "MEMORY.md", "a.md"]);
  expect(leftOfKept(place, ["USER.md", "MEMORY.md"], ["MEMORY.md"])).toEqual(["USER.md"]);
  expect(leftOfKept(place, ["MEMORY.md"], ["MEMORY.md", "a.md"])).toBeUndefined();
});

it("keeps the version an edit began from, so a newer save is still noticed", () => {
  expect(joinKept(keptPlace("artifact", null, "a"), { text: "mine", base: 3 }, { text: "more", base: 4 })).toEqual({ text: "mine\n\nmore", base: 3 });
  const edit = (title: string, base: string) => ({ title, body: "same", labels: [base], assignees: [], base: { title: base, body: "", labels: [], assignees: [] } });
  expect(joinKept(keptPlace("issue-edit", 7), edit("Crash", "old"), edit("on start", "new"))).toEqual({ ...edit("Crash on start", "old") });
});

it("never joins a time, a choice or an id", () => {
  const step = (id: string, prompt: string) => ({ key: 1, id, botId: id, prompt, dependsOn: [], onFailure: "abort" });
  const form = (timeOfDay: string, name: string, steps: object[]) => ({ name, scheduleType: "fixed_time", timeOfDay, steps });
  expect(joinKept(keptPlace("new-team-routine"), form("07:30", "Morning", [step("a", "Read")]), form("09:00", "", [step("b", "Write"), step("c", "Send")])))
    .toEqual(form("07:30", "Morning", [step("a", "Read\n\nWrite"), step("c", "Send")]));
  expect(joinKept(keptPlace("memory-edited-file", null), "a.md", "b.md")).toBe("b.md");
});

it("leaves the repository of a new issue open when the two texts were for different ones", () => {
  const place = keptPlace("new-issue", "pulls");
  const draft = (name: string, body: string) => ({ title: "", body, repository: { title: name, cwd: "/" + name, host: "github.com", repository: "acme/" + name } });
  expect(joinKept(place, draft("open", "one"), draft("private", "two"))).toEqual({ ...draft("open", "one\n\ntwo"), repository: null });
  expect(joinKept(place, draft("private", "one"), draft("private", "two"))).toEqual(draft("private", "one\n\ntwo"));
  // Host and name in any letters are the same repository, whatever its project is called. The folder counts exactly.
  const as = (body: string, repository: object) => ({ ...draft("private", body), repository: { ...draft("private", "").repository, ...repository } });
  expect(joinKept(place, draft("private", "one"), as("two", { title: "Renamed", host: "GitHub.com", repository: "Acme/Private" }))).toEqual(draft("private", "one\n\ntwo"));
  expect(joinKept(place, draft("private", "one"), as("two", { cwd: "/Private" }))).toEqual({ ...draft("private", "one\n\ntwo"), repository: null });
  expect(joinKept(place, draft("open", ""), draft("private", "two"))).toEqual(draft("private", "two"));
  expect(joinKept(place, draft("private", "one"), draft("open", " "))).toEqual(draft("private", "one"));
});

it("joins per bot, per script and per comment", () => {
  const name = (value: string) => ({ identity: { name: { value, base: "Scout" } } });
  expect(joinKept(keptPlace("bot-settings", null), { a: name("Scout One"), b: name("B") }, { a: name("Two"), c: name("C") }))
    .toEqual({ a: name("Scout One Two"), b: name("B"), c: name("C") });
  expect(joinKept(keptPlace("pr-discussion", "k"), { composer: "one", "reply:1": "r" }, { composer: "two" })).toEqual({ composer: "one\n\ntwo", "reply:1": "r" });
  const script = (command: string, icon: string) => ({ "": { draft: { name: "Test", command, icon }, base: "{}" } });
  expect(joinKept(keptPlace("project-scripts", "p"), script("pnpm test", "play"), script("pnpm lint", "bug"))).toEqual(script("pnpm test\n\npnpm lint", "play"));
});

it("takes the later choice of an answer, as the request dock does", () => {
  expect(joinKept(keptPlace("inbox-answer", null, "t", "r"), { q: { selectedOptionValues: ["a"], customAnswer: "one" } }, { q: { selectedOptionValues: ["b"], customAnswer: "two" } }))
    .toEqual({ q: { selectedOptionValues: ["b"], customAnswer: "one\n\ntwo" } });
  expect(joinKept(keptPlace("inbox-answer", null, "t", "r"), { optionId: "yes", text: "one" }, { optionId: null, text: "" })).toEqual({ optionId: "yes", text: "one" });
});
