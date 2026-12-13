import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import { test } from 'node:test';

test('the desktop bridge allows every request used by the UI', () => {
  const bridge = readFileSync(new URL('../src-tauri/src/main.rs', import.meta.url), 'utf8');
  const allowlist = bridge.match(/if !\[([\s\S]*?)\]\s*\.contains\(&route\)/);
  assert.ok(allowlist, 'desktop request allowlist exists');
  const allowed = new Set([...allowlist[1].matchAll(/"([^"]+)"/g)].map(match => match[1]));
  const routes = new Set();
  for (const file of readdirSync(new URL('.', import.meta.url)).filter(file => /\.tsx?$/.test(file))) {
    const source = readFileSync(new URL(file, import.meta.url), 'utf8');
    for (const match of source.matchAll(/\brequest(?:<[^;\n]*?>)?\(\s*['"]([^'"]+)['"]/g)) routes.add(match[1]);
  }
  assert.ok(routes.has('record_threshold'), 'includes live detection setting requests');
  for (const route of routes) assert.ok(allowed.has(route), `${route} must pass through the desktop bridge`);
});
