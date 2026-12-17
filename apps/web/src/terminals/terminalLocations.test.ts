import type { ThreadCard } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import { folderName, groupLocations, terminalLocations } from "./terminalLocations.ts";

const card = (over: Partial<ThreadCard>): ThreadCard => ({ archivedAt: null, botId: null, updatedAt: "2026-12-14T00:00:00Z", engine: {}, ...over } as ThreadCard);
const machineOf = (key: string) => (key.startsWith("n2:") ? { id: "n2", name: "Studio" } : { id: "local", name: "This machine" });

describe("terminal locations", () => {
  it("keeps one location per machine and folder, owned by the newest thread, newest first", () => {
    const locations = terminalLocations({
      "t-old": card({ effectiveCwd: "/repo/web", updatedAt: "2026-12-10T00:00:00Z" }),
      "t-new": card({ effectiveCwd: "/repo/web", updatedAt: "2026-12-13T00:00:00Z" }),
      "n2:t-api": card({ effectiveCwd: "/repo/web", updatedAt: "2026-12-12T00:00:00Z" }),
      "t-none": card({}),
    }, machineOf);
    expect(locations.map((l) => [l.machineId, l.cwd, l.ownerKey])).toEqual([
      ["local", "/repo/web", "t-new"],
      ["n2", "/repo/web", "n2:t-api"],
    ]);
  });

  it("skips archived threads, bot conversations and side chats", () => {
    const locations = terminalLocations({
      a: card({ effectiveCwd: "/a", archivedAt: "2026-12-01" }),
      b: card({ effectiveCwd: "/b", botId: "main" }),
      c: card({ effectiveCwd: "/c", sideChatOf: "a" }),
      d: card({ effectiveCwd: "/d" }),
    }, machineOf);
    expect(locations.map((l) => l.cwd)).toEqual(["/d"]);
  });

  it("skips a worktree the drawer could not open in yet (preparing, failed, or legacy without a host folder)", () => {
    const worktree = (preparation: string | null, effectiveCwd?: string) => card({
      workspace: { mode: "worktree", root: "/repo", worktreePath: "/wt/" + String(preparation), branch: "b", baseRef: "main", managed: true, preparation },
      ...(effectiveCwd ? { effectiveCwd } : {}),
    } as Partial<ThreadCard>);
    const locations = terminalLocations({
      preparing: worktree("preparing", "/wt/preparing"),
      failed: worktree("failed", "/wt/failed"),
      legacy: worktree(null),
      ready: worktree(null, "/wt/ready"),
    }, machineOf);
    expect(locations.map((l) => l.cwd)).toEqual(["/wt/ready"]);
  });

  it("groups this machine first and searches folder and machine names", () => {
    const locations = terminalLocations({
      "n2:x": card({ effectiveCwd: "/srv/api" }),
      y: card({ effectiveCwd: "/Users/me/web" }),
    }, machineOf);
    expect(groupLocations(locations, "").map((g) => g.machineName)).toEqual(["This machine", "Studio"]);
    expect(groupLocations(locations, "", { machineId: "n2", machineName: "Studio" })[0]?.machineId).toBe("n2");
    expect(groupLocations(locations, "", { machineId: "n3", machineName: "Mini" })[0]).toEqual({ machineId: "n3", machineName: "Mini", locations: [] });
    expect(groupLocations(locations, "studio api").flatMap((g) => g.locations.map((l) => l.cwd))).toEqual(["/srv/api"]);
    expect(folderName("/Users/me/web/")).toBe("web");
    expect(folderName("C:\\work\\goat")).toBe("goat");
  });
});
