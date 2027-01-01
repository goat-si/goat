# Assistant answer line breaks (GOAT 2 difference)

Owner decision 2026-11-30 (gap G13, Dev 9514279): an assistant answer keeps its single line breaks. GOAT 2 differs from
v1 here on purpose. Since 2027-01-02 (owner) this covers the thread view only; the bot chat follows v1.

**v1.** `apps/web/src/components/chat/TimelineAssistantRows.tsx:65` and `:107` pass
`lineBreaks={shouldPreserveAssistantLineBreaks(text)}` to ChatMarkdown, and `packages/shared/src/markdownPipeline.ts:770-771`
returns true only for a `★ Insight` block. Any other answer is parsed without `remark-breaks`, so `1\n2\n3` reads
`1 2 3` and line-by-line answers collapse into one paragraph.

**GOAT 2.** In the thread view `shouldPreserveAssistantLineBreaks` is true for every assistant answer, so ChatMarkdown uses v1's
`CHAT_MARKDOWN_REMARK_PLUGINS_WITH_BREAKS` (`markdownPipeline.ts:302`, `remark-breaks`). A single newline inside a
paragraph becomes a line break; a blank line still starts a paragraph; code blocks, tables and lists are unchanged
(`remark-breaks` only rewrites soft breaks in phrasing content). 
**Bot chat.** `apps/web/src/BotMarkdown.tsx` (the bot chat and the worker panel) uses the function of the same name in
`packages/goat2-client/src/shared/assistantInsights.ts`, which is v1's rule: only a `★ Insight` block keeps its breaks.

**Where.** `apps/web/src/lib/markdownPipeline.ts` re-exports GOAT 1's lifted pipeline
and replaces that function; the lifted files import it by path (`~/lib/markdownPipeline.ts`) where GOAT 1 imports `@goat/shared/markdownPipeline`.
Recorded in `docs/PROVENANCE.md` (bridge table). Find excerpts (`threadFindText.ts`, relative import) keep v1's rule.

**Checked by** `apps/web/e2e/boards-thread-new.spec.ts` "an answer's single newlines render as line breaks": twelve lines render
with eleven line breaks, a blank line still splits paragraphs, a list, a table and a fenced code block render as before,
in the thread view.
