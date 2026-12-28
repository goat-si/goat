import { expect, it } from "vitest";
import { cloudRowKey, openRowKey, placeOfRow } from "./rowPlace.ts";

it("opens each kind of row as what it is, and finds the row of what is open", () => {
  const here = { id: "s-1", machine: null };
  const there = { id: "s-1", machine: { nodeId: "n1", name: "n1" } };
  for (const ref of [here, there]) {
    const place = placeOfRow(cloudRowKey(ref));
    expect(place).toMatchObject({ mode: "threads", threadId: null, cloudSessionRef: ref });
    expect(openRowKey({ threadId: null, cloudSessionRef: ref })).toBe(cloudRowKey(ref));
  }
  expect(cloudRowKey(here)).not.toBe(cloudRowKey(there));
  expect(placeOfRow("external-job:j1")).toMatchObject({ threadId: null, externalJobId: "j1" });
  const remote = ':remote:["n1","t1"]';
  for (const key of ["t1", remote]) expect(placeOfRow(key)).toEqual({ mode: "threads", threadId: key, nativeAgent: null });
  expect(openRowKey({ threadId: null })).toBeNull();
});
