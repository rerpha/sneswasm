// E2E harness: serves dist/ and drives a headless Chromium via playwright-core.
import { serve } from '../../tools/serve.mjs';

export async function harness({ port = 0 } = {}) {
  const { chromium } = await import('playwright-core');
  const server = await serve('dist', port);
  const url = `http://localhost:${server.address().port}`;
  const browser = await chromium.launch({ headless: true });
  const page = await browser.newPage();
  page.on('console', (m) => { if (m.type() === 'error') console.error('console:', m.text()); });
  page.on('pageerror', (e) => console.error('pageerror:', e.message));
  const close = async () => { await browser.close(); server.close(); };
  return { browser, page, url, close };
}
