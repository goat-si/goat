import { lazy, StrictMode, Suspense } from "react";
import { createRoot } from "react-dom/client";
import "./app.css";
// v1 CSS scoped to [data-v1] (postcss.config.js); loaded with the app so the bot-home baselines prove it leaks nothing.
import "./index.css";
import "./lift-entry.css";
import "./popup/popupPolish.css";
import { initializeAppearance, preloadDeferredSurfaces, V1I18n, V1TooltipProvider } from "./surfaces.ts";
import { App } from "./App.tsx";
import { OlderHostBanner } from "./desktop/OlderHostBanner.tsx";
import { RootErrorBoundary } from "./components/RootErrorBoundary.tsx";
import { HostProvider, createHostFromLocation, type HostContextValue } from "./host/HostProvider.tsx";
import { guardDomAgainstPageTranslation } from "./lib/pageTranslationGuard.ts";
import { installMotionController } from "./motion/index.ts";
import { installOverlayScrollbars } from "./shell/overlayScrollbars.ts";
import { UiStore, type UiState } from "./ui-state/uiState.ts";

guardDomAgainstPageTranslation();
initializeAppearance();
installMotionController();
installOverlayScrollbars();

function rootElement(): HTMLElement {
  const element = document.getElementById("root");
  if (element === null) throw new Error("GOAT: index.html has no #root element to mount into.");
  return element;
}

const rootEl = rootElement();
const scene = new URLSearchParams(location.search).get("fake");
// P15: a desktop thread popout window (/popout/thread/<id>) draws one thread; its page is its own chunk.
const ThreadPopoutRoute = lazy(() => import("./popout/ThreadPopoutRoute.tsx").then((m) => ({ default: m.ThreadPopoutRoute })));

function mount(host: HostContextValue, sceneState: Partial<UiState>) {
  if (location.pathname.startsWith("/popout/thread/")) {
    createRoot(rootEl).render(<StrictMode><RootErrorBoundary><HostProvider value={host}><Suspense fallback={null}><ThreadPopoutRoute /></Suspense></HostProvider></RootErrorBoundary></StrictMode>);
    return;
  }
  const ui = new UiStore(sceneState, scene ? null : host.client.getSnapshot().demo ? "goat2.demo.ui.v1" : "goat2.ui.v1");
  if (scene === "12P-1") host.client.sendMessage({ botId: "reviewer", threadId: "t-reviewer" }, "#7712: if the list comes back empty, keep the previous list", "followup");
  createRoot(rootEl).render(
    <StrictMode>
      <RootErrorBoundary>
        <HostProvider value={host}>
          <V1TooltipProvider delay={120} closeDelay={0} timeout={400}>
            <V1I18n><div data-host-shell><OlderHostBanner /><div data-host-app><App ui={ui} scene={scene} /></div></div></V1I18n>
          </V1TooltipProvider>
        </HostProvider>
      </RootErrorBoundary>
    </StrictMode>,
  );
  // Deferred surfaces (Settings, Fleet, Inbox, the right panel) download after the first frame, not before it.
  preloadDeferredSurfaces();
}

if (new URLSearchParams(location.search).has("v1fixture")) {
  // CSS scoping / portal fixture for e2e/v1fixture.spec.ts: its own chunk, never part of the production entry.
  void import("./surfaces.ts").then(({ loadV1Fixture }) => loadV1Fixture()).then((V1Fixture) => createRoot(rootEl).render(<V1Fixture />));
} else {
  // A real host (desktop, ?host=, hosted, or none) renders in this task; the fake host for ?fake= scenes and the
  // prototype demo is a separate chunk (host/demoHost.ts) loaded first, and so is a ?fake= scene's UI state
  // (scenes.ts, SB-05): both load in parallel.
  const host = createHostFromLocation();
  // An empty ?fake= names no scene (as before SB-05), so it needs no scene chunk.
  if (host && !scene) mount(host, {});
  else void Promise.all([
    host ?? import("./host/demoHost.ts").then(({ createDemoHost }) => createDemoHost(new URLSearchParams(location.search), scene)),
    !scene
      ? {}
      : import("./scenes.ts").then(
          ({ sceneUi }) => sceneUi(scene),
          // A real host (desktop, ?host=, hosted) ignores ?fake= for its connection: a scene chunk that did not load only
          // costs the scene's layout, never the app. The fake host has nothing real to fall back to.
          (error: unknown) => {
            if (host) return {};
            throw error;
          },
        ),
  ]).then(
    ([loaded, sceneState]) => mount(loaded, sceneState),
    // A chunk did not load, or the address asks for a demo state it cannot have (an unknown `demo=` preset): the root
    // error screen says so (and reloads once for a stale chunk).
    (error: unknown) => createRoot(rootEl).render(<RootErrorBoundary><Rethrow error={error} /></RootErrorBoundary>),
  );
}

function Rethrow({ error }: { readonly error: unknown }): never {
  throw error;
}
