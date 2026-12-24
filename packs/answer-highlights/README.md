# Answer Highlights

An optional pack for people who skim long answers (#6319). The skill teaches agents to mark the conclusion and the key
points of an answer, and a theme paints the marks. GOAT does not load it. Without the pack nothing is added to a prompt
and nothing is painted.

## Install

1. Copy this folder to `~/.goat2/skills/answer-highlights`. For one project, copy it to `.agents/skills/answer-highlights`
   in that project.
2. Ask an agent to use the Highlighter, Plate or Band look, or import a file from `themes/` in Settings, Appearance.

To turn it off, turn off the skill in Settings or delete the folder, and choose another theme.

| Look | Rank 1 | Ranks 2 and 3 |
|---|---|---|
| Highlighter | a yellow fill behind the words | underlined |
| Plate | a soft amber fill with rounded corners | underlined |
| Band | an amber fill as high as the line | underlined |

Every look starts at `low` intensity, which paints rank 1 only. Messengers, notifications and memory get the words
without the marks.
