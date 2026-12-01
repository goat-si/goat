// Lifted verbatim from GOAT v1 apps/server/src/screenCode/ScreenRunChild.ts keepDeclarations @ 916b5ccc1b2 (MIT).
// Evaluated in the guest context after screen and console exist, so every name the runtime defines counts as its own.
{
  // Captured before any cell runs, so saving calls nothing a cell can replace.
  const global = globalThis;
  const define = Object.defineProperty;
  const describe = Object.getOwnPropertyDescriptor;
  const FIELDS = ['value', 'writable', 'get', 'set', 'enumerable', 'configurable'];
  // A copy with no prototype, so redefining reads nothing a cell put on Object.prototype.
  const bare = (descriptor) => {
    const copy = { __proto__: null };
    for (let i = 0; i < FIELDS.length; i++)
      if (describe(descriptor, FIELDS[i]) !== undefined) copy[FIELDS[i]] = descriptor[FIELDS[i]];
    return copy;
  };
  const own = Object.create(null);
  for (const name of Object.getOwnPropertyNames(global)) own[name] = true;
  own.__screenKeep = true;
  // A kept name reads and writes the cell's own binding (QuickJS refuses writes to a const),
  // so its closures and later cells share one value. The probe runs under a throwing stand-in,
  // so a name that is not the cell's binding reaches neither a getter nor an inherited property.
  define(global, '__screenKeep', { __proto__: null, value: (name, read, write) => {
    if (own[name] === true) return;
    const found = describe(global, name);
    const previous = found === undefined ? undefined : bare(found);
    if (previous && previous.configurable !== true) return;
    const absent = {};
    const refuse = () => { throw absent; };
    define(global, name, { __proto__: null, get: refuse, set: refuse, configurable: true });
    try { read(); } catch {
      delete global[name];
      if (previous) define(global, name, previous);
      return;
    }
    define(global, name, {
      __proto__: null, get: read, set: write, configurable: true, enumerable: true,
    });
  } });
}
