// P4-C entry split: modules the production entry chunk must never contain. Checked on the real bundle by
// vite-plugin-entry-isolation.ts (the build fails) and on the source import graph by src/test/entryIsolation.test.ts.
export const ENTRY_FORBIDDEN_MODULES: ReadonlyArray<RegExp> = [
  // The rail and tab use only GalleryIcon. Leave the other media controls in the deferred media surfaces.
  /[\\/]src[\\/]media-gen[\\/]icons\.tsx$/,
  // The fake host and its demo world: loaded by host/HostProvider.tsx loadHostFromLocation only for ?fake= and the demo.
  /[\\/]src[\\/]host[\\/]demoHost\.ts$/,
  /[\\/]src[\\/]host[\\/]fakeHost\.ts$/,
  /[\\/]src[\\/]host[\\/]fake-host[\\/]/,
  /[\\/]src[\\/]host[\\/]demoWorld\.ts$/,
  /[\\/]src[\\/]host[\\/]fake(Providers|Artifacts|Memory|MemoryFixtures|Terminals|Projects|Search|Workspace|Refs|UploadXhr|WorktreeInventory|MemoryReview)\.ts$/,
  /[\\/]src[\\/]host[\\/]demo(FleetMachines|FleetUsage|PullRequests|ManyThreads|MeshLoad|OwnerLoad|PerfSubagents|PerfThreads|Presets)\.ts$/,
  // ?fake= verification scenes' UI state: main.tsx imports it only when ?fake= is set.
  /[\\/]src[\\/]scenes\.ts$/,
  // ?v1fixture CSS scoping fixture (e2e/v1fixture.spec.ts): main.tsx loads it through loadV1Fixture only for that address.
  /[\\/]src[\\/]fixture[\\/]/,
  // Deferred v1 surfaces (src/surfaces.ts deferredSurface).
  /[\\/]src[\\/]rightPanel[\\/]V1ThreadRightPanel\.tsx$/,
  /[\\/]src[\\/]sidebar[\\/]RailMorePopover\.tsx$/,
  /[\\/]src[\\/]fleet[\\/]FleetScreen\.tsx$/,
  /[\\/]src[\\/]inbox[\\/]InboxScreen\.tsx$/,
  /[\\/]src[\\/]GeneralSettingsScreen\.tsx$/,
  /[\\/]src[\\/]StorageSettingsScreen\.tsx$/,
  /[\\/]src[\\/](DiskUsageSection|WorktreeTableSection|WorktreeSettingsSection)\.tsx$/,
  // Perf-R6 (devlog 2026-12-12-perf-r6-web-bundle-lazy-split): on-demand surfaces behind deferredSurface.
  // Settings > Machines (v1Navigation takes its path from SettingsMode.tsx).
  /[\\/]src[\\/]settings[\\/]MachinesSettingsPage\.tsx$/,
  // The custom snooze dialog and its calendar (CustomSnoozeDialogHost.tsx keeps the request store).
  /[\\/]src[\\/]components[\\/]CustomSnoozeDialog\.tsx$/,
  /[\\/]src[\\/]components[\\/]ui[\\/]calendar\.tsx$/,
  /[\\/]node_modules[\\/]react-day-picker[\\/]/,
  // The closed palette needs dialog primitives only. Sorting belongs to the loaded sidebar.
  /[\\/]src[\\/]components[\\/]ui[\\/]autocomplete\.tsx$/,
  /[\\/]node_modules[\\/]@dnd-kit[\\/](core|sortable)[\\/]/,
  // The open command palette's body (components/CommandPalette.tsx, preloaded when idle).
  /[\\/]src[\\/]palette[\\/]command-palette[\\/]OpenCommandPaletteDialog\.tsx$/,
  /[\\/]src[\\/]components[\\/]files[\\/]ProjectFilePicker\.tsx$/,
  /[\\/]src[\\/]components[\\/]search[\\/]ProjectContentSearchDialog\.tsx$/,
  // First run welcome and the identity editor (onboarding/FirstRunIdentityGate.tsx).
  /[\\/]src[\\/]onboarding[\\/](WelcomePopup|OnboardingIdentity)\.tsx$/,
  // The account dock, the code join dock and gate (onboarding/deferredAccountJoinDock.tsx, deferredCodeJoinDock.tsx,
  // deferredCodeJoinGate.tsx): only the host's answers bring them up.
  /[\\/]src[\\/]onboarding[\\/](AccountJoinDock|CodeJoinDock|CodeJoinGate|ApprovalCorner|HomeAdmissionCard)\.tsx$/,
  // The account mesh join panel (auth/CloudAuthGate.tsx loads it when sign-in starts or a join is running).
  /[\\/]src[\\/]auth[\\/]AccountMeshJoinPanel\.tsx$/,
  // Feature slots (P15-10): every feature (src/slot-features/<name>/, the bot inspector, Media Studio and the MCP app frame
  // among them), the generated feature index and the slot host that reads it. FeatureSlot.tsx loads them on demand.
  /[\\/]apps[\\/]web[\\/]src[\\/]features[\\/]/,
  /[\\/]apps[\\/]web[\\/]src[\\/]feature-slots[\\/](FeatureSlotHost\.tsx|featureIndex\.gen\.ts)$/,
  // The Fleet Update modal and the Add a machine dialog.
  /[\\/]src[\\/]updates[\\/]UpdateEverythingDialog\.tsx$/,
  /[\\/]src[\\/]fleet[\\/]AddMachineDialog\.tsx$/,
  // The app-root browser host (surfaces.ts lazy); preview cards find hosted tabs through browser/hostedBrowserTabs.ts.
  /[\\/]src[\\/]browser[\\/]Goat2BrowserHost\.tsx$/,
  // P14-4a (devlog 2026-12-12-p14-4a-web-entry-bundle-diet). Route shells main.tsx loads for the start state before the
  // first render (app/workspaceRoutes.tsx): the bots and threads screens and a bot's worker and split thread panes.
  /[\\/]src[\\/]app[\\/]BotChat\.tsx$/,
  /[\\/]src[\\/]threads[\\/]ThreadMode\.tsx$/,
  /[\\/]src[\\/]threads[\\/]thread-mode[\\/]ThreadColumn\.tsx$/,
  /[\\/]src[\\/]bot-home[\\/](SplitThreadPane|WorkerPanel)\.tsx$/,
  // The hosted full-screen views (app/hostedGate.tsx; preloaded on the hosted origin).
  /[\\/]src[\\/]hosted[\\/](AllHostsOfflineScreen|MobileLiteWorkspace|MobileHandoffBanner)\.tsx$/,
  // The Mermaid renderer with DOMPurify (MarkdownMermaidCodeBlock.tsx lazy) and GOAT 1's VS Code theme converter with
  // jsonc-parser (themeFileImport.ts, the import flow); heic-to converts HEIC attachments on demand.
  /[\\/]src[\\/]components[\\/]chat[\\/]MermaidDiagram\.tsx$/,
  /[\\/]node_modules[\\/]dompurify[\\/]/,
  /[\\/]src[\\/]vscodeThemeImport\.ts$/,
  /[\\/]node_modules[\\/]jsonc-parser[\\/]/,
  /[\\/]node_modules[\\/]heic-to[\\/]/,
  // The open palette's theme items (commandPaletteAppearance.ts keeps what the palette shell needs) and dialogs every
  // workspace mounts closed (deferredDialog.ts).
  /[\\/]src[\\/]components[\\/]CommandPaletteThemeItems\.tsx$/,
  /[\\/]src[\\/]help[\\/](HelpDocsDialog|ReportProblemDialog)\.tsx$/,
  /[\\/]src[\\/]KeyboardShortcutsDialog\.tsx$/,
  /[\\/]src[\\/]components[\\/]chat[\\/]ExpandedImageDialog\.tsx$/,
  /[\\/]src[\\/]forge[\\/]PublishRepositoryDialog\.tsx$/,
  /[\\/]src[\\/]components[\\/]pullRequest[\\/]LinkPullRequestDialog\.tsx$/,
  // P14-4b (devlog 2026-12-12-p14-4b-web-entry-bundle-diet). The terminal drawer and the panel and Space terminal view with
  // the Ghostty surface (terminal/deferredThreadTerminals.tsx; main.tsx loads them before the first render only when the
  // persisted state has a drawer open).
  /[\\/]src[\\/]components[\\/](PersistentThreadTerminals|ThreadTerminalDrawer)\.tsx$/,
  /[\\/]src[\\/]terminal[\\/]ghostty[\\/]/,
  // What only the threads screen draws (surfaces.threads.ts, in the threads route chunk): the thread sidebar, the started
  // thread's canvas and details card with its Git, branch, pull request, open-in and project script controls, the new
  // thread's canvas, hero and toolbar, the agents details and the side chat.
  /[\\/]src[\\/]surfaces\.threads\.ts$/,
  /[\\/]src[\\/]sidebar[\\/](ThreadSidebarList|ThreadSidebarHeader|SidebarOrganizePopover)\.tsx$/,
  /[\\/]src[\\/]details[\\/]V1ThreadDetailsPopover\.tsx$/,
  /[\\/]src[\\/]components[\\/](GitActionsControl|BranchToolbar|BranchToolbarBranchSelector|ProjectScriptsControl|projectScriptEditor)\.tsx$/,
  /[\\/]src[\\/]forge[\\/](V1GitActionsControl|V1GitActionControlsParts|V1ThreadPrChip)\.tsx$/,
  /[\\/]src[\\/]components[\\/]chat[\\/](OpenInPicker|ThreadDetailsPanel)\.tsx$/,
  /[\\/]src[\\/](NewThreadCanvas|NewThreadDetailsToggle|NewThreadHero|NewThreadToolbar)\.tsx$/,
  /[\\/]src[\\/]agents[\\/]V1AgentsDetailsSection\.tsx$/,
  /[\\/]src[\\/]sideChat[\\/]V1SideChatSurface\.tsx$/,
  /[\\/]src[\\/]terminal[\\/]ThreadProjectScriptsControl\.tsx$/,
  // Settings: the router and each page (its own chunk), and the device view with three.js.
  /[\\/]src[\\/]settings[\\/](SettingsRouteContent|[A-Za-z]+SettingsPage)\.tsx$/,
  /[\\/]src[\\/]device[\\/](V1DeviceTab|DeviceSettingsScreen)\.tsx$/,
  /[\\/]node_modules[\\/]three[\\/]/,
  // English the first frame never names (i18n/coreCatalog.ts): the lazy catalog groups and the whole-catalog module.
  /[\\/]src[\\/]i18n[\\/]groups[\\/]/,
  /[\\/]src[\\/]i18n[\\/]translations[\\/]en\.ts$/,
  // P15-2: the pasted-text viewer, its model, line index and worker (composer/deferredPastedTextViewer.ts).
  /[\\/]src[\\/]composer[\\/](PastedTextViewer\.tsx|pastedTextViewerModel\.ts|pastedTextIndex\.ts|pastedText\.worker\.ts)$/,
  // P15-6: the thread groups feature (its feed hook, section logic and board model, reached only from the thread
  // sidebar), and the sections, their row menu and the Live Orchestration Board (orchestration/lazy.ts and
  // OrchestrationBoardHost.tsx load them on demand). Named here so they stay guarded apart from the slot pattern above.
  /[\\/]src[\\/]features[\\/]orchestration[\\/]/,
  /[\\/]src[\\/]orchestration[\\/](ThreadGroupSections|sectionMenu|OrchestrationBoard)\.tsx?$/,
  // Stage Mode (Part 15 P15-4, devlog 2026-12-12-p15-4-stage-mode): the feature and its shell adapter load only while a
  // thread's stage is open (preview-sessions/stageModeSurfaces.ts deferredSurface).
  /[\\/]src[\\/]features[\\/]stage[\\/]/,
  /[\\/]src[\\/]preview-sessions[\\/](StageModeHost\.tsx|PreviewSessionStack\.tsx|cuaYield\.ts)$/,
  // P14-5 (devlog 2026-12-13-p14-5-web-entry-bundle-diet). The surfaces barrel: entry modules import the shell seam
  // (surfaces.shell.ts), so what only route and lazy chunks draw stays out of the entry: the timeline, Markdown (with
  // rehype-raw and parse5, and lib/markdown's thread link parsers), the composer with TipTap and ProseMirror, and the
  // virtual list. The thread menu stays out too (sidebar/threadLinkMarkdown.ts is what the copy shortcut needs).
  /[\\/]src[\\/]surfaces\.ts$/,
  /[\\/]src[\\/]timeline[\\/]V1ThreadTimeline\.tsx$/,
  /[\\/]src[\\/]components[\\/]chat[\\/]MessagesTimeline\.tsx$/,
  /[\\/]src[\\/]components[\\/]ChatMarkdown\.tsx$/,
  /[\\/]src[\\/]composer[\\/](V1ThreadComposer|ComposerPromptEditor|composerChipNodes)\.tsx$/,
  /[\\/]src[\\/]sidebar[\\/]threadMenu\.ts$/,
  /[\\/]src[\\/]lib[\\/]markdown[\\/](markdownPipeline|threadLinks)\.ts$/,
  /[\\/]node_modules[\\/](@tiptap|prosemirror-[a-z-]+|@legendapp[\\/]list|parse5|rehype-raw|remark-gfm|micromark)[\\/]/,
  // #7115 (devlog 2026-12-25-web-diet-first-frame-effects). The tool registry's descriptions and guides (agentSurface/
  // names.ts is what a client needs), and the hosted origin's session, sign-in by QR code and key crypto, which only that
  // origin loads (hosted/hostedChunks.ts).
  /[\\/]contracts[\\/]src[\\/]agentSurface[\\/](registry|resolve|surfaceEntries|entries[\\/][^\\/]+)\.ts$/,
  /[\\/]src[\\/]hosted[\\/](hostedSessionClient|hostedPenTransport|hostedQrAuth)\.ts$/,
  /[\\/]pen-protocol[\\/]src[\\/]client[\\/](crypto|noise)\.ts$/,
  /[\\/]node_modules[\\/]@noble[\\/]curves[\\/]/,
  // 3-Office preview viewer (DOCX/XLSX/PPTX): loads lazily only when opening an Office document.
  /[\\/]src[\\/]office[\\/]/,
  /[\\/]src[\\/]office-pack[\\/]/,
  /[\\/]node_modules[\\/]@betteroffice[\\/]/,
  // Background coordinators, machine-check card, and desktop update/restart UI stay out of the entry closure.
  /[\\/]src[\\/]state[\\/]device\.ts$/,
  /[\\/]src[\\/]preview-sessions[\\/](useComputerUseSessions\.ts|ComputerUseEmergencyStopCoordinatorImpl\.tsx|RemoteViewerIndicatorImpl\.tsx)$/,
  /[\\/]src[\\/]device[\\/]DeviceSystemCoordinatorImpl\.tsx$/,
  /[\\/]src[\\/]secrets[\\/]MachineCheckCard\.tsx$/,
  /[\\/]src[\\/]onboarding[\\/]onboardingStyles\.ts$/,
  /[\\/]src[\\/]desktop[\\/](desktopUpdates\.ts|OlderHostBannerImpl\.tsx)$/,
  /[\\/]src[\\/]updates[\\/](ProviderUpdatesTriggerImpl\.tsx|RestartCoordinatorsImpl\.tsx|UpdateReadyBanner\.tsx|updateEverything\.logic\.ts)$/,
];
