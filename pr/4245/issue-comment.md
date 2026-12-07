Status check on `origin/goat2` `6a58c05b5a`, 2026-12-07: none of the six items was fixed yet (no commit or open PR covered them; #4234 covers only the dark-mode contrast of disabled delete buttons). Each item is reproduced by a test that fails on that tip and is fixed on one of two branches:

| Item | Decision | Branch |
|---|---|---|
| 1. 더보기 on longer answers | New Settings > 모양 > "긴 봇 답변 접기" (Fold long bot answers), **off by default**: answers show in full; on restores the fold | `goat2_fix_4245_bot_ui` |
| 2. Bot chat width | Bot bubbles follow Settings > 모양 > 읽기 너비 (wide / full); an answer with a table or code takes the chat's full width | `goat2_fix_4245_bot_ui` |
| 3. Right sidebar not resizable | The bot's right panel resizes by its left edge (drag or keyboard, 320-900 px, keeps a 480 px chat), as in GOAT 1 | `goat2_fix_4245_bot_ui` |
| 4. Broken text at the bottom of the bot delete screen | Settings pages lost their bottom padding when they scrolled, so the delete confirmation sat on the window edge; Korean also broke mid-word. Both fixed. Dark-mode disabled-button contrast stays with #4234 | `goat2_fix_4245_bot_ui` |
| 5. Background model stuck on a turned-off `codex` | Port of GOAT 1's fallback: the saved model when it can run, else the first ready provider's light text model | `goat2_fix_4245_host` |
| 6. English wait lines in Korean UI | The wait lines follow the language the person wrote in (Korean, Japanese, Chinese, Russian; else English), in the app and in channels | `goat2_fix_4245_host` |

The issue can close when both land.
