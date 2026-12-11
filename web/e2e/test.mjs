// Loads the built site and checks the start screen renders and the WASM boots.
import { harness } from './harness.mjs';
import fs from 'node:fs';
import path from 'node:path';

const ok = (m) => console.log('  ✓ ' + m);
const fail = (m) => { console.error('  ✗ ' + m); process.exitCode = 1; };

async function main() {
  if (!fs.existsSync('dist/pkg')) {
    fail('dist/pkg missing — run `npm run build` first');
    return;
  }
  const { page, url, close } = await harness();

  await page.goto(url, { waitUntil: 'load' });
  // The start card headline should appear once the WASM module initialises.
  await page.waitForSelector('h1', { timeout: 15000 });
  const h1 = await page.locator('h1').textContent();
  if (/Super Nintendo emulator in your browser/.test(h1 ?? '')) {
    ok('start screen rendered');
  } else {
    fail(`unexpected h1: ${h1}`);
  }

  // No crash toasts.
  const bad = await page.locator('.toast.bad').count();
  if (bad === 0) ok('no error toasts on boot');

  // If a test ROM exists, drop it and confirm the game starts (toolbar appears).
  const romPath = path.resolve('test-assets/test.sfc');
  if (fs.existsSync(romPath)) {
    await page.setInputFiles('#game-input', romPath);
    await page.waitForSelector('#toolbar:not(.hidden)', { timeout: 20000 });
    await page.waitForFunction(() => document.getElementById('fps')?.textContent?.length > 0, { timeout: 20000 });
    ok('test ROM booted and is running');
  } else {
    console.log('  – no test-assets/test.sfc; skipping ROM boot check');
  }

  await close();
}

main().catch((e) => { console.error(e); process.exitCode = 1; });
