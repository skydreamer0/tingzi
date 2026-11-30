// Run with Node 20+: node app/qa/settings-engine-smoke.mjs <Chrome or Edge executable>
// This is a real settings-page DOM test with fake Tauri IPC, not audio or live service testing.
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';

const [browser] = process.argv.slice(2);
if (!browser) throw Error('Supply a Chromium-based browser executable.');

const actual = readFileSync(new URL('../ui/settings.html', import.meta.url), 'utf8');
const scratch = mkdtempSync(join(tmpdir(), 'tingzi-engine-ui-'));
const injected = String.raw;
const preload = injected`
const calls = [];
const voice = {};
let reject = false, pending, defer = false;
const seed = {
  prefs: { Engine: 'local', Hotkey: { Modifiers: 3, Key: 82 }, MicrophoneName: null, StreamingAsr: true,
    TextSize: 20, Appearance: 0, ApiUrl: 'http://localhost', ApiModel: 'test' },
  zhuyin: { layout: 1, staged: false, candidate_size: 24, line_size: 44 },
  shortcut_bound: true, startup: false, has_word_list: true, has_keyboard: true,
  microphones: [], has_learning: false, platform: 'windows',
  modifier_keys: ['Ctrl','Alt','Shift','Win'], look: {appearance: 0},
  engine_busy: false, claude_problem: 'Claude 尚未接通'
};
window.__TAURI__ = {
  core: { async invoke(name, args) {
    calls.push([name, args]);
    if (name === 'load_settings') return structuredClone(seed);
    if (name === 'local_state') return { ready: true, updates: [], files: ['ggml-base.bin'], models: [] };
    if (name === 'update_state') return { current: 'test' };
    if (name === 'take_welcome' || name === 'take_report') return false;
    if (name === 'save_settings') { seed.prefs = args.prefs; seed.zhuyin = args.zhuyin; return; }
    if (name === 'choose_engine') {
      if (defer) await new Promise(resolve => pending = resolve);
      if (args.engine === 'claude' && reject) throw 'Claude 尚未接通';
      seed.prefs = { ...seed.prefs, Engine: args.engine, Online: args.engine === 'codex' };
      return seed.prefs;
    }
    throw Error('unexpected IPC app call: '+name);
  }},
  event: { async listen(type, fn) { voice[type] = state => fn({ payload: { state } }); } },
};
`;
const verify = injected`
(async () => {
  const output = document.querySelector('#smoke');
  let passes = 0;
  const check = (ok, message) => { if (!ok) throw Error(message); ++passes; };
  const engine = name => document.querySelector('[data-engine="'+name+'"]');
  const node = id => document.getElementById(id);
  const choose = () => calls.filter(([name]) => name === 'choose_engine').map(([,args]) => args.engine);
  const active = name => engine(name).getAttribute('aria-pressed') === 'true';
  const flush = async () => { await storing; await Promise.resolve(); };
  try {
    await new Promise(r => setTimeout(r, 10));
    check(engine('claude').textContent === 'Claude' && engine('claude').disabled, 'blocked Claude label and affordance');
    engine('claude').click();
    check(choose().length === 0 && active('local') && !node('local-model-row').hidden, 'blocked click must not invoke IPC or change engine');
    check(!node('claude-reason').hidden && node('claude-reason').textContent === seed.claude_problem, 'Rust reason visible');
    delete panel.claude_problem;
    renderEngineChoice();
    check(engine('claude').disabled && !node('claude-reason').hidden, 'missing capability must fail closed');
    panel.prefs = { ...panel.prefs, Engine: 'claude' };
    node('engine').value = 'claude';
    showEngine();
    check(active('claude') && node('engine-current').textContent.startsWith('已儲存：') && node('engine-note').textContent === '', 'saved unavailable Claude distinct from working provider');
    check(['local','codex','api'].every(name => !engine(name).disabled), 'must permit manual selection of other providers');
    engine('codex').click();
    await flush();
    check(active('codex') && node('streaming-asr').checked && !node('streaming-asr').disabled, 'Codex and its streaming preference preserved');
    voice.voice('recording');
    check(engineButtons.every(b => b.disabled), 'all switching disabled during recording');
    voice.voice('working');
    check(engineButtons.every(b => b.disabled), 'all switching disabled during recognition');
    voice.voice('idle');
    check(!engine('codex').disabled && engine('claude').disabled, 'cancellation resumes switching with same availability');
    engine('api').click();
    await flush();
    check(active('api') && !node('api-key-row').hidden && node('streaming-asr').disabled, 'custom service retains its fields and no Codex streaming control');
    engine('local').click();
    await flush();
    check(active('local') && !node('local-model-row').hidden && node('api-key-row').hidden, 'Whisper keeps model field and hides API settings');
    check(node('key-layout').value === '1' && node('candidate-size').value === '24', 'Zhuyin settings intact');
    panel.claude_problem = null;
    showEngine();
    check(!engine('claude').disabled && node('claude-reason').hidden, 'only explicit ready permits selection');
    defer = true;
    engine('claude').click();
    await Promise.resolve();
    check(engineButtons.every(b => b.disabled) && active('local'), 'serializing choose leaves preceding provider as active until accepted');
    pending();
    await flush();
    check(active('claude') && seed.prefs.Engine === 'claude' && !seed.prefs.Online && node('engine-note').textContent.includes('Claude'), 'verified readiness allows normal saving');
    defer = false;
    engine('local').click();
    await flush();
    reject = true;
    engine('claude').click();
    await flush();
    check(active('local') && node('engine').value === 'local' && seed.prefs.Engine === 'local' && node('status').textContent === 'Claude 尚未接通', 'backend rejection restores existing UI choice, no fallback action');
    check(choose().join(',') === 'codex,api,local,claude,local,claude', 'exact choice IPC order; no recording, service or terminal calls');
    output.textContent = 'PASS ' + passes;
  } catch (error) { output.textContent = 'FAIL ' + error.message; }
})();
`;

const page = join(scratch, 'settings-engine-ui-smoke.html');
const base = new URL('../ui/', import.meta.url).href;
const settings = actual
  .replace('<head>', '<head><base href="' + base + '"><script>' + preload + '</script>')
  .replace('</body>', '<pre id="smoke">NOT_RUN</pre><script>' + verify + '</script></body>');
writeFileSync(page, settings);
const run = spawnSync(browser, [
  '--headless=new', '--disable-background-networking', '--no-first-run', '--no-default-browser-check',
  '--disable-component-update', '--disable-sync', '--user-data-dir=' + join(scratch, 'profile'),
  '--allow-file-access-from-files', '--virtual-time-budget=1500', '--dump-dom', pathToFileURL(page).href,
], { encoding: 'utf8', windowsHide: true, timeout: 30000, maxBuffer: 4 * 1024 * 1024 });
if (run.error) throw run.error;
const result = run.stdout.match(/<pre id="smoke">([^<]+)<\/pre>/)?.[1];
if (run.status !== 0 || !result?.startsWith('PASS ')) {
  throw Error('Settings DOM smoke: ' + (result || 'missing') + '; Chromium exit ' + run.status
    + (run.status ? '; ' + run.stderr.slice(-500) : ''));
}
console.log('Settings DOM smoke: ' + result);
