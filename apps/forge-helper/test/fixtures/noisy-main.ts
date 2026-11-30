// Exercise the production entry's stdout reservation with simulated third-party noise.
await import("../../src/main.ts");
console.log("console noise");
process.stdout.write("stdout noise\n");
