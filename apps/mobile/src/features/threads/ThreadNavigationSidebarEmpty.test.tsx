// @vitest-environment jsdom
import { renderToStaticMarkup } from "react-dom/server";
import { expect, it, vi } from "vite-plus/test";
import { fallbackTranslate, SafeGTContext } from "../../i18n/safeGT";
import { ThreadNavigationSidebarEmpty } from "./ThreadNavigationSidebarEmpty";

vi.mock("react-native", () => ({ Platform: { OS: "ios" }, View: "div" }));
vi.mock("../../components/ui/AppText", () => ({ AppText: "span" }));
vi.mock("../../components/ui/Button", () => ({
  Button: ({ label }: { label: string }) => <button>{label}</button>,
}));

it.each([
  ["loading", "Loading threads…"],
  ["disconnected", "No environments connected"],
  ["searching", "Searching thread messages…"],
  ["failed", "Couldn't search thread messages"],
  ["missing", "No matching threads"],
  ["project", "No threads in Studio"],
  ["empty", "No threads yet"],
])("translates the %s sidebar state", (state, expected) => {
  const view = document.createElement("div");
  view.innerHTML = renderToStaticMarkup(
    <SafeGTContext value={(source, options) => "KO:" + fallbackTranslate(source, options)}>
      <ThreadNavigationSidebarEmpty
        catalogState={{
          isLoadingConnections: state === "loading",
          hasConnections: state !== "disconnected",
          hasReadyEnvironment: state !== "disconnected",
          hasConnectingEnvironment: false,
          connectingEnvironments: [],
          connectionState: "connected",
          connectionError: null,
          networkStatus: "online",
        }}
        searchQuery={["searching", "failed", "missing"].includes(state) ? "hello" : ""}
        searchPending={state === "searching"}
        searchFailed={state === "failed"}
        projectScopeTitle={state === "project" ? "Studio" : null}
        onOpenEnvironmentSettings={vi.fn()}
      />
    </SafeGTContext>,
  );
  expect(view.querySelector("span")?.textContent).toBe("KO:" + expected);
  if (state === "disconnected") expect(view.querySelector("button")?.textContent).toBe("KO:Add environment");
});
