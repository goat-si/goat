---
name: answer-highlights
description: Mark the conclusion and the key points of a longer chat answer, so a person who skims finds them. Use for final answers of more than a few sentences.
---

# Answer highlights

Mark the words a person needs when they only skim the answer. Write the answer first, then choose the words.

```md
:mark[The slowdown is a broken dependency cache, not slower tests.]{rank=1}
- :mark[Almost all of the extra time is in the install step]{rank=2}, 40 s became 11 min.
- :mark[Tests are as fast as before]{rank=3 tone=good}.
- :mark[The first run after the merge is still slow]{rank=2 tone=warn}.
```

| rank | Use it for | How many in one answer |
|---|---|---|
| 1 | The conclusion, the answer itself | 1, at most 2 |
| 2 | A key point | 2 to 4 |
| 3 | A supporting detail | a few |

`tone` is `good`, `warn` or `danger`. Leave it out when the point is neither good nor bad news.

- Mark a phrase or one sentence inside a paragraph, list item, heading or table cell. Never mark a whole paragraph.
- Bold, links and inline code may be inside a mark. A mark may not be inside code or another mark.
- Leave short replies, code, commands, file contents, commit messages and pull requests without marks.
- The answer must read the same without the marks. Do not mention them.

## When the person asks for the look

Marks are plain text until the theme paints them. The three looks are `themes/highlighter.json`, `themes/plate.json` and
`themes/band.json` next to this file.

- To keep the colors on screen, read the theme with `appearance.theme_read`. When it has an environment theme, call
  `appearance.theme_set` with that theme's id, label, appearance, colors, variants and css, and add `marks` from the look.
- Otherwise call `appearance.theme_set` with the look's `id` as `themeId` and its label, appearance, colors, variants and marks.
- `marks.intensity` is `off`, `low` (rank 1), `medium` (ranks 1 and 2) or `high` (every rank). The looks start at `low`.
