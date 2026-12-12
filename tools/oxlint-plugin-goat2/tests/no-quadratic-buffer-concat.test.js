// @ts-check
import rule from "../src/rules/no-quadratic-buffer-concat.js";
import { code, ruleTester } from "./helpers.js";

const file = "apps/desktop/src/streams/collect.ts";
const bytes = (/** @type {string} */ name, /** @type {string} */ how) => ({ messageId: "quadraticBytes", data: { name, how } });
const text = (/** @type {string} */ name) => ({ messageId: "quadraticString", data: { name } });

ruleTester().run("no-quadratic-buffer-concat", rule, {
  valid: [
    {
      name: "chunks collected and joined once",
      filename: file,
      code: code(
        "const parts = [];",
        "for await (const chunk of stream) parts.push(chunk);",
        "const all = Buffer.concat(parts);",
      ),
    },
    {
      name: "an accumulator declared inside the loop starts fresh each pass",
      filename: file,
      code: code("for (const chunk of chunks) {", "  let acc = Buffer.alloc(0);", "  acc = Buffer.concat([acc, chunk]);", "  send(acc);", "}"),
    },
    { filename: file, code: "for (const chunk of chunks) send(Buffer.concat([header, chunk]));" },
    { filename: file, code: code("let acc = Buffer.alloc(0);", "acc = Buffer.concat([acc, tail]);") },
    {
      name: "a line splitter drains what it appends",
      filename: file,
      code: code(
        "let pending = \"\";",
        "stream.on(\"data\", (chunk) => {",
        "  pending += chunk.toString(\"utf8\");",
        "  const lines = pending.split(\"\\n\");",
        "  pending = lines.pop() ?? \"\";",
        "  lines.forEach(handle);",
        "});",
      ),
    },
    {
      name: "a bounded carry window",
      filename: file,
      code: code(
        "let carry = Buffer.alloc(0);",
        "for (;;) {",
        "  const chunk = await next();",
        "  if (!chunk) break;",
        "  const window = Buffer.concat([carry, chunk]);",
        "  carry = window.subarray(window.length - 16);",
        "}",
      ),
    },
    {
      name: "a per-message accumulator reset after each message",
      filename: file,
      code: code(
        "let message = \"\";",
        "for await (const chunk of stream) {",
        "  message += decoder.decode(chunk, { stream: true });",
        "  if (message.endsWith(\"\\n\\n\")) {",
        "    handle(message);",
        "    message = \"\";",
        "  }",
        "}",
      ),
    },
    { filename: file, code: code("let total = 0;", "for await (const chunk of stream) total += chunk.length;") },
    { filename: file, code: code("let total;", "for await (const part of stream) total += part.length;") },
    { filename: file, code: code("let line = \"\";", "for (const name of names) line += name;") },
    { filename: "apps/desktop/src/streams/collect.test.ts", code: code("let acc = Buffer.alloc(0);", "for await (const chunk of s) acc = Buffer.concat([acc, chunk]);") },
  ],
  invalid: [
    {
      filename: file,
      code: code("let acc = Buffer.alloc(0);", "for await (const chunk of stream) {", "  acc = Buffer.concat([acc, chunk]);", "}"),
      errors: [bytes("acc", "Buffer.concat([…])")],
    },
    {
      filename: file,
      code: code(
        "let body = Buffer.alloc(0);",
        "request.on(\"data\", (chunk) => {",
        "  body = Buffer.concat([body, chunk]);",
        "});",
      ),
      errors: [bytes("body", "Buffer.concat([…])")],
    },
    {
      filename: file,
      code: code(
        "let data = Buffer.alloc(0);",
        "do {",
        "  const chunk = read();",
        "  data = Buffer.concat([data, chunk], data.length + chunk.length);",
        "} while (more());",
      ),
      errors: [bytes("data", "Buffer.concat([…])")],
    },
    {
      name: "a typed array regrown by its own length",
      filename: file,
      code: code(
        "let buffer = new Uint8Array(0);",
        "while (true) {",
        "  const { value, done } = await reader.read();",
        "  if (done) break;",
        "  const next = new Uint8Array(buffer.length + value.length);",
        "  next.set(buffer);",
        "  next.set(value, buffer.length);",
        "  buffer = next;",
        "}",
      ),
      errors: [bytes("buffer", "new Uint8Array(buffer.length + …)")],
    },
    {
      filename: file,
      code: code(
        "let joined = Buffer.alloc(0);",
        "for (const chunk of chunks) {",
        "  const next = Buffer.alloc(joined.byteLength + chunk.byteLength);",
        "  joined.copy(next);",
        "  chunk.copy(next, joined.byteLength);",
        "  joined = next;",
        "}",
      ),
      errors: [bytes("joined", "Buffer.alloc(joined.byteLength + …)")],
    },
    {
      filename: file,
      code: code(
        "class Collector {",
        "  buffer = Buffer.alloc(0);",
        "  attach(stream) {",
        "    stream.on(\"data\", (chunk) => {",
        "      this.buffer = Buffer.concat([this.buffer, chunk]);",
        "    });",
        "  }",
        "}",
      ),
      errors: [bytes("this.buffer", "Buffer.concat([…])")],
    },
    {
      filename: file,
      name: "the value a for-await loop receives",
      code: code("let text = \"\";", "for await (const part of stream) text += part;"),
      errors: [text("text")],
    },
    {
      name: "an accumulator declared without a value",
      filename: file,
      code: code("let text;", "for await (const part of stream) text += part;"),
      errors: [text("text")],
    },
    {
      name: "a prepend",
      filename: file,
      code: code("let reversed = \"\";", "stream.on(\"data\", (data) => {", "  reversed = data.toString() + reversed;", "});"),
      errors: [text("reversed")],
    },
    {
      name: "String() and a template literal around the chunk",
      filename: file,
      code: code(
        "let stdout = \"\";",
        "let stderr = \"\";",
        "child.stdout.on(\"data\", (data) => (stdout += String(data)));",
        "child.stderr.on(\"data\", (data) => { stderr += `${data}`; });",
      ),
      errors: [text("stdout"), text("stderr")],
    },
    {
      filename: file,
      code: code(
        "let text = \"\";",
        "while (true) {",
        "  const { value, done } = await reader.read();",
        "  if (done) break;",
        "  text += decoder.decode(value, { stream: true });",
        "}",
      ),
      errors: [text("text")],
    },
    {
      filename: file,
      code: code("let out = \"\";", "child.stdout.on(\"data\", (data) => {", "  out = out + data.toString();", "});"),
      errors: [text("out")],
    },
    {
      filename: file,
      code: code("let joined = \"\";", "for (const chunk of chunks) joined += chunk;"),
      errors: [text("joined")],
    },
  ],
});
