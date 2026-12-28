/** The real pack worker, with a fault put in before it starts. */
export function faultyOfficePackWorker(fault: string): () => Worker {
  const script = (source: string) => URL.createObjectURL(new Blob([source], { type: "text/javascript" }));
  // Not written as new URL("...", import.meta.url): Vite would turn that into a file address instead of the script.
  const worker = import.meta.url.replace(/test\/[^/]*$/, "office-pack/officePack.worker.ts?worker_file&type=module");
  // A script from a blob has no address of its own that a path could be resolved against.
  const paths = `const { fetch } = self; self.fetch = (path, init) => fetch(new URL(path, "${location.origin}"), init);`;
  const source = script(`import "${script(paths + fault)}"; import "${worker}";`);
  return () => new Worker(source, { type: "module" });
}

/** A write that leaves wrong bytes and never returns: no timer of the worker can run any more. */
export const BLOCKED_WRITE = `
  const { write } = FileSystemSyncAccessHandle.prototype;
  FileSystemSyncAccessHandle.prototype.write = function (bytes, options) {
    if (bytes.length === 0) return write.call(this, bytes, options);
    write.call(this, new Uint8Array(1000).fill(7), { at: 0 });
    for (;;);
  };`;
