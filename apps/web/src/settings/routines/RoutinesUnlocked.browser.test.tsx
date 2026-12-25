import { act } from "react";
import { createRoot } from "react-dom/client";
import { page } from "vitest/browser";
import { expect, it } from "vitest";
import "../../app.css";
import "../../index.css";
import "../../lift-entry.css";
import "./routines.css";
import { RoutineRowCard } from "./RoutineRowCard.tsx";
import { GateScriptSection } from "./GateScriptSection.tsx";
import { TeamRoutinesPanel } from "./TeamRoutinesPanel.tsx";
import { getRoutinesCopy } from "./copy.ts";
import type { TeamRoutinesCatalogPort } from "./teamRoutinesClient.ts";
import type { RoutineBotOption, RoutineEntry } from "./types.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const BOTS: readonly RoutineBotOption[] = [
  { botId: "goat", name: "Main Bot", threadId: "thr_main" },
  { botId: "ops", name: "Ops Watch", threadId: "thr_ops" },
  { botId: "qa", name: "QA Verifier", threadId: "thr_qa" },
];

const SAMPLE_ROUTINE: RoutineEntry = {
  id: "sched_gate_demo",
  title: "CI Failure Triage",
  prompt: "Inspect failed checks on goat2 and summarize root causes for the team.",
  enabled: true,
  schedule: { type: "interval", everyMs: 900_000 },
  nextRunAt: "2026-12-18T10:15:00Z",
  lastRunAt: "2026-12-18T10:00:00Z",
  lastRunStatus: "succeeded",
  lastRunError: null,
  lastRunThreadId: "thr_run_1",
  runCount: 14,
  notificationPolicy: "important_updates",
  projectTitle: "goat",
  createdBy: "user",
  createdByThreadId: null,
  createdByThreadTitle: null,
  createdAt: "2026-12-10T09:00:00Z",
  boundThreadId: "thr_main",
  gateScript: "gh run list --branch goat2 --status failure --limit 1 --json databaseId | grep -q databaseId",
  gateTimeoutMs: 15_000,
};

const SAMPLE_ROUTINE_EMPTY_GATE: RoutineEntry = {
  ...SAMPLE_ROUTINE,
  id: "sched_plain_demo",
  title: "Morning Release Notes Digest",
  prompt: "Compile merged PR highlights since yesterday into a concise standup summary.",
  schedule: { type: "fixed_time", timeOfDay: "09:00", weekdays: [1, 2, 3, 4, 5] },
  gateScript: null,
  gateTimeoutMs: null,
};

it("renders GateScriptSection and TeamRoutinesPanel cleanly in Light and Dark themes", async () => {
  const wasDark = document.documentElement.classList.contains("dark");
  const prevScheme = document.documentElement.style.colorScheme;
  const screenshotDir = (import.meta.env.VITE_W1E_SCREENSHOT_DIR as string | undefined) ?? "";
  const copy = getRoutinesCopy("en");

  const container = document.createElement("div");
  container.setAttribute("data-v1", "");
  container.style.padding = "24px";
  container.style.width = "840px";
  container.style.minHeight = "700px";
  container.style.backgroundColor = "var(--surface-well)";
  container.style.color = "var(--fg-primary)";
  document.body.style.margin = "0";
  document.body.style.backgroundColor = "var(--surface-shell)";
  document.body.append(container);
  const root = createRoot(container);

  const catalog: TeamRoutinesCatalogPort = {
    async listTeamRoutines() {
      return {
        ok: true,
        routines: [
          {
            id: "release-readiness",
            name: "Nightly Release Readiness",
            enabled: true,
            schedule: { type: "fixed_time", timeOfDay: "22:00", weekdays: [1, 2, 3, 4, 5] },
            gateScript: "git rev-list --count origin/goat2..HEAD | grep -qv '^0$'",
            gateTimeoutMs: 15_000,
            maxParallelSteps: 2,
            sourceFile: "release-readiness.toml",
            steps: [
              {
                id: "ci_audit",
                botId: "ops",
                prompt: "Verify latest CI checks and flake trends on goat2.",
                dependsOn: [],
                onFailure: "skip_dependents",
                timeoutMs: 120_000,
              },
              {
                id: "qa_smoke",
                botId: "qa",
                prompt: "Check pending mobile & desktop release blockers.",
                dependsOn: [],
                gateScript: "test -f .release-lock || exit 0",
                onFailure: "skip_dependents",
                timeoutMs: 120_000,
              },
              {
                id: "go_no_go",
                prompt: "Synthesize {{steps.ci_audit.output}} and {{steps.qa_smoke.output}} into a Go/No-Go brief.",
                dependsOn: ["ci_audit", "qa_smoke"],
                onFailure: "abort",
              },
            ],
          },
        ],
        issues: [
          {
            file: "draft-cycle.toml",
            error: "team routine steps contain a dependency cycle",
          },
        ],
      };
    },
  };

  try {
    await page.viewport(880, 760);

    // 1. GateScriptSection inside RoutineRowCard (one expanded, one collapsed)
    await act(async () => {
      root.render(
        <div data-routines-settings="" style={{ display: "flex", flexDirection: "column", gap: 14, maxWidth: 760, margin: "0 auto" }}>
          <RoutineRowCard
            routine={SAMPLE_ROUTINE}
            locale="en"
            copy={copy}
            bots={BOTS}
            onToggleEnabled={async () => ({ ok: true })}
            onRunNow={async () => ({ ok: true })}
            onDelete={async () => ({ ok: true })}
            onChangeBot={async () => ({ ok: true })}
            preCheckSlot={
              <GateScriptSection
                mode="routine"
                routineId={SAMPLE_ROUTINE.id}
                gateScript={SAMPLE_ROUTINE.gateScript}
                gateTimeoutMs={SAMPLE_ROUTINE.gateTimeoutMs}
                onSave={async () => ({ ok: true })}
                onTest={async () => ({ ok: true, routine: { outcome: "proceed", output: "databaseId: 48986820367", durationMs: 640 } })}
              />
            }
          />
          <RoutineRowCard
            routine={SAMPLE_ROUTINE_EMPTY_GATE}
            locale="en"
            copy={copy}
            bots={BOTS}
            onToggleEnabled={async () => ({ ok: true })}
            onRunNow={async () => ({ ok: true })}
            onDelete={async () => ({ ok: true })}
            onChangeBot={async () => ({ ok: true })}
            preCheckSlot={
              <GateScriptSection
                mode="routine"
                routineId={SAMPLE_ROUTINE_EMPTY_GATE.id}
                gateScript={SAMPLE_ROUTINE_EMPTY_GATE.gateScript}
                gateTimeoutMs={SAMPLE_ROUTINE_EMPTY_GATE.gateTimeoutMs}
                onSave={async () => ({ ok: true })}
              />
            }
          />
        </div>,
      );
    });

    // Expand the first routine's Pre-check editor so both expanded and collapsed states are proven.
    const configureBtn = container.querySelector<HTMLButtonElement>(
      `[data-gate-script-section="${SAMPLE_ROUTINE.id}"] button[aria-expanded="false"]`,
    );
    expect(configureBtn).not.toBeNull();
    await act(async () => {
      configureBtn?.click();
    });
    const testBtn = Array.from(container.querySelectorAll("button")).find((button) => button.textContent === "Test");
    await act(async () => {
      testBtn?.click();
    });
    await expect.poll(() => container.querySelector("[data-gate-test='proceed']")?.textContent).toContain("databaseId");

    for (const theme of ["light", "dark"] as const) {
      document.documentElement.classList.toggle("dark", theme === "dark");
      document.documentElement.style.colorScheme = theme;
      await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
      expect(container.querySelectorAll("[data-gate-script-section]").length).toBe(2);
      if (screenshotDir) {
        await page.screenshot({ path: `${screenshotDir}/gate-script-${theme}.png` });
      }
    }

    // 2. TeamRoutinesPanel with multi-bot DAG stages + validation warning
    await act(async () => {
      root.render(
        <div data-routines-settings="" style={{ maxWidth: 760, margin: "0 auto" }}>
          <TeamRoutinesPanel
            catalog={catalog}
            routines={[
              {
                ...SAMPLE_ROUTINE,
                id: "sched_team_ref",
                title: "Nightly Release Readiness",
                prompt: "team-routine:release-readiness",
              },
            ]}
            bots={BOTS}
            locale="en"
            onCreateScheduledRoutine={async () => ({ ok: true })}
            onToggleEnabled={async () => ({ ok: true })}
            onRunNow={async () => ({ ok: true })}
            onDeleteScheduledRoutine={async () => ({ ok: true })}
          />
        </div>,
      );
    });
    await act(async () => {
      for (let i = 0; i < 6; i += 1) await Promise.resolve();
      await new Promise((r) => requestAnimationFrame(r));
    });

    for (const theme of ["light", "dark"] as const) {
      document.documentElement.classList.toggle("dark", theme === "dark");
      document.documentElement.style.colorScheme = theme;
      await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
      expect(container.querySelectorAll("[data-team-routine-card]").length).toBe(1);
      if (screenshotDir) {
        await page.screenshot({ path: `${screenshotDir}/team-routines-${theme}.png` });
      }
    }
  } finally {
    await act(async () => root.unmount());
    container.remove();
    document.documentElement.classList.toggle("dark", wasDark);
    document.documentElement.style.colorScheme = prevScheme;
  }
});
