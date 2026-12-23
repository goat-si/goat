import type { EnvironmentId } from "@goat2/contracts";

/** Where a client keeps the bots whose name row the person dismissed on this device. */
export interface BotNameRowDismissals {
  /** Whether the row is dismissed for this bot; null until this device's list has been read. */
  dismissed(environmentId: EnvironmentId, botId: string): boolean | null;
  dismiss(environmentId: EnvironmentId, botId: string): void;
  subscribe(listener: () => void): () => void;
}
