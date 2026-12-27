import { installDesktopExternalAnchorLinks } from "./desktop/externalAnchorLinks.ts";
import { installUpdateDraftGuard } from "./desktop/updateDraftGuard.ts";
import { lazy, StrictMode, Suspense, useState } from "react";
import { createRoot } from "react-dom/client";
import "./app.css";
// v1 CSS scoped to [data-v1] (postcss.config.js); loaded with the app so the bot-home baselines prove it leaks nothing.
import "./index.css";
import "./lift-entry.css";
import "./popup/popupPolish.css";
import { initializeAppearance, preloadDeferredSurfaces, V1I18n, V1TooltipProvider } from "./surfaces.shell.ts";
import { App } from "./App.tsx";
import { BootDisconnected } from "./app/workspaceParts.tsx";
import { BootScreen } from "./shell/BootScreen.tsx";
import { preloadHostedViews } from "./app/hostedGate.tsx";
import { preloadWorkspaceRoute, preloadWorkspaceRoutes } from "./app/workspaceRoutes.tsx";
import { preloadStartContent } from "./app/startContent.ts";
import { DeferredLoadFailedNotice } from "./DeferredLoadFailed.tsx";
import { getHostedAuthSnapshot } from "./hosted/hostedAuth.ts";
import { preloadStartTerminals } from "./terminal/deferredThreadTerminals.tsx";
import { OlderHostBanner } from "./desktop/OlderHostBanner.tsx";
import { OwnerPendingNotice } from "./host/OwnerPending.tsx";
import { RootErrorBoundary } from "./components/RootErrorBoundary.tsx";
import { HostProvider, createHostFromLocation, loadHostFromLocation, useClient, type HostContextValue } from "./host/HostProvider.tsx";
import { isHostedBrowserOrigin } from "./hosted/hostedRuntime.ts";
import { preloadStartLanguage } from "./i18n/startLanguage.ts";
import { isElectronRenderer } from "./electronEnv.ts";
import { trackKeyboardLayout } from "./keyboardLayout.ts";
import { guardDomAgainstPageTranslation } from "./lib/pageTranslationGuard.ts";
import {
  syncDocumentElectronPlatformClasses,
  syncDocumentWindowControlsOverlayClass,
} from "./lib/windowControlsOverlay.ts";
import { installMotionController } from "./motion/index.ts";
import { scheduleMarkdownPrewarm } from "./markdownPrewarm.ts";
import { installOverlayScrollbars } from "./shell/overlayScrollbars.ts";
import type { UiStore, UiState } from "./ui-state/uiState.ts";
import { sessionUiStore } from "./ui-state/sessionUiStore.ts";

guardDomAgainstPageTranslation();
if (isElectronRenderer()) {
  syncDocumentElectronPlatformClasses(window.goat2Desktop?.platform ?? navigator.platform);
}
syncDocumentWindowControlsOverlayClass();
initializeAppearance();
installMotionController();
installOverlayScrollbars();

function rootElement(): HTMLElement {
  const element = document.getElementById("root");
  if (element === null) throw new Error("GOAT: index.html has no #root element to mount into.");
  return element;
}

const removeUpdateDraftGuard = installUpdateDraftGuard();
const removeExternalAnchorLinks = installDesktopExternalAnchorLinks();
const stopTrackingKeyboardLayout = trackKeyboardLayout();
if (import.meta.hot) {
  import.meta.hot.dispose(() => {
    removeUpdateDraftGuard();
    removeExternalAnchorLinks();
    stopTrackingKeyboardLayout();
  });
}

const rootEl = rootElement();
const scene = new URLSearchParams(location.search).get("fake");
// P15: a desktop thread popout window (/popout/thread/<id>) draws one thread; its page is its own chunk.
const ThreadPopoutRoute = lazy(() => import("./popout/ThreadPopoutRoute.tsx").then((m) => ({ default: m.ThreadPopoutRoute })));
/** How long the first render waits for its language and start route chunks before it renders with what it has. */
const FIRST_FRAME_WAIT_MS = 3_000;

/** Runs `render` in this task when there is nothing to wait for, else once `loads` settled or FIRST_FRAME_WAIT_MS passed. */
function afterLoads(loads: ReadonlyArray<Promise<unknown> | null>, render: () => void): void {
  const pending = loads.filter((load) => load !== null).map((load) => load.catch(() => undefined));
  if (pending.length === 0) render();
  else void Promise.race([Promise.all(pending), new Promise((resolve) => setTimeout(resolve, FIRST_FRAME_WAIT_MS))]).then(render);
}

const sessionUi = (client: HostContextValue["client"], initial: Partial<UiState>) => sessionUiStore(client, initial, scene);

// HostProvider remounts this subtree only on an owner change, never on socket loss.
function SessionApp({ initial, ui }: { initial: HostContextValue["client"]; ui: UiStore }) {
  const client = useClient();
  const [store] = useState(() => client === initial ? ui : sessionUi(client, {}));
  return <App ui={store} scene={scene} />;
}

function mount(host: HostContextValue, sceneState: Partial<UiState>) {
  // The language comes first everywhere, so no frame shows English that then changes (i18n/startLanguage.ts).
  const language = preloadStartLanguage();
  if (location.pathname.startsWith("/popout/thread/")) {
    const hostedPopout = isHostedBrowserOrigin() && !host.desktop;
    if (hostedPopout) {
      void preloadHostedViews().catch(() => undefined);
    }
    afterLoads([language], () => createRoot(rootEl).render(<StrictMode><RootErrorBoundary><HostProvider value={host} offline={<BootDisconnected />}><Suspense fallback={<BootScreen />}><ThreadPopoutRoute /></Suspense></HostProvider></RootErrorBoundary></StrictMode>));
    requestAnimationFrame(() => scheduleMarkdownPrewarm());
    return;
  }
  const ui = sessionUi(host.client, sceneState);
  if (scene === "12P-1") host.client.sendMessage({ botId: "reviewer", threadId: "t-reviewer" }, "#7712: if the list comes back empty, keep the previous list", "followup");
  // P14-4a: the bots and threads screens are route chunks (app/workspaceRoutes.tsx), and the hosted full-screen views
  // (app/hostedGate.tsx) are chunks a hosted page needs. The start mode's chunk loads before the first render, so the
  // first commit draws the route itself; one that did not load renders anyway and the route boundary shows the error
  // with its reload, and one still loading after FIRST_FRAME_WAIT_MS renders with its placeholder rather than keep the
  // page blank. A hosted origin paints its sign-in gate first, so there both load behind the gate instead of holding the
  // first paint; a hosted ?fake= scene draws its view at once, so it waits for it. P14-4b: a terminal the threads start
  // draws (its thread's open drawer, a restored Space's pane) loads with the route (terminal/deferredThreadTerminals.tsx).
  const hostedOrigin = isHostedBrowserOrigin() && !scene;
  const loads = [preloadWorkspaceRoute(ui.get()), preloadStartTerminals(ui.get()), preloadStartContent(host.client, ui.get()), hostedOrigin || scene?.startsWith("hosted") ? preloadHostedViews() : null];
  if (hostedOrigin) for (const load of loads) load?.catch(() => undefined);
  afterLoads(hostedOrigin ? [language] : [language, ...loads], () => render(host, ui));
}

function render(host: HostContextValue, ui: UiStore) {
  createRoot(rootEl).render(
    <StrictMode>
      <RootErrorBoundary>
        <HostProvider value={host} offline={<BootDisconnected />}>
          <V1TooltipProvider delay={120} closeDelay={0} timeout={400}>
            <V1I18n><div data-host-shell><OlderHostBanner /><OwnerPendingNotice /><div data-host-app><SessionApp initial={host.client} ui={ui} /></div></div></V1I18n>
          </V1TooltipProvider>
        </HostProvider>
      </RootErrorBoundary>
    </StrictMode>,
  );
  // Deferred surfaces (Settings, Fleet, Inbox, the right panel) download after the first frame, not before it; the
  // other route shells right after that frame (or within a second in a background tab, where frames do not run), so a
  // first mode switch rarely meets its placeholder.
  preloadDeferredSurfaces();
  const preloadRoutes = () => { preloadWorkspaceRoutes().catch(() => undefined); };
  requestAnimationFrame(() => setTimeout(preloadRoutes, 0));
  setTimeout(preloadRoutes, 1_000);
  // H2-#10: after the first frame, one idle-time warm-up of the markdown parser and highlighter (markdownPrewarm.ts).
  requestAnimationFrame(() => scheduleMarkdownPrewarm());
}

if (new URLSearchParams(location.search).has("v1fixture")) {
  // CSS scoping / portal fixture for e2e/v1fixture.spec.ts: its own chunk, never part of the production entry.
  void import("./surfaces.ts").then(({ loadV1Fixture }) => loadV1Fixture()).then((V1Fixture) => createRoot(rootEl).render(<V1Fixture />));
} else {
  // A real host (desktop, ?host=, or none) mounts in this task (mount awaits only its start route chunk); the hosted
  // origin's session and the fake host for ?fake= scenes and the prototype demo are chunks loaded first, and so is a
  // ?fake= scene's UI state (scenes.ts, SB-05): both load in parallel.
  const host = createHostFromLocation();
  // An empty ?fake= names no scene (as before SB-05), so it needs no scene chunk.
  const load = (): void => void Promise.all([
    host ?? loadHostFromLocation(),
    !scene
      ? {}
      : import("./scenes.ts").then(
          ({ sceneUi }) => sceneUi(scene),
          // A real host (desktop, ?host=, hosted) ignores ?fake= for its connection: a scene chunk that did not load only
          // costs the scene's layout, never the app. The fake host has nothing real to fall back to.
          (error: unknown) => {
            if (host || isHostedBrowserOrigin()) return {};
            throw error;
          },
        ),
  ]).then(
    ([loaded, sceneState]) => mount(loaded, sceneState),
    // A chunk did not load, or the address asks for a demo state it cannot have (an unknown `demo=` preset): the root
    // error screen says so (and reloads once for a stale chunk).
    (error: unknown) => {
      const root = createRoot(rootEl);
      // A hosted sign-in has already left the address and lives in this page only: a reload would lose it, so the page
      // tries again in place.
      const signedIn = isHostedBrowserOrigin() && getHostedAuthSnapshot().status !== "unauthenticated";
      const retry = signedIn && !scene ? () => { root.unmount(); load(); } : null;
      root.render(<RootErrorBoundary>{retry ? <DeferredLoadFailedNotice retry={retry} /> : <Rethrow error={error} />}</RootErrorBoundary>);
    },
  );
  if (host && !scene) mount(host, {});
  else load();
}

function Rethrow({ error }: { readonly error: unknown }): never {
  throw error;
}
