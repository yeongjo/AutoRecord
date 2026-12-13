import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';
import { transformSync } from 'esbuild';

const code = transformSync(readFileSync(new URL('./microphone.ts', import.meta.url), 'utf8').replace('export async function', 'async function'), { loader: 'ts' }).code;
test('microphone buffer keeps the latest twelve seconds and closes tracks and context once', async () => {
  let processor, stopped = 0, closed = 0;
  const node = () => ({ connect() {}, disconnect() {} });
  class AudioContext {
    sampleRate = 2; destination = {};
    createMediaStreamSource() { return node(); }
    createScriptProcessor() { return processor = node(); }
    createGain() { return { ...node(), gain: { value: 1 } }; }
    async resume() {}
    async close() { closed++; }
  }
  const context = vm.createContext({ AudioContext, navigator: { mediaDevices: { getUserMedia: async () => ({ getTracks: () => [{ stop: () => stopped++ }] }) } } });
  vm.runInContext(code, context);
  const microphone = await vm.runInContext('openMicrophone()', context);
  assert.equal(microphone.level(), -60);
  processor.onaudioprocess({ inputBuffer: { getChannelData: () => Array.from({ length: 32 }, (_, i) => i) } });
  assert.deepEqual(Array.from(microphone.read().samples), Array.from({ length: 24 }, (_, i) => i + 8));
  processor.onaudioprocess({ inputBuffer: { getChannelData: () => [0.1, -0.1] } });
  assert.ok(Math.abs(microphone.level() + 20) < 0.001);
  processor.onaudioprocess({ inputBuffer: { getChannelData: () => [0, 0] } });
  assert.equal(microphone.level(), -60);
  microphone.close(); microphone.close();
  assert.equal(stopped, 1); assert.equal(closed, 1); assert.equal(processor.onaudioprocess, null);
});
