export type SettingsPage = "new-threads" | "source-control" | "agent-behavior" | "maintenance";

export const PAGE_TITLES: Record<SettingsPage, string> = {
  "new-threads": "New threads",
  "source-control": "Source control",
  "agent-behavior": "Agent behavior",
  maintenance: "Maintenance",
};
