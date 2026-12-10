// The timeline's syntax-token merge for commands with embedded scripts, from @goat2/client (the phone uses the same
// function). Lifted HighlightedTokens imports it here instead of from v1 work-log/embedded-scripts, so its static import
// no longer drags the unbash shell parser into the entry chunk: ShellCommandBlock loads that parser lazily.
export { withEmbeddedScripts, type EmbeddedScript, type SyntaxToken } from "@goat2/client";
