// Shared vectors with the phones: crates/goat2-client-core/tests/thread_order_golden.rs runs the same file through
// order_threads.
import { describe, expect, it } from "vitest";
import vectors from "../../../../crates/goat2-client-core/tests/fixtures/thread-order.json";
import { sortSettledSidebarThreads } from "./sidebarProjects.ts";

describe("the order of settled threads and project sections, as the phones have it", () => {
  it.each(vectors.cases)("$name", ({ threads, lastActivity, created }) => {
    const sorted = (order: "updated_at" | "created_at") => {
      const rows = threads.map(({ id, createdAt, updatedAt }) => ({ id, createdAt: createdAt ?? "", updatedAt: updatedAt ?? "" }));
      sortSettledSidebarThreads(rows, new Map(), (thread) => thread.id, order);
      return rows.map((thread) => thread.id);
    };
    expect(sorted("updated_at")).toEqual(lastActivity);
    expect(sorted("created_at")).toEqual(created);
  });
});
