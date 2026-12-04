// The P.Frame rail rule in app.css (DECISIONS 2143e084920: the rail spans the full height below the top bar so its spacer
// pins the account icon dead-bottom). goat2_perf_timeline_layout moved the rule's :has() onto the rail itself (a :has()
// tested on every div in the frame restyled whole subtrees on each DOM insertion); these cases pin that it still applies
// exactly where the old `div:has(> [data-card=""]) > div:first-child` did.
import '../../../../app.css'
import { createRoot, type Root } from 'react-dom/client'
import { flushSync } from 'react-dom'
import { afterEach, expect, it } from 'vitest'
import { Frame } from '../../../../paper/parts'

let root: Root | null = null
let host: HTMLDivElement | null = null

afterEach(() => { root?.unmount(); host?.remove(); root = null; host = null })

function mount(rail: React.ReactNode) {
  host = document.createElement('div')
  document.body.append(host)
  root = createRoot(host)
  flushSync(() => root!.render(
    <Frame top={<div data-test-top="" style={{ height: 40 }}><div data-test-top-child="" style={{ lineHeight: '16px' }}>Top</div></div>} rail={rail} sidebar={null} main={<div>Main</div>} />,
  ))
  return host
}

it('stretches the rail beside the card and leaves the top bar alone', () => {
  const el = mount(<div data-test-rail="" style={{ display: 'flex', flexDirection: 'column' }}><span>Rail</span></div>)
  const rail = el.querySelector<HTMLElement>('[data-test-rail]')!
  const row = rail.parentElement!
  expect(getComputedStyle(rail).minHeight).toBe('0px')
  expect(getComputedStyle(rail).alignSelf).toBe('stretch')
  expect(rail.offsetHeight).toBe(row.clientHeight)
  expect(rail.offsetHeight).toBeGreaterThan(100)
  // The top bar's first child keeps its own height (the rule would make it height: 100%).
  expect(el.querySelector<HTMLElement>('[data-test-top-child]')!.offsetHeight).toBe(16)
})

it('applies to the card itself when a frame has no rail', () => {
  const el = mount(null)
  expect(getComputedStyle(el.querySelector('[data-card=""]')!).minHeight).toBe('0px')
})
