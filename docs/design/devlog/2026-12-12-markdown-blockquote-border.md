# Markdown editor blockquote border

## Goal and baseline

At `907259c81ed82b48ed37a3d7e320ff3aecd95ab2`, `apps/web/src/files/fileMarkdownWysiwyg.css` drew blockquotes with a 2.5px left border only. Replace that accent with a full semantic border.

## Verification

Observed: the focused CSS test failed on the baseline rule (1 test failed) and passed with the full border (1 test passed). No strings changed.

NOT RUN: i18n check (no strings changed). Further gate and visual evidence results are recorded in the PR or lane report.
