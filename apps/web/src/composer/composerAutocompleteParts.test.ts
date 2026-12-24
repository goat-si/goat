// The parts behind the menus' speed: prepared text, kept rows and the menu's view of the cards.
import { afterEach, expect, it, vi } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { createRowKeeper } from "./keepEqualRows.ts";
import { foldSearchText } from "./mentionText.ts";
import { rankMentions, rankTopMentions, type RankingCandidate } from "./mentionRanking.ts";
import { createMenuCardsSource, MENU_CARDS_INTERVAL_MS } from "./menuCards.ts";

afterEach(() => vi.useRealTimers());

const fullFold = (value: string) => value.normalize("NFKD").replace(/[\u0300-\u036f]/g, "").normalize("NFC").toLowerCase();

it("folds every character, alone and between neighbours, as full normalization does", () => {
  const wrong: string[] = [];
  for (let code = 0; code <= 0xffff; code += 1) {
    const char = String.fromCharCode(code);
    for (const text of [char, "A" + char + "가"]) if (foldSearchText(text) !== fullFold(text)) wrong.push(code.toString(16));
  }
  expect(wrong).toEqual([]);
});

const thread = (id: string, primary: string): RankingCandidate => ({ id, kind: "thread", primary });
const found = (primary: string, query: string) => rankMentions([thread("t", primary)], query, { now: 0 })[0]?.matchTier ?? null;

it("finds what only an unfolded or separately folded word matches", () => {
  expect(found("크크 테스트", "ㅋㅋ")).toBe("choseong");
  expect(found("한글 제목".normalize("NFD"), "제목")).toBe("word-prefix");
  expect(found("open ﬁle", "file")).toBe("word-prefix");
  expect(found("my Café", "cafe")).toBe("word-prefix");
  // A final sigma folds to another letter than the same word on its own.
  expect(found("Α.Σ", "σ")).toBe("word-prefix");
});

it("takes the same first rows as the full ranking", () => {
  const candidates = Array.from({ length: 400 }, (_, i) => thread("t" + ((i * 7919) % 400), ["fix lag", "a fix", "prefix", "f i x", "fox in box"][i % 5] + (i % 3 ? "" : " now")));
  for (const query of ["fix", "f", "", "fix now", "zzz"]) {
    const all = rankMentions(candidates, query, { now: 0 }).map((mention) => mention.candidate.id);
    for (const limit of [1, 3, 20, 1000]) expect(rankTopMentions(candidates, query, limit, { now: 0 }).map((mention) => mention.candidate.id)).toEqual(all.slice(0, limit));
  }
});

it("keeps equal rows and the array itself, and replaces a row whose value changed", () => {
  const target = { cwd: "/repo" };
  const keep = createRowKeeper<{ readonly id: string; readonly label: string; readonly sources: ReadonlyArray<string>; readonly target: object }>();
  const row = (id: string, label = id, to: object = target) => ({ id, label, sources: ["codex"], target: to });
  const first = keep([row("a"), row("b")]);
  expect(keep([row("a"), row("b")])).toBe(first);
  const second = keep([row("a"), row("b", "B")]);
  expect(second).not.toBe(first);
  expect(second[0]).toBe(first[0]);
  expect(second[1]?.label).toBe("B");
  // A new search target is a new row even when it reads the same: accepting a file checks the target it came from.
  expect(keep([row("a", "a", { cwd: "/repo" }), row("b", "B")])[0]).not.toBe(first[0]);
  expect(keep([row("b", "B")])).toHaveLength(1);

  const keepOptional = createRowKeeper<{ readonly id: string; readonly host?: string | undefined; readonly note?: string }>();
  keepOptional([{ id: "a", host: undefined }]);
  expect(keepOptional([{ id: "a", note: "new" }])[0]?.note).toBe("new");
});

it("shows an open menu the cards at once, then once per interval, and nothing after it closes", () => {
  vi.useFakeTimers();
  const map = (title: string) => ({ t: { id: "t", title } as unknown as ThreadCard });
  let cards = map("one");
  let publish = () => {};
  const stop = vi.fn();
  const source = createMenuCardsSource((listener) => { publish = listener; return stop; }, () => cards);
  expect(source.getSnapshot()).toBe(cards);
  const listener = vi.fn();
  const close = source.subscribe(listener);
  const opened = cards;
  for (const title of ["two", "three", "four"]) { cards = map(title); publish(); }
  expect(source.getSnapshot()).toBe(opened);
  vi.advanceTimersByTime(MENU_CARDS_INTERVAL_MS);
  expect(listener).toHaveBeenCalledTimes(1);
  expect(source.getSnapshot()).toBe(cards);
  publish();
  vi.advanceTimersByTime(MENU_CARDS_INTERVAL_MS);
  expect(listener).toHaveBeenCalledTimes(1);
  cards = map("five");
  publish();
  close();
  vi.advanceTimersByTime(MENU_CARDS_INTERVAL_MS);
  expect(listener).toHaveBeenCalledTimes(1);
  expect(stop).toHaveBeenCalledTimes(1);
  expect(source.getSnapshot()).toBe(cards);
});
