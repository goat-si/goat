# Agents browser regressions

Base: `59d5f16a5f12b9986cfe3121b0ecf1276df8d1e8`; redesign: `d4751eb9fb3700b55fff7cfcee81d868999c13e2`.

- Restored agent detail task and metadata removed by the redesign; retained its new header controls and hydrated model.
- Loaded application styles in the thread-frame browser fixtures so geometry and virtualized timelines use the real layout. The native progress check opens the redesigned work log; Full View checks its visible label and icon.
- Browser tests: AgentDetailRender, AgentTranscript, AgentsPanelUnify, AgentsSurface, NativeHistory and ThreadModeAgentsIntegration: 28 passed across two runs. Browser performance: 2 passed in each of two runs. Web typecheck passed.
- The redesign adds a model label per agent row. Local performance passes do not establish CI performance; no threshold was changed.
- NOT RUN: full browser suite, CI, packaged app visual inspection.
