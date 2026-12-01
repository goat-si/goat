// The prelude lives in a private QuickJS realm. Freeze its intrinsic graph before
// guest code receives callable objects from that realm, including iterator and
// async-function prototypes reachable through constructors.
(() => {
  const seen = new WeakSet();
  const freezeGraph = (value) => {
    if ((typeof value !== 'object' || value === null) && typeof value !== 'function') return;
    if (seen.has(value)) return;
    seen.add(value);
    const keys = Reflect.ownKeys(value);
    for (let i = 0; i < keys.length; i++) {
      const field = Object.getOwnPropertyDescriptor(value, keys[i]);
      if (!field) continue;
      if ('value' in field) freezeGraph(field.value);
      else { freezeGraph(field.get); freezeGraph(field.set); }
    }
    const prototype = Object.getPrototypeOf(value);
    if (prototype !== null) freezeGraph(prototype);
    Object.freeze(value);
  };
  const keys = Reflect.ownKeys(globalThis);
  for (let i = 0; i < keys.length; i++) {
    const key = keys[i];
    if (key === 'globalThis' || key === 'screen' || key === 'console' || key === 'goat') continue;
    const field = Object.getOwnPropertyDescriptor(globalThis, key);
    if (field && 'value' in field) freezeGraph(field.value);
  }
  freezeGraph(Object.getPrototypeOf([][Symbol.iterator]()));
  freezeGraph(Object.getPrototypeOf(new Map().entries()));
  freezeGraph(Object.getPrototypeOf(new Set().values()));
  freezeGraph(Object.getPrototypeOf(''[Symbol.iterator]()));
  freezeGraph(Object.getPrototypeOf(async function () {}));
  freezeGraph(Object.getPrototypeOf(function* () {}));
  freezeGraph(Object.getPrototypeOf(async function* () {}));
  freezeGraph(Object.getPrototypeOf((function* () {})()));
  freezeGraph(Object.getPrototypeOf((async function* () {})()));
  freezeGraph(Object.getPrototypeOf((async function () {})()));
  Object.freeze(globalThis);
})();
