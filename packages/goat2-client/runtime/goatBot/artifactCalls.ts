/** An artifact the bot wrote, as its chip opens it. */
export interface GoatBotArtifactReference {
  readonly artifactId: string;
  readonly title: string | null;
  /** The version the call wrote; null opens the newest. */
  readonly version: number | null;
}
