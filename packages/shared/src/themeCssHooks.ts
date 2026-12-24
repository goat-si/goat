// The selectors theme CSS may rely on. A release keeps every one of them: themeCssHooks.test.ts in apps/web finds each in
// live source, and the host documents the same list to agents (THEME_CSS_HOOKS in goat2-host-kit).

export const THEME_CSS_HOOK_AREAS = ["sidebar", "conversation", "message", "composer", "panels", "controls"] as const;
export type ThemeCssHookArea = (typeof THEME_CSS_HOOK_AREAS)[number];

export interface ThemeCssHook {
  readonly selector: string;
  readonly area: ThemeCssHookArea;
  /** The color role that paints it, for the inspector's jump to a color. Null when only CSS reaches it. */
  readonly role: string | null;
}

const hook = (area: ThemeCssHookArea, selector: string, role: string | null = null): ThemeCssHook => ({ selector, area, role });

export const THEME_CSS_HOOKS: ReadonlyArray<ThemeCssHook> = [
  hook("sidebar", '[data-slot="sidebar"]', "sidebar"),
  hook("sidebar", '[data-slot="sidebar-inner"]', "sidebar"),
  hook("sidebar", "[data-goat2-thread-list]", "sidebar"),
  hook("sidebar", "[data-thread-item]", "sidebarForeground"),
  hook("sidebar", "[data-sidebar-row]", "sidebarRowHover"),
  hook("sidebar", "[data-row-selected]", "sidebarRowSelected"),
  hook("sidebar", "[data-row-status]", "sidebarForeground"),
  hook("conversation", "[data-chat-header]", "canvas"),
  hook("conversation", "[data-thread-header-title]", "text"),
  hook("conversation", '[data-workspace-area="conversation"]', "canvas"),
  hook("conversation", ".messages-timeline-scroll", "canvas"),
  hook("conversation", "[data-goat2-timeline-root]", "canvas"),
  hook("conversation", "[data-timeline-row-kind]", "text"),
  hook("message", '[data-message-role="user"]', "messageSurface"),
  hook("message", '[data-message-role="assistant"]', "text"),
  hook("message", ".chat-markdown", "text"),
  hook("message", ".chat-markdown-codeblock", "codeBackground"),
  hook("message", ".chat-markdown-codeblock-header", "codeForeground"),
  hook("message", "[data-mark-rank]"),
  hook("message", "[data-mark-tone]"),
  hook("message", "[data-has-mark-rank]"),
  hook("composer", "[data-chat-composer-form]", "surface"),
  hook("composer", '[data-slot="composer-host"]', "surface"),
  hook("composer", "[data-goat2-composer]", "surface"),
  hook("composer", ".composer-tiptap", "text"),
  hook("composer", "[data-composer-chip]", "mutedForeground"),
  hook("panels", "[data-thread-details-card]", "surface"),
  hook("panels", "[data-thread-terminal-drawer]", "surface"),
  hook("panels", "[data-settings-page-scroll]", "canvas"),
  hook("controls", '[data-slot="button"]', "messageAction"),
  hook("controls", '[data-slot="input"]', "input"),
  hook("controls", '[data-slot="switch"]', "messageAction"),
  hook("controls", '[data-slot="toggle"]', "accentSurface"),
  hook("controls", '[data-slot="select-trigger"]', "input"),
  hook("controls", '[data-slot="select-popup"]', "surfaceOverlay"),
  hook("controls", '[data-slot="dialog-popup"]', "surfaceOverlay"),
  hook("controls", '[data-slot="popover-popup"]', "surfaceOverlay"),
  hook("controls", '[data-slot="menu-popup"]', "surfaceOverlay"),
  hook("controls", '[data-slot="tooltip-popup"]', "surfaceOverlay"),
  hook("controls", '[data-slot="kbd"]', "mutedForeground"),
];
