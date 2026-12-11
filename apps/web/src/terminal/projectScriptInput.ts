// What a project script run types into its terminal. Same code as projectScriptTerminalInput in GOAT 1's
// packages/shared/src/projectScripts.ts @916b5ccc1b2, kept local so the seam does not reach into the lifted v1 packages.

/**
 * The command with one leading space and a carriage return. The space keeps it out of Bash history with
 * ignorespace/ignoreboth, zsh with HIST_IGNORE_SPACE, and fish; only the first line is prefixed, so later lines of a
 * multiline command may still enter history. PowerShell/PSReadLine history is not suppressed.
 */
export function projectScriptTerminalInput(command: string): string {
  return ` ${command}\r`;
}
