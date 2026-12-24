import type { LiveTimelineEvent, LiveRole, LiveDeltaMode } from "../liveTranscript/types.ts";

function part(
  text: string,
  role: LiveRole = "assistant",
  mode: LiveDeltaMode | "final" = "append",
  atMs = 0,
): LiveTimelineEvent {
  return { kind: "transcript", role, text, mode, atMs };
}
function words(...tokens: string[]) {
  return tokens.map((t) => part(t));
}
const longReply = Array.from({ length: 9 }, (_, i) => "말".repeat(i === 8 ? 75 : 76) + ".").join(
  " ",
);
const fixture = (events: LiveTimelineEvent[], text: string[]) => ({ events, text });
export const liveTranscriptFixtures = {
  F1: fixture(words("안녕", "하세요", " 오늘", " 배포", " 상황", "을", " 볼게요", "."), [
    "안녕하세요 오늘 배포 상황을 볼게요.",
  ]),
  F2: fixture(
    [
      ...["오늘", "오늘 배포", "오늘 배포 전에 테스트"].map((t) => part(t, "user", "replace")),
      part("오늘 배포 전에 테스트 돌려줘", "user", "final"),
    ],
    ["오늘 배포 전에 테스트 돌려줘"],
  ),
  F3: fixture(
    [
      { kind: "speech_start", role: "user", atMs: 0 },
      part("네"),
      part("PR", "user"),
      part(","),
      part(" 열어줘", "user"),
      part(" 열게요."),
      part("PR 열어줘", "user", "final"),
    ],
    ["PR 열어줘", "네, 열게요."],
  ),
  F4: fixture(
    [part("확인"), part("상태 알려줘", "user", "final"), part("할게요.")],
    ["상태 알려줘", "확인할게요."],
  ),
  F5: fixture(words("Rename", " the", " helper", " and", " update", " its", " tests", "."), [
    "Rename the helper and update its tests.",
  ]),
  F6: fixture(
    ["Rename the", "Rename the helper"].map<LiveTimelineEvent>((text) => ({
      kind: "transcript",
      role: "assistant",
      text,
      mode: "legacy_unknown",
      atMs: 0,
    })),
    ["Rename the helper"],
  ),
  F7: fixture(
    [part("지금 세 개의 스레드가 실행 중이고 첫"), { kind: "barge_in", atMs: 1 }],
    ["지금 세 개의 스레드가 실행 중이고"],
  ),
  F8: fixture(
    [part("지금 세 개의 스레드가 실행 중이고"), { kind: "barge_in", atMs: 1, heardChars: 9 }],
    ["지금 세 개의"],
  ),
  F9: fixture(
    (["audio", "text"] as const).map((sourceKind) => ({
      kind: "transcript",
      role: "assistant",
      text: "Hello.",
      mode: "append",
      sourceKind,
      atMs: 0,
    })),
    ["Hello."],
  ),
  F10: fixture(
    [part("GOAT", "user", "final"), part("에서 PR 확인해줘", "user", "final", 1200)],
    ["GOAT에서 PR 확인해줘"],
  ),
  F11: fixture([part(longReply)], [longReply]),
  F12: fixture(
    [part("네 , 맞아요 .다음은 v2.1 이고 index.ts 를 볼게요")],
    ["네, 맞아요. 다음은 v2.1 이고 index.ts 를 볼게요"],
  ),
  F13: fixture([part("오늘", "user"), { kind: "tick", nowMs: 8000 }], ["오늘"]),
  F14: fixture(
    Array.from({ length: 205 }, (_, i) => part(i + ".", "user", "final", i)),
    Array.from({ length: 200 }, (_, i) => i + 5 + "."),
  ),
  F15: fixture(
    [part(" 배"), part("포", "assistant", "append", 60), { kind: "tick", nowMs: 180 }],
    ["배포"],
  ),
};
