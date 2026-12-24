// The Theme Studio's own React root, on <body> beside the app: it stays open while the person moves between screens, and
// nothing in the app imports it. Settings > Appearance loads this module when the person opens it.
import { createRoot, type Root } from "react-dom/client";
import "../../i18n/groups/themeStudio.ts";
import { AppAtomRegistryProvider } from "../../rpc/atomRegistry";
import { FallbackToastProviders } from "../../V1AppRootOverlay";
import { V1Boundary } from "../../V1Boundary";
import { STUDIO_ATTRIBUTE } from "./inspector.ts";
import { ThemeStudio } from "./ThemeStudio.tsx";

let mounted: { readonly element: HTMLElement; readonly root: Root } | null = null;

export function closeThemeStudio(): void {
  if (!mounted) return;
  const { element, root } = mounted;
  mounted = null;
  root.unmount();
  element.remove();
}

export function openThemeStudio(): void {
  if (mounted) {
    mounted.element.querySelector<HTMLElement>("[data-theme-studio-panel]")?.focus();
    return;
  }
  const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  const element = document.createElement("div");
  element.setAttribute(STUDIO_ATTRIBUTE, "");
  document.body.append(element);
  const root = createRoot(element);
  mounted = { element, root };
  const close = () => {
    closeThemeStudio();
    if (opener?.isConnected) opener.focus();
  };
  root.render(
    <V1Boundary>
      <AppAtomRegistryProvider>
        <FallbackToastProviders>
          <ThemeStudio onClose={close} />
        </FallbackToastProviders>
      </AppAtomRegistryProvider>
    </V1Boundary>,
  );
}
