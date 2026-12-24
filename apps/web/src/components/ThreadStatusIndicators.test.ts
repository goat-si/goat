import { expect, it } from "vitest";
import { appAtomRegistry } from "../rpc/atomRegistry";
import { MAX_THREAD_CHANGE_REQUEST_SNAPSHOTS, threadChangeRequestSnapshotsAtom, type ThreadChangeRequestSnapshot } from "./ThreadStatusIndicators";

it("keeps the last written snapshots, whoever writes them", () => {
  expect(appAtomRegistry.get(threadChangeRequestSnapshotsAtom).size).toBe(0);
  const snapshots = (count: number) => new Map(Array.from({ length: count }, (_, i) => ["t" + i, { branch: "b" + i } as ThreadChangeRequestSnapshot]));
  const few = snapshots(MAX_THREAD_CHANGE_REQUEST_SNAPSHOTS);
  appAtomRegistry.set(threadChangeRequestSnapshotsAtom, few);
  expect(appAtomRegistry.get(threadChangeRequestSnapshotsAtom)).toBe(few);
  appAtomRegistry.set(threadChangeRequestSnapshotsAtom, snapshots(MAX_THREAD_CHANGE_REQUEST_SNAPSHOTS + 3));
  const kept = appAtomRegistry.get(threadChangeRequestSnapshotsAtom);
  expect(kept.size).toBe(MAX_THREAD_CHANGE_REQUEST_SNAPSHOTS);
  expect([...kept.keys()][0]).toBe("t3");
});
