# Right panel document space

## Goal

Make room for the document without losing the folder switcher, drag, keyboard access or standalone viewers. Base b38b11fb09. Tests b76579aebe. Web changes 7a1ccd4eac. Tailwind scan coverage 840410d931.

## Audit

GOAT 1 at 916b5ccc1b2 already had a breadcrumb and file menu in apps/web/src/components/files/FilePreviewPanel.tsx:1277–1289, a separate download band in WorkspaceBrowserPreview.tsx:76–79 and a tablist in apps/web/src/components/RightPanelTabs.tsx:779–798. Adapt those existing components in place. No new lift or host changes.

The initial plan missed the typed lazy surface and the workspace attachment path. Review caught both. The return action now reaches the load failure and workspace attachment controls use the viewer header. Path projection affects display only. The existing eight unscanned source files reported by check-web-flat are listed in the seam manifest.

Chromium, English, default scale, 700px dock unless stated. Count rows above the content and their combined CSS pixels, including spacing. Exclude window chrome. Add the shared tab cost only where marked. The Markdown toolbar wrapped on the baseline. PR detail includes the fixture's three unsupported capabilities. CSS rows are source estimates for the specified state. Notices, open search results and wrapped translations can vary.

| Surface | Before rows / px | After rows / px | Saved | Change |
|---|---:|---:|---:|---|
| Thread tabs / sheet | 1 / 40 | 1 / 40 | 0 | Keep scroll arrows, launcher and layout controls. Sheet title is screen-reader only. |
| Bot document tabs | 2 / 77 | 1 / 40 | 37 | Return to Overview before the tablist. |
| Bot overview | 3 / 204 | 2 / 142 | 62 | Put face and name together. Keep the face editor and three tabs. |
| Worker · CSS | 1 / 58 | 1 / 58 | 0 | Back, open and close share a single action row with frame spacing. |
| Split thread · CSS | 1 / 45 | 1 / 45 | 0 | One title with open and close. |
| Files empty · CSS | 1 / 40 | 1 / 38 | 2 | Keep root and tree controls. |
| Text, image, Markdown Preview or Source · CSS | 2 / 80 | 1 / 38 | 42 | Keep the root once and drag the current crumb. |
| Workspace binary, Office and large text · CSS | 3 / 120 | 1 / 38 | 82 | Put preview actions in that same header. |
| Bot PDF, including tabs | 6 / 236 | 3 / 114 | 122 | Save beside Find and Reload. Keep a download on PDF errors. |
| Bot Markdown Edit, including tabs | 5 / 222 | 3 / 110 | 112 | One 32px formatting row with narrow overflow. |
| Standalone attachment PDF · CSS | 2 / 79 | 2 / 76 | 3 | Keep attachment metadata and actions, no second save. |
| Tree, parallel to viewer | 1 / 40 | 2 / 73 | −33 | Spend one row on a full-width search field in the 216px tree. |
| Changes, sealed turn at 520 | 3 / 107 | 2 / 73 | 34 | Move filter choices into a keyboard popover. Keep status and restore visible. |
| Changes, no files · CSS | 1 / 40 | 1 / 40 | 0 | Scope and view controls share a row. A checkpoint no longer adds a separate bar. |
| Pull requests | 3 / 113 | 1 / 41 | 72 | Filters, search and refresh replace repeated title. |
| PR detail | 10 / 301 | 7 / 185 | 116 | One external link, status with author, group availability notices. |
| Browser, local / remote · CSS | 1 / 40 | 1 / 40 | 0 | One navigation row. Spaces is a bottom overlay. |
| Device, active / picker · CSS | 0–1 / 0–37 | 0–1 / 0–37 | 0 | Only picker access controls consume a top row. |
| Terminal and side chat · CSS | 0 / 0 | 0 / 0 | 0 | Overlay or side controls, no title band. |
| Agents list / detail · CSS | 0–1 / 0–45, 1 / 53–69 | 0–1 / 0–45, 1 / 53–69 | 0 | Search or batch actions as needed. Detail keeps task and metadata. |
| Markdown artifact | 1 / 51 | 1 / 39 | 12 | Tighten header, fold duplicate format badge at narrow widths, keep editable title and version. |
| Media · CSS | 0 / 0 | 0 / 0 | 0 | Media first, inspector below. |

## Evidence

- Before implementation, pnpm --filter @goat2/web test:browser V1FilesSurface FilesRootSwitcher --no-file-parallelism failed four assertions across two files. The first fixed pass including FileMarkdownWysiwyg and SurfacePopoutRoute passed 40 tests.
- On the working branch, 195 Chromium cases, 171 unit cases and seven bot link and resizing e2es passed before adding further keyboard and drag coverage. The 520px keyboard test caught a 41px filter row. Compact padding now keeps it under 40px.
- On 840410d931 Chromium downloaded mixed.pdf and rendered the PDF.js and Markdown fixtures. See the PR for final checks and captures.
- NOT RUN: native desktop installation, mobile, release suite and physical devices. This is a web presentation change.

## Review follow-up

The first implementation at 1dc0bff533 removed the active folder's navigation target along with the duplicate name. Regression 4315033934 failed with a missing root button. The filename trail now survives a click on the root name, with the adjacent arrow reserved for switching folders. The popout test opens the actual More portal. The PDF download remains available during loading and retry.

The three affected Chromium suites passed 39 cases after this fix. A 520px dock left 303px beside the tree after the outer border. The measured header used exactly 303px by 38px in Edit, Preview and Source in both themes. The independent design linter also flags the existing global blockquote edge and token palette in apps/web/src/index.css. The sidebar change leaves those rules untouched.
