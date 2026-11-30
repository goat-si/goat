// Adapted from apps/desktop/src/tray/trayIcons.test.ts @ 916b5ccc1b2.
import { it } from 'node:test';
import assert from 'node:assert/strict';
import { drawActivityDot } from './trayIcons.ts';
it('draws a dot and clears its ring without mutating the original', () => {
  const pixels = new Uint8Array(20 * 20 * 4).fill(255);
  const result = drawActivityDot({width: 20, height: 20, pixels}, [1, 2, 3]);
  assert.deepEqual([...result.pixels.slice((15 * 20 + 15) * 4, (15 * 20 + 15) * 4 + 4)], [1, 2, 3, 255]);
  assert.deepEqual([...result.pixels.slice((15 * 20 + 10) * 4, (15 * 20 + 10) * 4 + 4)], [0, 0, 0, 0]);
  assert.equal(pixels[0], 255);
});

it('preserves the template flag on a dotted image and rejects malformed bitmaps', async () => {
  const { withActivityDot } = await import('./trayIcons.ts');
  let template = false;
  const output = {addRepresentation: () => {}, setTemplateImage: (value: boolean) => {template = value;}};
  const image = {getScaleFactors: () => [1], getSize: () => ({width: 2, height: 2}), toBitmap: () => Buffer.alloc(16)};
  const factory = {createEmpty: () => output, createFromBitmap: () => ({toDataURL: () => 'data:'})};
  withActivityDot(factory as never, image as never, [0, 0, 0], true);
  assert.strictEqual(template, true);
  assert.throws(() => withActivityDot(factory as never, {...image, toBitmap: () => Buffer.alloc(1)} as never, [0, 0, 0], false), /bitmap/);
});
