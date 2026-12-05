/** Theme-aware controls for offline fragments in the web and mobile shells. */
export const LIVE_VISUAL_KIT_CSS = `
:root {
  --viz-base: calc(14px * var(--goat-font-scale, 1));
  --viz-small: max(11px, calc(var(--viz-base) * .86));
  --viz-space: calc(var(--viz-base) / 2);
}
html { font-size: var(--viz-base); font-weight: 400 }
h1,h2,h3,h4,h5,h6 { margin: 0; font-size: 1rem; font-weight: 500 }
strong,b { font-weight: 500 }
img,canvas,svg { max-width: 100% }
.card {
  min-width: 0; padding: calc(var(--viz-space) * 2); overflow-wrap: anywhere;
  border: 1px solid var(--border); border-radius: var(--radius);
  background: var(--card); color: var(--card-foreground);
}
.viz-grid { display: grid; grid-template-columns: repeat(auto-fit,minmax(min(100%,12rem),1fr)); gap: var(--viz-space) }
.viz-grid > * { min-width: 0 }
@media (max-width: 360px) { .viz-grid { grid-template-columns: minmax(0,1fr) } }
.viz-stat { display: flex; flex-direction: column; gap: calc(var(--viz-space) / 2) }
.viz-stat-value { font-weight: 500; line-height: 1.25 }
.viz-stat-label,.viz-stat-delta,.text-small { font-size: var(--viz-small) }
.viz-stat-label,.viz-stat-delta,.text-muted { color: var(--muted-foreground) }
.tabular-nums,.viz-stat-value,.viz-stat-delta,.table { font-variant-numeric: tabular-nums }
.viz-row,.viz-controls { display: flex; flex-wrap: wrap; align-items: center; gap: var(--viz-space); min-width: 0 }
.viz-controls { margin-block: var(--viz-space) }
.viz-badge {
  display: inline-flex; padding: 0 var(--viz-space); border-radius: 999px;
  background: var(--muted); color: var(--muted-foreground); font-size: var(--viz-small);
}
.btn,.viz-tile,.nav.nav-pills :is(button,[role=tab]) {
  max-width: 100%; border: 1px solid var(--border); border-radius: var(--radius);
  padding: calc(var(--viz-space) * .75) calc(var(--viz-space) * 1.5);
  font: inherit; font-weight: 500; cursor: pointer; color: var(--card-foreground); background: var(--card);
}
.btn { display: inline-flex; align-items: center; justify-content: center; gap: var(--viz-space); text-decoration: none }
.btn-block { width: 100% }
.btn-ghost,.nav.nav-pills :is(button,[role=tab]) { background: transparent; color: var(--foreground); border-color: transparent }
.viz-tile { font-weight: 400; text-align: start }
.viz-tile:is([aria-pressed=true],[aria-selected=true],.active) { outline: 2px solid var(--accent); outline-offset: -2px }
.btn:hover:enabled,.viz-tile:hover:enabled { background: var(--muted); color: var(--foreground) }
.btn-primary,.btn-primary:hover:enabled,.nav.nav-pills :is([aria-selected=true],.active) {
  background: var(--primary); color: var(--primary-foreground); border-color: var(--primary);
}
:is(.btn-primary,[aria-selected=true]) .text-muted { color: inherit }
:is(.btn,.viz-tile,.nav-pills button):disabled { opacity: .55; cursor: default }
.nav.nav-pills { display: inline-flex; flex-wrap: wrap; gap: calc(var(--viz-space) / 2); padding: calc(var(--viz-space) / 2); margin: 0 0 var(--viz-space); list-style: none; background: var(--muted); border-radius: var(--radius) }
.progress { height: var(--viz-space); overflow: hidden; background: var(--muted); border-radius: 999px }
.progress-bar { height: 100%; background: var(--viz-series-1) }
.table-responsive { width: 100%; max-width: 100%; overflow-x: auto; touch-action: pan-x pan-y }
.table-responsive .table { overflow-wrap: anywhere }
.viz-table-wrap,.viz-scroll-x { max-width: 100%; overflow-x: auto; touch-action: pan-x pan-y }
.table { width: 100%; border-collapse: collapse; font-size: var(--viz-small) }
.table :is(th,td) { padding: var(--viz-space); border-bottom: 1px solid var(--border); text-align: start }
.table th { font-weight: 500; color: var(--foreground); background: var(--muted) }
.table-sm :is(th,td) { padding: calc(var(--viz-space) / 2) var(--viz-space) }
.table .text-end,.text-end { text-align: end }
.text-nowrap { white-space: nowrap }
.form-label { display: inline-block; max-width: 100%; font-size: var(--viz-small); font-weight: 500 }
.form-control,.form-select {
  display: block; width: 100%; min-width: 0; background: var(--background); color: var(--foreground);
  font: inherit; font-size: 1rem; font-weight: 400; padding: var(--viz-space);
  border: 1px solid var(--border); border-radius: var(--radius);
}
.form-range { width: 100%; accent-color: var(--primary) }
.form-check { display: inline-flex; align-items: center; gap: var(--viz-space); cursor: pointer }
.form-check input { accent-color: var(--primary) }
.form-switch input {
  appearance: none; position: relative; width: 2.5rem; height: 1.5rem; margin: 0;
  background: var(--muted); border: 1px solid var(--border); border-radius: 999px;
}
.form-switch input::before {
  content: ''; position: absolute; inset-block-start: 50%; inset-inline-start: 2px;
  width: 1rem; height: 1rem; transform: translateY(-50%); border-radius: 50%; background: var(--foreground);
}
.form-switch input:checked { background: var(--primary) }
.form-switch input:checked::before { inset-inline-start: auto; inset-inline-end: 2px; background: var(--primary-foreground) }
.text-destructive { color: var(--destructive) }
.sr-only { position: absolute; width: 1px; height: 1px; padding: 0; margin: -1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; border: 0 }
hr { border: 0; border-top: 1px solid var(--border); margin-block: calc(var(--viz-space) * 1.5) }
.cursor-interaction { cursor: pointer }
#goat-viz-tooltip {
  position: fixed; z-index: 9999; pointer-events: none; max-width: min(24rem,calc(100% - 12px));
  padding: calc(var(--viz-space) / 2) var(--viz-space); border: 1px solid var(--border); border-radius: var(--radius);
  font-size: var(--viz-small); overflow-wrap: anywhere; background: var(--foreground); color: var(--background);
}
#goat-viz-tooltip { display: none }
@media (pointer:coarse) {
  .btn,.viz-tile,.nav.nav-pills :is(button,[role=tab]),.form-check,.form-control,.form-select,.form-range,[data-tooltip] { min-height:44px; min-width:44px }
  .form-control,.form-select { font-size:max(16px,1rem) }
}
`;

export { LIVE_VISUAL_KIT_SCRIPT } from "./liveVisualKitBehavior.ts";
