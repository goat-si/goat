// uiHelpersEntry.ts: the lifted DOM helpers GOAT 2 code may import (uiHelpersEntry.types.ts), re-exported unchanged.
import { dispatchPreviewAction as dispatchPreviewActionImpl } from "./components/preview/previewActionBus.ts";
import { observeResize as observeResizeImpl } from "./lib/observeResize.ts";
import { browserTabOf as browserTabOfImpl, isBrowserSurfaceFocused as isBrowserSurfaceFocusedImpl } from "./lib/previewFocus.ts";
import { observeVisibleAnimation as observeVisibleAnimationImpl } from "./lib/visibleAnimation.ts";
import type * as Api from "./uiHelpersEntry.types.ts";

export const observeResize: typeof Api.observeResize = observeResizeImpl;
export const observeVisibleAnimation: typeof Api.observeVisibleAnimation = observeVisibleAnimationImpl;
export const dispatchPreviewAction: typeof Api.dispatchPreviewAction = dispatchPreviewActionImpl;
export const browserTabOf: typeof Api.browserTabOf = browserTabOfImpl;
export const isBrowserSurfaceFocused: typeof Api.isBrowserSurfaceFocused = isBrowserSurfaceFocusedImpl;
