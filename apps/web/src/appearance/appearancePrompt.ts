// "Customize with a prompt" (Settings > Appearance): turns the person's words or a starter mood into the first
// message of a new chat, which asks the agent for one appearance.theme_set call. The agent-facing text is English
// on purpose (the person's own words are kept as written); the chip labels are translated.

export type StarterMoodId = "warmPaper" | "compactConsole" | "softMinimal" | "nightContrast";

export interface StarterMood {
  readonly id: StarterMoodId;
  /** What the agent is asked for. */
  readonly brief: string;
}

export const STARTER_MOODS: ReadonlyArray<StarterMood> = [
  {
    id: "warmPaper",
    brief:
      "Warm Paper: cream paper canvas, warm dark-brown text, rust accent, slightly warm sidebar; soft corners, comfortable toolbar density, standard chat width.",
  },
  {
    id: "compactConsole",
    brief:
      "Compact Console: near-black canvas, cool gray text, green terminal accent; sharp corners, compact toolbar, docked composer, compact sidebar, wide chat; hide the voice button.",
  },
  {
    id: "softMinimal",
    brief:
      "Soft Minimal: off-white canvas with low-contrast surfaces, charcoal text, muted blue accent; minimal composer, soft corners, narrow chat width.",
  },
  {
    id: "nightContrast",
    brief:
      "Night Contrast: true-black canvas, bright white text, vivid amber accent with dark accent foreground, high contrast borders; default layout.",
  },
];

export const MAX_APPEARANCE_REQUEST_CHARS = 2000;

/** The first message of the customization chat. */
export function buildAppearancePrompt(request: string): string {
  const wish = request.trim().slice(0, MAX_APPEARANCE_REQUEST_CHARS);
  return [
    "Customize GOAT's appearance on this host with the GOAT appearance tools.",
    "",
    "The look I want:",
    wish,
    "",
    "Read the current look with appearance.theme_read first. Then make ONE appearance.theme_set call with colors plus light and dark variants (WCAG AA contrast) and the layout slots that fit (composerStyle, toolbarDensity, cornerRadius, sidebarStyle, chatWidth, toolbarVisibility for attach, voice or contextStrip). If I only asked about structure, send only layout so my colors stay. Do not use CSS to hide or move UI.",
    "Afterwards tell me in one line what changed, and that I have 15 seconds to press Keep or it reverts.",
  ].join("\n");
}
