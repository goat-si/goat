// One word for one thing in Korean: 기기 is a computer, 모바일 기기 a phone or simulator, 새 대화 a chat a person starts. 스레드
// stays the word for a thread that exists, and for one that a routine or a Slack channel starts.
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { expect, it } from "vitest";

const HERE = import.meta.dirname;
const FILES = [...readdirSync(join(HERE, "translations/ko")).map((name) => join("translations/ko", name)), "lifted-translations/ko.json"];
const TEXTS = FILES.flatMap((file) => Object.entries(JSON.parse(readFileSync(join(HERE, file), "utf8")) as Record<string, string>));
const STARTED_BY_OTHERS = [
  "settings.routines.botFieldHint",
  "settings.routines.botNone",
  "5ecc6d5b4a6fcdc8", // Choose which bot answers new threads in a Slack channel.
  "60392cc09f60047a", // Each run starts a new thread with the workspace and model below.
  "e1d918265a01d82f", // New thread each run
];

it("reads both Korean word files", () => expect(TEXTS.length).toBeGreaterThan(10_000));

it("names a computer and a phone with one word each", () => {
  expect(TEXTS.filter(([, text]) => /머신|디바이스/.test(text.replaceAll("가상 머신", "")))).toEqual([]);
});

it("names a computer 기기 around a bot and in its standby backup, and a real phone 실물 기기", () => {
  expect(TEXTS.filter(([key, text]) => /^(bot(Sidebar|Home|Pool)|settings\.machines\.standby)\./.test(key) && text.includes("컴퓨터"))).toEqual([]);
  expect(TEXTS.filter(([, text]) => /실기기|실제 기기/.test(text))).toEqual([]);
});

it("names the tabs of a bot 대화", () => {
  const tabs = TEXTS.filter(([key]) => /^(app\.botChatTabs|botChatTools)\./.test(key));
  expect(tabs.filter(([, text]) => text.includes("대화")).length).toBeGreaterThanOrEqual(15);
  expect(tabs.filter(([, text]) => text.includes("채팅"))).toEqual([]);
});

it("names a chat that a person starts 새 대화", () => {
  expect(TEXTS.filter(([, text]) => /새 (스레드|채팅)/.test(text)).map(([key]) => key).sort()).toEqual([...STARTED_BY_OTHERS].sort());
});
