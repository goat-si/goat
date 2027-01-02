// discipline-allow: test-bloat-ratio The order of an agent's steps, the person's keys and the app's writes decides whose a change is. Only a whole sequence shows that.
import { afterEach, expect, it, vi } from "vitest";
import { type LastChange, UnsavedInput, type Unsaved } from "./unsavedInput.ts";

afterEach(() => { vi.useRealTimers(); });

it("takes what the person typed for stored only after a write of their own", async () => {
  vi.useFakeTimers();
  let now: Unsaved = "no";
  const input = new UnsavedInput((unsaved) => { now = unsaved; });
  const write = async (ok: boolean) => { input.write("doc", Promise.resolve({ ok })); await vi.advanceTimersByTimeAsync(1); return now; };
  input.input(false);
  expect(now).toBe("maybe");
  input.input(true);
  input.callStarts();
  expect(await write(true), "a write for the agent's call").toBe("yes");
  input.callEnds();
  expect(await write(true), "right after the call").toBe("yes");
  await vi.advanceTimersByTimeAsync(5_000);
  expect(await write(false)).toBe("yes");
  expect(await write(true)).toBe("no");
});

it("takes what an agent does in the page itself for a call, until the person comes in between", async () => {
  vi.useFakeTimers();
  let at = 0, last: LastChange = "stored", unsaved: Unsaved = "no";
  const input = new UnsavedInput((is) => { unsaved = is; }, (until, change) => { at = until; last = change; });
  input.stepStarts();
  expect([at, last]).toEqual([Infinity, "open"]);
  input.input(true);
  input.stepEnds();
  // A busy page tells what the agent typed long after the word that it is done, and a script that sets a value tells nothing.
  await vi.advanceTimersByTimeAsync(2_000);
  input.input(true);
  expect([at - Date.now(), last, unsaved], "a change to wait for, and no words of the person").toEqual([2_500, "open", "no"]);
  input.personActs();
  input.input(true);
  expect(unsaved, "the person typed").toBe("yes");
  await vi.advanceTimersByTimeAsync(5_000);
  input.write("doc", Promise.resolve({ ok: true }));
  await vi.advanceTimersByTimeAsync(1_000);
  expect([last, unsaved]).toEqual(["stored", "no"]);
  input.stepStarts();
  input.personActs();
  input.input(true);
  expect(unsaved, "in the middle of a step").toBe("yes");
  input.stepEnds();
  input.stepStarts();
  input.stepEnds();
  expect([at - Date.now(), last], "and every step is over").toEqual([2_500, "open"]);
  await vi.advanceTimersByTimeAsync(1_000);
  input.personActs();
  input.input(true);
  await vi.advanceTimersByTimeAsync(900);
  input.write("doc", Promise.resolve({ ok: true }));
  await vi.advanceTimersByTimeAsync(0);
  expect(unsaved, "the words of the person are stored, soon after the agent's step").toBe("no");
});

it("says until when the last change may still have to be stored", async () => {
  vi.useFakeTimers();
  let at = 0, last: LastChange = "stored", unsaved: Unsaved = "no";
  const left = () => at - Date.now();
  const input = new UnsavedInput((is) => { unsaved = is; }, (until, change) => { at = until; last = change; });
  const wrote = async (key: string, answer: { ok: boolean; code?: string; conflictKey?: string }) => { input.write(key, Promise.resolve(answer)); await vi.advanceTimersByTimeAsync(0); };
  input.input(false);
  expect(at, "a press alone changes nothing").toBe(0);
  input.callStarts();
  expect(left()).toBe(Infinity);
  input.callEnds();
  expect(left()).toBe(2_500);
  await vi.advanceTimersByTimeAsync(2_400);
  await wrote("other", { ok: false });
  expect([last, unsaved], "a change of the agent, and no words of the person").toEqual(["refused", "maybe"]);
  await wrote("other", { ok: true });
  const write = Promise.withResolvers<{ ok: boolean }>();
  input.write("doc", write.promise);
  expect(left()).toBe(Infinity);
  write.resolve({ ok: true });
  await vi.advanceTimersByTimeAsync(0);
  expect([left(), last], "another write may follow").toEqual([500, "stored"]);
  input.input(true);
  expect([left(), last]).toEqual([2_500, "open"]);
  await wrote("doc", { ok: false });
  expect([left(), last], "a longer wait does not store it").toEqual([2_500, "refused"]);
  await wrote("doc", { ok: false, code: "conflict", conflictKey: "conflict/doc/1" });
  expect([left(), last], "the copy is stored too").toEqual([2_500, "stored"]);
  // Lost against another page: the app merges, and has nothing to write when its change is there already.
  await vi.advanceTimersByTimeAsync(1_000);
  await wrote("doc", { ok: false, code: "conflict" });
  expect([left(), last]).toEqual([2_500, "open"]);
  // A second write of the same change that takes long, and a call that runs, are not stored by the write before.
  const second = Promise.withResolvers<{ ok: boolean }>();
  await wrote("doc", { ok: true });
  input.write("index", second.promise);
  expect(last).toBe("stored");
  await vi.advanceTimersByTimeAsync(600);
  expect(last).toBe("open");
  second.resolve({ ok: true });
  await vi.advanceTimersByTimeAsync(0);
  expect(last).toBe("stored");
  input.callStarts();
  await wrote("doc", { ok: true });
  expect(last).toBe("open");
  input.callEnds();
  // The refused words of the person stay theirs, also when an agent's write of the same key is refused later.
  await vi.advanceTimersByTimeAsync(5_000);
  input.write("doc", Promise.resolve({ ok: false }));
  input.callStarts();
  await wrote("doc", { ok: false });
  expect([last, unsaved]).toEqual(["refused", "yes"]);
});
