// The documented selectors theme CSS may name (packages/shared themeCssHooks.ts), as the CSS check reads them.
import { THEME_CSS_HOOKS } from "@goat2/shared/themeCssHooks";

export const THEME_CSS_SELECTORS: readonly string[] = THEME_CSS_HOOKS.map((hook) => hook.selector);
