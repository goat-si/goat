// Seed data for isolated GOAT Dev hosts (scripts/mobile-paired-e2e.ts): the threads, GOAT Bot conversation and live
// turn a paired phone shows, and the Replay (dev) script that answers them. Every prompt carries the match of its
// replay turn, so the host's real start_thread path produces each turn through the scripted agent.
import * as zlib from "node:zlib";

import type { ReplayScript, ReplayStep } from "./replay-acp-agent.ts";

export const SEED_PROJECT_TITLE = "goat-mobile-demo";

export interface SeedThread {
  /** Stable key for --open-thread. */
  readonly key: string;
  readonly title: string;
  readonly prompt: string;
}

/** A PNG of a phone screen mock (dark frame, header bar, cards; the card at "done" is green), standing in for a goat_screen_run screenshot. */
export function mockScreenshotPng(width = 180, height = 360, done = 1): Buffer {
  const rows: Buffer[] = [];
  for (let y = 0; y < height; y++) {
    const row = Buffer.alloc(1 + width * 3);
    for (let x = 0; x < width; x++) {
      let rgb: [number, number, number] = [11, 11, 12];
      const inset = x >= 10 && x < width - 10;
      if (inset && y >= 14 && y < 40) rgb = [38, 38, 42]; // header
      for (const top of [56, 120, 184, 248]) {
        if (inset && y >= top && y < top + 52) rgb = top === 56 + 64 * done ? [24, 70, 52] : [28, 28, 31]; // cards, one "done"
      }
      if (x >= width - 46 && x < width - 14 && y >= 20 && y < 34) rgb = [230, 230, 230]; // chip
      row.set(rgb, 1 + x * 3);
    }
    rows.push(row);
  }
  const chunk = (type: string, data: Buffer) => {
    const head = Buffer.alloc(8);
    head.writeUInt32BE(data.length, 0);
    head.write(type, 4, "ascii");
    const crc = Buffer.alloc(4);
    crc.writeUInt32BE(zlib.crc32(Buffer.concat([head.subarray(4), data])) >>> 0, 0);
    return Buffer.concat([head, data, crc]);
  };
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr.set([8, 2, 0, 0, 0], 8); // 8-bit RGB
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk("IHDR", ihdr),
    chunk("IDAT", zlib.deflateSync(Buffer.concat(rows))),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

/** Images the harness writes into the seeded project; the "gallery" thread shows them, so a phone can page its full-screen viewer. */
export const SEED_GALLERY: ReadonlyArray<{ readonly path: string; readonly alt: string }> = [
  { path: "shots/pairing-1.png", alt: "Pairing step 1" },
  { path: "shots/pairing-2.png", alt: "Pairing step 2" },
  { path: "shots/pairing-3.png", alt: "Pairing step 3" },
  { path: "shots/pairing-4.png", alt: "Pairing step 4" },
];

export const SEED_THREADS: ReadonlyArray<SeedThread> = [
  {
    key: "fix",
    title: "Fix flaky pairing retry",
    prompt:
      "[seed:fix] The phone pairing retry test fails about 1 in 20 runs on the Mac mini. Find the race, fix it and run the test 50 times under load.",
  },
  {
    key: "simulator",
    title: "Check Settings on GOAT Dev iPhone",
    prompt:
      "[seed:simulator] Open Settings > Machines on the GOAT Dev iPhone simulator and confirm the paired machine row shows its status chip. Take a screenshot.",
  },
  {
    key: "reports",
    title: "Collect lane reports",
    prompt: [
      "[seed:reports] Summarize what the lanes reported overnight.",
      "",
      "<remote_reports>",
      '<report thread="lane-mesh" machine="mac-studio" status="completed">Pen direct dial retries now back off 250 ms to 4 s; 50/50 runs green under load.</report>',
      '<report thread="lane-mobile" machine="macmini-ts" status="progress">Hermes build boots past splash on GOAT Dev iPhone; Android emulator pending.</report>',
      '<report thread="lane-web" machine="mbp-hub" status="needs_input">Settings > Devices copy needs an owner decision: "Phones" or "Devices".</report>',
      "</remote_reports>",
    ].join("\n"),
  },
  {
    key: "pr",
    title: "Watch PR #4875 checks",
    prompt: "[seed:pr] Watch PR #4875 until fast CI finishes and tell me what changed.",
  },
  {
    key: "visual",
    title: "Pairing report visual",
    prompt: "[seed:visual] Show this week's pairing success rate as a live visual named Report.",
  },
  { key: "board", title: "Release readiness", prompt: "[seed:board] Review release readiness." },
  {
    key: "links",
    title: "Lane results with thread links",
    prompt: "[seed:links] Summarize what each lane changed and link each lane's thread.",
  },
  {
    key: "list",
    title: "Forty release checks",
    prompt: "[seed:list] List all forty release checks as one numbered list, then say how many there are.",
  },
  {
    key: "gallery",
    title: "Pairing screens, step by step",
    prompt: "[seed:gallery] Show me the pairing screens one after another.",
  },
];

export const SEED_BOT_NAME = "GOAT Bot";
export const SEED_BOT_PROMPT = "[seed:bot] What is running right now, and what finished since this morning?";
export const SEED_BOT_FILES_PROMPT = "[seed:files] Send me the finished documents.";
export const SEED_BOT_ARTIFACT_PROMPT = "[seed:artifact] 조사 결과를 아티팩트로 정리해 줘.";
export const SEED_ARTIFACT = {
  title: "게임 설계 블루프린트 (1~13번)",
  kind: "markdown",
  text: "# 게임 설계 블루프린트\n\n조사 결과와 단계별 로드맵입니다.\n\n1. 엔진 선택\n2. 좌표와 물리\n3. 자동 QA\n",
} as const;
export const LIVE_TURN_PROMPT = "[live] Walk through the pairing flow once more and stream your reasoning.";

const tool = (id: string, title: string, kind: string, rawInput: unknown, output: string): ReplayStep => ({
  tool: { id, title, kind, rawInput, output },
});

/** A bot turn that made an artifact. The link stands below the height a phone folds a long reply to. */
function artifactTurn(artifactId: string): ReplayScript["turns"][number] {
  const { title, kind } = SEED_ARTIFACT;
  const intro = "다섯 분야 조사(배포 사례, 실전 구조, 엔진과 모델링, 시나리오와 자동 QA, 생태계)를 통합해 **마스터 아티팩트**와 **스캐폴딩**을 완성했습니다.";
  const link = "- [" + title + "](goat-artifact://v1/" + artifactId + ")";
  const rest = Array.from({ length: 12 }, (_, i) => "- **" + (i + 1) + "단계:** 산출물과 확인 방법을 문서에 적었습니다.").join("\n");
  return {
    match: "[seed:artifact]",
    steps: [
      tool("a1", "mcp__goat__goat_call", "other", { path: "artifact.create" }, JSON.stringify({ artifact: { artifactId, title, kind, latestVersion: 1 } })),
      { text: [intro, "### 1. 통합 연구와 설계 아티팩트", "전체 답변, 통합 전략, 출처, 단계별 로드맵은 아래 아티팩트에서 바로 보실 수 있습니다. 문서에는 각 단계의 순서와 근거, 확인 방법, 남은 위험과 다음에 결정할 일까지 차례대로 들어 있습니다.", link, "### 2. 스캐폴딩", rest].join("\n\n") },
    ],
  };
}

/** The Replay (dev) script answering every seed prompt and the live turn. */
export function replayScript(screenshot: Buffer = mockScreenshotPng(), artifactId?: string, botFiles: ReadonlyArray<string> = []): ReplayScript {
  return {
    turns: [
      ...(artifactId === undefined ? [] : [artifactTurn(artifactId)]),
      {
        match: "[seed:board]",
        steps: [
          { thought: "Check CI, signed builds and release notes before the release." },
          { text: "## Release readiness\n\nCI is running; confirm the signed builds and review the release notes before Friday." },
        ],
      },
      {
        match: "[seed:fix]",
        steps: [
          { thought: "The retry test arms its 2 s deadline before the fake relay child has written its ready file, so on a loaded machine the deadline fires first. I should wait for the child to prove it started, then arm the deadline." },
          { text: "Looking at the retry path and the test harness first." },
          tool("t1", "rg -n \"arm_deadline\" crates/goat2-mesh", "search", { command: "rg -n arm_deadline crates/goat2-mesh" },
            "crates/goat2-mesh/src/pen/dial.rs:212:    let deadline = arm_deadline(RETRY_WINDOW);\ncrates/goat2-mesh/src/pen/dial_tests.rs:88:    let deadline = arm_deadline(Duration::from_secs(2));"),
          tool("t2", "Edit crates/goat2-mesh/src/pen/dial_tests.rs", "edit", { path: "crates/goat2-mesh/src/pen/dial_tests.rs" },
            "@@ -85,6 +85,9 @@\n     let child = spawn_fake_relay(&dir);\n+    // Bounded wait for the child's ready file before the deadline under test starts.\n+    wait_for_file(&dir.join(\"ready\"), Duration::from_secs(10)).await?;\n     let deadline = arm_deadline(Duration::from_secs(2));"),
          tool("t3", "cargo test -p goat2-mesh dial_retry (50x, RUST_TEST_THREADS=4)", "execute", { command: "for i in $(seq 50); do cargo test -q -p goat2-mesh dial_retry; done" },
            "test pen::dial_tests::dial_retry_backs_off ... ok\n50 runs, 0 failures (load 9.8 on 10 cores)"),
          { text: "Fixed. The test now waits up to 10 s for the fake relay's ready file before it arms the 2 s deadline it measures, so a slow start no longer counts as a missed retry.\n\n- **Root cause:** deadline armed before the child proved it started\n- **Proof:** 50/50 runs green under CPU load\n- **Changed:** `crates/goat2-mesh/src/pen/dial_tests.rs` (+3 lines)" },
        ],
      },
      {
        match: "[seed:simulator]",
        steps: [
          { thought: "Open the Machines page through Phone Use, observe, then capture the screen." },
          tool("s1", "goat_screen_run: phone.open(\"GOAT Dev iPhone\") > Settings > Machines", "other", { code: "const phone = await screen.phone('GOAT Dev iPhone'); await phone.tap('Settings'); await phone.tap('Machines');" },
            "observed 14 elements; row \"goat-mobile-demo host\" status chip \"Online\""),
          { tool: { id: "s2", title: "goat_screen_run: phone.screenshot()", kind: "other", rawInput: { code: "return phone.screenshot()" }, output: "screenshot 1179x2556", image: { mimeType: "image/png", data: screenshot.toString("base64") } } },
          { text: "The machine row shows the **Online** chip, the last-seen time and the Pen route. Screenshot attached above." },
        ],
      },
      {
        match: "[seed:reports]",
        steps: [
          { thought: "Three reports: one completed, one in progress, one waiting on the owner. Lead with the one that needs a decision." },
          { text: "**Needs you:** lane-web asks whether Settings › Devices should say \"Phones\" or \"Devices\".\n\n**Done:** lane-mesh landed Pen direct dial backoff (250 ms → 4 s), 50/50 runs green.\n\n**In progress:** lane-mobile boots the Hermes build past splash on GOAT Dev iPhone; the Android emulator run is next." },
        ],
      },
      {
        match: "[seed:pr]",
        steps: [
          tool("p1", "pull_request.watch #4875", "fetch", { url: "https://github.com/goat-si/goat/pull/4875" }, "watching goat-si/goat#4875 head 3f9c2e1"),
          { text: "PR watch updates for #4875:\n\n1. Repo Hygiene ✅\n2. Fast TypeScript checks ✅ (typecheck, ratchets)\n3. Fast Rust check ✅ (goat2-mesh, goat2-host-device)\n4. PR Fast Gate ✅\n\nAll fast checks are green on head `3f9c2e1`. The change adds a bounded ready wait to the Pen dial test and a Replay (dev) provider for mobile E2E." },
        ],
      },
      {
        match: "[seed:visual]",
        steps: [
          // A bare title= in the fence info string (GOAT 1's grammar): the visual's header reads "Report" on web and phone.
          { text: "Pairing succeeded on 49 of 50 tries this week.\n\n```live-html title=Report\n<div style=\"font:600 15px system-ui;padding:12px\">Pairing success <b>98%</b> (49 of 50)</div>\n```\n" },
        ],
      },
      {
        // Thread links inside parentheses, short and long, Korean and English (IMG_3446). The launch gives the turn a
        // thread card, so the RN list draws this thread and its links as pills, as for a coordinator turn.
        match: "[seed:links]",
        steps: [
          tool("k1", "mcp__goat__goat_thread_launch", "other",
            { title: "Fix mobile first-screen bot load timeout, premature failure flash and missing retry", prompt: "Fix the first-screen bot load." },
            JSON.stringify({ threadId: "thr_seed_first_screen", title: "Fix mobile first-screen bot load timeout, premature failure flash and missing retry" })),
          {
            text: [
              "## Lane results",
              "",
              "- 모바일",
              "  - 모바일 첫 화면 봇 로딩 끊김·실패 깜빡임 ([Fix mobile first-screen bot load timeout, premature failure flash and missing retry](goat-thread://v1/thr_seed_first_screen)): 호스트 타임아웃은 그대로 두고 다시 시도 버튼을 살렸습니다.",
              "  - Settings rows ([Settings copy](goat-thread://v1/thr_seed_settings_copy)): the short title stays inline with its parentheses.",
              "- Pen direct dial backoff ([Pen direct dial retries back off from 250 ms to 4 s under load on every machine](goat-thread://v1/thr_seed_pen_backoff)), 50/50 runs green.",
            ].join("\n"),
          },
        ],
      },
      {
        // One numbered list whose markers grow to two digits, with a paragraph after it: the feed must show 1 to 40.
        match: "[seed:list]",
        steps: [
          { text: Array.from({ length: 40 }, (_, index) => `${index + 1}. Release check ${index + 1}`).join("\n") + "\n\nThat is all 40 checks." },
        ],
      },
      {
        match: "[seed:gallery]",
        steps: [{ text: "The four pairing screens in order:\n\n" + SEED_GALLERY.map((image) => "![" + image.alt + "](" + image.path + ")").join("\n\n") }],
      },
      {
        match: "[seed:files]",
        steps: [{ deliver: botFiles }, { text: "The documents are ready. Tap a file to open it." }],
      },
      {
        match: "[seed:bot]",
        steps: [
          { thought: "List running work first, then what finished, with the thread each lives in." },
          { text: "**Running (2)**\n- *Check Settings on GOAT Dev iPhone* — simulator pass, screenshot taken\n- *Watch PR #4875 checks* — waiting for fast CI\n\n**Finished today (3)**\n- *Fix flaky pairing retry* — 50/50 green under load\n- *Collect lane reports* — one decision waiting for you\n- Nightly build `20261209.2` installed on this Mac" },
          // A native GenUI card in the bot chat (W2-B09 evidence): buttons send, set state or fill the composer.
          { text: "\n\n```genui\n" + "{\"version\":1,\"cardId\":\"seed-release-check\",\"title\":\"Release check\",\"subtitle\":\"Nightly 20261209.2\",\"initialState\":{\"env\":\"staging\"},\"intents\":{\"ship\":{\"kind\":\"send_prompt\",\"promptTemplate\":\"Ship the nightly to {{env}} and report back.\"},\"prod\":{\"kind\":\"set_state\",\"stateKey\":\"env\",\"value\":\"production\"},\"tests\":{\"kind\":\"run_command_proposal\",\"commandTemplate\":\"pnpm --filter @goat/mobile test\",\"rationale\":\"Re-run mobile tests first\"}},\"bindings\":[{\"kind\":\"text_template\",\"nodeId\":\"target\",\"template\":\"Target: {{env}}\"}],\"root\":{\"type\":\"stack\",\"id\":\"root\",\"direction\":\"vertical\",\"gap\":\"default\",\"children\":[{\"type\":\"text\",\"id\":\"target\",\"text\":\"Target\",\"style\":\"body\",\"tone\":\"neutral\"},{\"type\":\"grid\",\"id\":\"stats\",\"columns\":2,\"gap\":\"compact\",\"children\":[{\"type\":\"metric\",\"id\":\"runs\",\"label\":\"Pairing\",\"value\":\"49/50\"},{\"type\":\"metric\",\"id\":\"ci\",\"label\":\"Fast CI\",\"value\":\"green\"}]},{\"type\":\"progress\",\"id\":\"ready\",\"value\":80,\"max\":100,\"label\":\"Readiness\"},{\"type\":\"stack\",\"id\":\"actions\",\"direction\":\"horizontal\",\"gap\":\"compact\",\"children\":[{\"type\":\"button\",\"id\":\"ship\",\"label\":\"Ship it\",\"intentId\":\"ship\",\"variant\":\"primary\"},{\"type\":\"button\",\"id\":\"prod\",\"label\":\"Use production\",\"intentId\":\"prod\",\"variant\":\"secondary\"},{\"type\":\"button\",\"id\":\"tests\",\"label\":\"Run tests\",\"intentId\":\"tests\",\"variant\":\"ghost\"}]}]}}" + "\n```\n" },
        ],
      },
      {
        match: "[live]",
        slow: true,
        steps: [
          { thought: "Pairing: the phone dials the Pen invite, the host shows a six-digit code, the person accepts, then the phone router sends its first frame with this machine's id and name." },
          tool("l1", "Read crates/goat2-host-ws/src/phone_pairing.rs", "read", { path: "crates/goat2-host-ws/src/phone_pairing.rs" }, "POST /api/pen/pair -> 202; GET /api/pen/pair/result held 25 s -> 200 {deviceId, environmentId, label}"),
          { text: "The phone posts its name and platform, the host raises the pairing with the six-digit code, and once you accept, the held result answers with this machine's id. From then on the phone talks to the host over the same Pen session." },
        ],
      },
      { steps: [{ text: "Replay (dev) answered this prompt with its default turn." }] },
    ],
  };
}
