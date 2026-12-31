import type { GeneratedText } from "./captureRedactionGenerated.ts";

interface RecordingPage {
  readonly roots: ReadonlySet<Document | ShadowRoot>;
  readonly textNodes: (root: Node, step: () => void) => Iterable<Text>;
  readonly blockContainerOf: (node: Node) => Node | null;
  readonly maskText: (node: Node) => void;
}

// Runs in Chromium's isolated world. A hover selector can change the content of
// an unrelated element, even in another tree via :host or a custom property.
export function captureRedactionHover(page: RecordingPage) {
  type Run = { block: Node | null; texts: Text[] };
  const groups = new WeakMap<Text, Run>();
  const generatedHosts = new Set<Element>();
  let previous: Node[] = [], animating = new Set<Element>();
  // Exhaustion covers the frame until the host can perform its full check.
  const limit = 4_096;
  let remaining = Infinity;
  function visit() {
    if (--remaining < 0) throw new Error("Recording needs a full text check");
  }

  function addTree(targets: Set<Element>, root: Node) {
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT);
    for (let el = walker.nextNode(); el; el = walker.nextNode()) {
      visit();
      targets.add(el as Element);
    }
  }

  function inspectText(root: Node) {
    const runs: Run[] = [];
    const hidden: Text[] = [];
    for (const text of page.textNodes(root, visit)) {
      const block = page.blockContainerOf(text);
      if (!block) { hidden.push(text); continue; }
      const tail = runs.at(-1);
      if (tail?.block === block) tail.texts.push(text);
      else runs.push({ block, texts: [text] });
    }
    // Two runs can exchange fragments without changing their block or length.
    for (const { block, texts } of runs) {
      const known = texts.find(text => groups.has(text));
      const before = known && groups.get(known);
      if (!before) continue;
      if (before.block === block && before.texts.length === texts.length && texts.every((text, i) => before.texts[i] === text)) continue;
      for (const text of texts) if (text.data.trim()) page.maskText(text);
    }
    // A scan that ran out of budget must leave the previous grouping for recovery to check.
    runs.push({ block: null, texts: hidden });
    for (const run of runs) for (const text of run.texts) groups.set(text, run);
  }

  // An animated custom property can first produce content on a descendant,
  // including across a shadow host or a slot. Each element enters the queue once.
  function inspectAnimatedTree(elements: Set<Element>) {
    const regrouped = new Set<Node>();
    const shadows = new Map<Element, ShadowRoot>();
    for (const root of page.roots) if (root instanceof ShadowRoot) shadows.set(root.host, root);
    function inspect(node: Node) {
      visit();
      if (node instanceof Element) elements.add(node);
      else if (node instanceof Text && groups.has(node) && groups.get(node)?.block !== page.blockContainerOf(node)) regrouped.add(node.getRootNode());
    }
    for (const el of elements) {
      el.childNodes.forEach(inspect);
      shadows.get(el)?.childNodes.forEach(inspect);
      if (el instanceof HTMLSlotElement) el.assignedNodes().forEach(inspect);
    }
    for (const root of regrouped) inspectText(root);
  }

  function animationTargets() {
    const targets = new Set<Element>();
    for (const root of page.roots) {
      for (const animation of root.getAnimations()) {
        visit();
        const target = (animation.effect as KeyframeEffect | null)?.target;
        if (target) targets.add(target);
      }
    }
    return targets;
  }

  function look(reader: GeneratedText, full: boolean, selectorsChanged: boolean) {
    remaining = full ? Infinity : limit;
    // A bare :hover matches only links in Chromium's quirks mode.
    const hovered = [...page.roots].flatMap<Node>(root => [root, ...root.querySelectorAll(":is(*):hover, :modal, :popover-open")]);
    const changed = hovered.length !== previous.length || hovered.some((el, i) => previous[i] !== el);
    previous = hovered;
    const prior = animating;
    animating = animationTargets();
    const targets = new Set<Element>();
    if (full || changed || selectorsChanged) {
      generatedHosts.clear();
      for (const root of page.roots) {
        if (!full) addTree(targets, root);
        inspectText(root);
      }
      reader.look(full ? undefined : targets);
      return;
    }
    // A fade may start long after the pointer stopped or finish after it left.
    // Keep the last animation targets through the frame in which they finish.
    for (const el of generatedHosts) {
      visit();
      if (!el.isConnected) generatedHosts.delete(el);
      else targets.add(el);
    }
    const moving = new Set([...prior, ...animating].filter(el => el.isConnected));
    if (moving.size) inspectAnimatedTree(moving);
    for (const el of moving) targets.add(el);
    if (targets.size) reader.look(targets);
  }
  // Compare the first paint against the same runs the host was asked to classify.
  function collect() {
    remaining = Infinity;
    page.roots.forEach(inspectText);
  }
  return { collect, look, visit, track: (host: Element) => generatedHosts.add(host) };
}
