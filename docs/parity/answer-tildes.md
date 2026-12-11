# Assistant answer tildes (GOAT 2 difference)

Owner decision 2026-11-30 (seen in Dev 52290b4): a single `~` in an assistant answer stays literal. GOAT 2 differs from
v1 here on purpose.

**v1.** `packages/shared/src/markdownPipeline.ts:273` and `:289` (`CHAT_MARKDOWN_REMARK_PLUGINS`,
`CHAT_MARKDOWN_REMARK_PLUGINS_WITH_BREAKS`) use `remark-gfm` with its defaults, so single-tilde strikethrough is on:
Korean answers that write ranges with `~` (`1만~2만 줄`, `~12월이면 ... 12일`) show the text between two tildes struck
through. Only user messages turn it off (`CHAT_USER_MARKDOWN_REMARK_PLUGINS`, `:306-311`).

**GOAT 2.** Both assistant lists end with `[remarkGfm, { singleTilde: false }]`, which reconfigures their `remark-gfm`
entry the same way v1's user list does. `~~double~~` still strikes; a single `~` is text.

**Where.** `apps/web/src/runtime-overrides/shared/markdownPipeline.ts` re-exports the byte-identical lifted pipeline
and replaces the two lists (and, for line breaks, `shouldPreserveAssistantLineBreaks`, see
[answer-line-breaks.md](answer-line-breaks.md)); the lifted files import it by path
(`~/runtime-overrides/shared/markdownPipeline.ts`) where GOAT 1 imports `@goat/shared/markdownPipeline`. Find excerpts (`threadFindText.ts`, relative import) keep v1's lists.

**Checked by** `apps/web/e2e/boards-thread-new.spec.ts` "an answer's single tildes stay literal": `1만~2만 줄, 3~4일` has no
`<del>`, `~~gone~~` is one `<del>`, in the thread view and the bot chat.
