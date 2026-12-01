// PLAN-982 (`V-UI-CLI-WEB`): Real Vite dev server Playwright verifier for
// unmodified Vue projects (`002-counter`, `005-login`, `010-contact-form`).
//
// Usage: node plan982_vue_real_browser.mjs <002|005|010> <url>
import { pathToFileURL } from 'url';

const PW_CANDIDATES = [
  'd:/autostack/auto-lang/packages/auto-forge-ui/node_modules/playwright/index.mjs',
  'd:/autostack/auto-os-config/node_modules/playwright/index.mjs',
  'd:/autostack/auto-down/autodown/node_modules/playwright/index.mjs',
  'playwright',
];

async function resolvePlaywright() {
  for (const p of PW_CANDIDATES) {
    try {
      const target = p.includes(':') ? pathToFileURL(p).href : p;
      const mod = await import(target);
      return mod.chromium;
    } catch (_) {}
  }
  throw new Error('playwright not found in standard node_modules locations');
}

const kind = process.argv[2];
const url = process.argv[3];
if (!kind || !url) {
  console.error('usage: node plan982_vue_real_browser.mjs <002|005|010> <url>');
  process.exit(2);
}

const chromium = await resolvePlaywright();
let browser;
try {
  browser = await chromium.launch({ headless: true, channel: 'msedge' });
} catch (_) {
  try {
    browser = await chromium.launch({ headless: true, channel: 'chrome' });
  } catch (_) {
    browser = await chromium.launch({ headless: true });
  }
}

const page = await browser.newPage();
const pageErrors = [];
page.on('pageerror', (e) => pageErrors.push((e && e.stack) || String(e)));

await page.goto(url, { waitUntil: 'networkidle', timeout: 30000 });
await page.waitForSelector('#app button', { timeout: 15000 });

if (kind === '002') {
  const body = await page.textContent('body');
  if (!/Counter:\s*0/.test(body || '')) throw new Error(`002 initial text: ${body}`);
  await page.getByText('+', { exact: true }).click();
  if (!/Counter:\s*1\b/.test((await page.textContent('body')) || '')) throw new Error('002 after +');
  await page.getByText('-', { exact: true }).click();
  if (!/Counter:\s*0\b/.test((await page.textContent('body')) || '')) throw new Error('002 after -');
  await page.getByText('+', { exact: true }).click();
  await page.getByText('+', { exact: true }).click();
  if (!/Counter:\s*2\b/.test((await page.textContent('body')) || '')) throw new Error('002 after ++');
} else if (kind === '005') {
  const errCount = async () => {
    const t = await page.evaluate(() => document.body.innerText);
    return (t.match(/is required/g) || []).length;
  };
  if ((await errCount()) !== 0) throw new Error('005 expected 0 errors initially');
  await page.click('button:text-is("Sign In")');
  if ((await errCount()) !== 2) throw new Error(`005 empty submit expected 2 errors, got ${await errCount()}`);
  await page.locator('input').first().fill('a@b.c');
  if ((await errCount()) !== 1) throw new Error(`005 after email expected 1 error, got ${await errCount()}`);
  await page.locator('input[type="password"]').fill('secret');
  if ((await errCount()) !== 0) throw new Error(`005 after password expected 0 errors, got ${await errCount()}`);
  for (const label of ['Auto', 'Solarized', '切换明暗']) {
    await page.click(`button:text-is("${label}")`);
  }
  await page.click('button:text-is("Sign In")');
  if ((await errCount()) !== 0) throw new Error('005 filled submit expected 0 errors');
} else if (kind === '010') {
  const hidden = (await page.locator('text=Thank you! Your message has been sent.').count()) === 0;
  if (!hidden) throw new Error('010 feedback should be hidden initially');
  const faqText = await page.evaluate(() => document.body.innerText);
  if (!faqText.includes('What are your business hours?') || !faqText.includes('How long does it take to get a response?')) {
    throw new Error(`010 expected FAQ items rendered via v-for, got: ${faqText}`);
  }
  await page.fill('#app input[placeholder="Your name"]', 'Ada Lovelace');
  await page.fill('#app input[placeholder="you@example.com"]', 'ada@example.com');
  await page.fill('#app textarea', 'Hello from PLAN-982 Web CLI verification.');
  await page.click('button:text-is("Send Message")');
  await page.waitForSelector('text=Thank you! Your message has been sent.', { timeout: 5000 });
} else {
  throw new Error(`unknown scenario kind: ${kind}`);
}

if (pageErrors.length) {
  throw new Error(`page errors (${kind}): ${pageErrors.join(' | ')}`);
}
console.log(`P982-VUE-BROWSER-OK ${kind} zero page errors`);
await browser.close();
