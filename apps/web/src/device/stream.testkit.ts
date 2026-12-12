// Shared AVCC fixtures for the web device stream tests (stream.test.ts, stream.recovery.test.ts).

export function packAvcc(chunks: ReadonlyArray<{ type: 1 | 2 | 3; payload: Uint8Array }>): Uint8Array {
  const total = chunks.reduce((sum, c) => sum + 5 + c.payload.byteLength, 0);
  const out = new Uint8Array(total);
  const view = new DataView(out.buffer);
  let offset = 0;
  for (const chunk of chunks) {
    view.setUint32(offset, 1 + chunk.payload.byteLength, false);
    out[offset + 4] = chunk.type;
    out.set(chunk.payload, offset + 5);
    offset += 5 + chunk.payload.byteLength;
  }
  return out;
}

export function avccStreamResponse(payloads: ReadonlyArray<Uint8Array>, hangAfter = true): Response {
  let index = 0;
  const body = new ReadableStream<Uint8Array>({
    pull(controller) {
      const payload = payloads[index];
      if (payload !== undefined) {
        index++;
        controller.enqueue(payload);
        return;
      }
      if (!hangAfter) controller.close();
    },
  });
  return new Response(body, { status: 200 });
}
