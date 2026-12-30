import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
import "./app.css";
import "./index.css";
import "./lift-entry.css";
import "./mux/mux.css";
import { NewThreadToolbar } from "./NewThreadToolbar";
import { __resetNewThreadDraftForTests, setGoat2HostProjects } from "./newThreadDraft";

it("shows workspace controls when a host project arrives after mount", async () => {
  localStorage.clear();
  __resetNewThreadDraftForTests();
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  try {
    await act(async () => root.render(<NewThreadToolbar />));
    expect(container.textContent).not.toContain("Local");
    await act(async () => setGoat2HostProjects([{
      id: "repo", title: "Repo", workspaceRoot: "/repo", defaultModelSelection: null,
      scripts: [{ id: "setup", name: "Setup", command: "pwd", icon: "terminal", runOnWorktreeCreate: false }],
      createdAt: "2026-11-01T00:00:00.000Z", updatedAt: "2026-11-01T00:00:00.000Z",
    }] as unknown as Parameters<typeof setGoat2HostProjects>[0]));
    expect(container.textContent).toContain("Local");
  } finally {
    await act(async () => root.unmount());
    container.remove();
    __resetNewThreadDraftForTests();
    localStorage.clear();
  }
});
