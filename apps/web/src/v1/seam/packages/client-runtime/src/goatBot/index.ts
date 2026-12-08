// Seam (lane F, face engine) for v1 packages/client-runtime/src/goatBot/index.ts @916b5ccc1b2: v1's barrel re-exports the whole
// bot runtime (index.ts:1-30); lifted code that imports it (GoatBotFace.tsx) reads only the face engine, so this barrel
// re-exports the three face modules, lifted verbatim (face.ts, faceHead.ts, faceMotion.ts; index.ts:20, 22, 23).
export * from "../../../../../../../../../packages/v1/client-runtime/src/goatBot/face.ts";
export * from "../../../../../../../../../packages/v1/client-runtime/src/goatBot/faceHead.ts";
export * from "../../../../../../../../../packages/v1/client-runtime/src/goatBot/faceMotion.ts";
// Lane goat2_pr_presentation_parity S3: the work-row pull request chips (v1 index.ts re-exports pullRequestChips.ts),
// read by the lifted GoatBotPullRequestChips.tsx on the bot home task rows.
export * from "../../../../../../../../../packages/v1/client-runtime/src/goatBot/pullRequestChips.ts";
