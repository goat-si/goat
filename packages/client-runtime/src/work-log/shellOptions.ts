const SHELL_OPTIONS_WITH_VALUE = new Set(["-o", "-O", "--rcfile", "--init-file"]);
// `-euo pipefail` and `+o history`: a short-option bundle ending in o or O takes the next word.
const SHELL_OPTION_BUNDLE_WITH_VALUE = /^[-+][a-zA-Z]*[oO]$/;

export function shellCommandArgumentIndex(
  shell: string,
  tokens: ReadonlyArray<string>,
  start: number,
): number | null {
  for (let index = start; index < tokens.length; index += 1) {
    const option = tokens[index];
    if (option === undefined || option === "--" || !/^[-+]/.test(option)) return null;
    // zsh and ksh attach `-o` names (`-onoclobber`), which end the bundle.
    const attachesName = shell === "zsh" || shell === "ksh";
    const takesValue = attachesName
      ? /^[-+][a-zA-Z]+$/.test(option) && option.indexOf("o") === option.length - 1
      : SHELL_OPTION_BUNDLE_WITH_VALUE.test(option);
    if (SHELL_OPTIONS_WITH_VALUE.has(option) || takesValue) {
      index += 1;
      continue;
    }
    const flags = attachesName ? (option.split("o", 1)[0] ?? option) : option;
    if (option === "--command" || /^-[a-zA-Z]*c[a-zA-Z]*$/.test(flags)) {
      // fish takes the next token as the script even when it is `--`.
      return index + (shell !== "fish" && tokens[index + 1] === "--" ? 2 : 1);
    }
  }
  return null;
}
