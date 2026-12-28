const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const path = require('node:path');

// Runs the settings page's collect(), store() and followScript() against a stand-in page and a stand-in
// registry, where the Zhuyin status bar can change 輸出文字 while the page stays open.
function page(registry) {
  const source = fs.readFileSync(path.join(__dirname, '../../ui/settings.js'), 'utf8');
  const slice = (start, end) => source.slice(source.indexOf(start), source.indexOf(end, source.indexOf(start)));
  const nodes = new Map();
  const byId = id => {
    if (!nodes.has(id)) nodes.set(id, { id, value: '', checked: false, disabled: false, type: 'select-one', textContent: '', indeterminate: false });
    return nodes.get(id);
  };
  const shown = { 'key-layout': '0', segment: '0', 'candidate-size': '24', 'line-size': '44', 'text-size': '20',
    appearance: '0', accent: '0', delivery: '0', 'float-visibility': 'brief', 'float-mode': '0', hold: '0',
    script: registry.simplified ? '1' : '0', engine: 'codex', 'status-hint': '1' };
  for (const [id, value] of Object.entries(shown)) byId(id).value = value;
  byId('startup').type = 'checkbox';
  const saves = [];
  const save = ({ zhuyin, simplified }) => {
    if (registry.refuse) throw new Error('refused');
    saves.push(simplified);
    if (simplified != null) registry.simplified = simplified;
    return { file_verified: true, unconfirmed: [], startup: false, simplified: registry.simplified,
      zhuyin: [zhuyin.layout, Number(zhuyin.staged), zhuyin.candidate_size, zhuyin.line_size, 1] };
  };
  const context = vm.createContext({
    byId, panel: { prefs: { Engine: 'codex' }, platform: 'windows' }, engineWaiting: '',
    invoke: async (name, args) => name === 'save_settings' ? save(args) : name === 'output_script' ? registry.simplified : null,
    readHotkey: () => ({ Modifiers: 0, Key: 0 }), missingMicrophone: null, savedEngine: () => 'codex',
    onMac: () => false, showEngine() {}, showFloatPreview() {}, say() {}, engineNotes: { codex: () => '' }, engineNames: {},
  });
  vm.runInContext(`
    const engineIds = ['engine', 'api-url', 'api-model', 'api-key'];
    const valueOf = control => control.type === 'checkbox' ? control.checked : control.value;
    const accepted = new Map();
    let storing = Promise.resolve();
    ${slice('function collect(', '\n// Recognition engine')}
    ${slice('function followScript()', "\nbyId('api-key')")}
    for (const id of ['line-size', 'script']) accepted.set(id, byId(id).value);
  `, context);
  return {
    change(id, value) { byId(id).value = value; return vm.runInContext(`store(byId(${JSON.stringify(id)}))`, context); },
    focus: () => vm.runInContext('followScript()', context),
    shown: id => byId(id).value,
    saves,
  };
}

test('another choice keeps the script the status bar chose, and the page follows it', async () => {
  const registry = { simplified: false };
  const p = page(registry);
  registry.simplified = true;
  await p.change('line-size', '52');
  assert.equal(p.saves.at(-1), null);
  assert.equal(registry.simplified, true);
  assert.equal(p.shown('script'), '1');
});

test('returning to an open page shows the script the status bar chose', async () => {
  const registry = { simplified: false };
  const p = page(registry);
  registry.simplified = true;
  await p.focus();
  assert.equal(p.shown('script'), '1');
  registry.simplified = false;
  await p.focus();
  assert.equal(p.shown('script'), '0');
});

test('the script itself is still stored from the page', async () => {
  const registry = { simplified: false };
  const p = page(registry);
  const returning = p.focus(); // clicking the page back to the front and choosing at once
  await p.change('script', '1');
  await returning;
  assert.equal(registry.simplified, true);
  assert.equal(p.shown('script'), '1');
  await p.change('script', '0');
  assert.equal(registry.simplified, false);
  assert.equal(p.shown('script'), '0');
});

test('a refused change goes back to the script in use', async () => {
  const registry = { simplified: false };
  const p = page(registry);
  registry.simplified = true;
  await p.focus();
  registry.refuse = true;
  await p.change('script', '0');
  assert.equal(p.shown('script'), '1');
});
