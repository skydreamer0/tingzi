import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';

// Run the real product page in a fresh browser profile with test-only Tauri IPC.
export function runDomSmoke(file, label, preload, verify, { reducedMotion } = {}) {
  const [browser] = process.argv.slice(2);
  if (!browser) throw Error('Supply a Chromium-based browser executable.');
  const base = new URL('../ui/', import.meta.url);
  const actual = readFileSync(new URL(file, base), 'utf8');
  const scratch = mkdtempSync(join(tmpdir(), 'tingzi-dom-'));
  const page = join(scratch, 'fixture.html');
  writeFileSync(page, actual
    .replace('<head>', '<head><base href="' + base.href + '"><script>' + preload + '</script>')
    .replace('</body>', '<pre id="smoke">NOT_RUN</pre><script>' + verify + '</script></body>'));
  const run = spawnSync(browser, [
    '--headless=new', '--disable-background-networking', '--no-first-run', '--no-default-browser-check',
    ...(reducedMotion === undefined ? [] : [reducedMotion
      ? '--force-prefers-reduced-motion' : '--force-prefers-no-reduced-motion']),
    '--disable-component-update', '--disable-sync', '--user-data-dir=' + join(scratch, 'profile'),
    '--allow-file-access-from-files', '--virtual-time-budget=1500', '--dump-dom', pathToFileURL(page).href,
  ], { encoding: 'utf8', windowsHide: true, timeout: 30000, maxBuffer: 4 * 1024 * 1024 });
  if (run.error) throw run.error;
  const result = run.stdout.match(/<pre id="smoke">([^<]+)<\/pre>/)?.[1];
  if (run.status !== 0 || !result?.startsWith('PASS ')) {
    throw Error(label + ' DOM smoke: ' + (result || 'missing') + '; Chromium exit ' + run.status
      + (run.status ? '; ' + run.stderr.slice(-500) : ''));
  }
  console.log(label + ' DOM smoke: ' + result);
}
