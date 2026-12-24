// The documented selectors theme CSS may name (packages/shared themeCssHooks.ts), as the CSS check reads them.
import { THEME_CSS_HOOKS } from "@goat2/shared/themeCssHooks";

export const THEME_CSS_SELECTORS: readonly string[] = THEME_CSS_HOOKS.map((hook) => hook.selector);

/**
 * Controls a person needs whatever the theme: Send and Stop, every request that waits for an answer, and the way back from a
 * theme. No rule of theme CSS applies to them or inside them. They follow the theme's color roles only.
 */
export const THEME_PROTECTED_PARTS: readonly string[] = [
  "[data-composer-primary-action]",
  "[data-chat-composer-top-drawer]",
  "[data-secret-request-card]",
  "[data-browser-permission-dock]",
  "[data-connector-approval-card]",
  "[data-inbox-approval-card]",
  "[data-inbox-question-card]",
  "[data-worker-answer-card]",
  "[data-code-cell-approval-drawer]",
  "[data-cua-approval-dock]",
  "[data-browser-ask]",
  "[data-live-voice-confirm-card]",
  "[data-hosted-mobile-approvals]",
  "[data-handoff-card]",
  "[data-setup-refusal]",
  "[data-account-join-dock]",
  "[data-code-join-dock]",
  "[data-admission-request-id]",
  '[data-slot="alert-dialog-popup"]',
  "[data-theme-studio]",
  "[data-appearance-reset-button]",
];
