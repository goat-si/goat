import { createContext } from "react";

/**
 * Set while the Settings list is a split view's sidebar, naming the page open beside it. Like the
 * system Settings app, the sidebar lists plain rows and highlights that page instead of cards.
 *
 * Kept in a pure-React module so SettingsRow and startup-loaded entry points do not pull in
 * animation or layout wrappers from SettingsSection.
 */
export const SettingsSidebarContext = createContext<{ readonly selected: string | null } | null>(
  null,
);
