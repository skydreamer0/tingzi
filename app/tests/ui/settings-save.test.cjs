const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const path = require('node:path');

// Runs the settings page's collect() and store() against a stand-in page and a stand-in registry,
// where the taskbar indicator can change the status hint while the page stays open.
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
    script: '0', engine: 'codex', 'status-hint': String(registry.StatusBar) };
  for (const [id, value] of Object.entries(shown)) byId(id).value = value;
  byId('startup').type = 'checkbox';
  const saves = [];
  const save = ({ zhuyin }) => {
    if (registry.refuse) throw new Error('拒絕儲存');
    saves.push(structuredClone(zhuyin));
    if (zhuyin.status_hint != null) registry.StatusBar = zhuyin.status_hint;
    return { file_verified: true, unconfirmed: [], startup: false,
      zhuyin: [zhuyin.layout, Number(zhuyin.staged), zhuyin.candidate_size, zhuyin.line_size, registry.StatusBar] };
  };
  const context = vm.createContext({
    byId, saves, structuredClone, panel: { prefs: { Engine: 'codex' }, platform: 'windows' }, engineWaiting: '',
    invoke: async (name, args) => name === 'save_settings' ? save(args) : null,
    readHotkey: () => ({ Modifiers: 0, Key: 0 }), missingMicrophone: null, savedEngine: () => 'codex',
    onMac: () => false, showEngine() {}, say() {}, engineNotes: { codex: () => '' }, engineNames: {},
  });
  vm.runInContext(`
    const engineIds = ['engine', 'api-url', 'api-model', 'api-key'];
    const valueOf = control => control.type === 'checkbox' ? control.checked : control.value;
    const accepted = new Map();
    let storing = Promise.resolve();
    ${slice('function showFloatPreview()', "listen('voice'")}
    ${slice('function collect(', '\n// Recognition engine')}
    ${slice('function store(control)', "\nbyId('api-key')")}
    for (const id of ['key-layout', 'line-size', 'status-hint', 'float-mode']) accepted.set(id, byId(id).value);
  `, context);
  return {
    change(id, value) { byId(id).value = value; return vm.runInContext(`store(byId(${JSON.stringify(id)}))`, context); },
    shown: id => byId(id).value,
    preview() { context.showFloatPreview(); return byId('float-preview-caption'); },
    saves,
  };
}

test('another choice does not write back the hint the page read when it opened', async () => {
  const registry = { StatusBar: 2 };
  const p = page(registry);
  registry.StatusBar = 0; // 隱藏, chosen from the taskbar indicator while the page is open
  await p.change('line-size', '52');
  assert.equal(registry.StatusBar, 0);
  assert.equal(p.saves.at(-1).status_hint, null);
  assert.equal(p.shown('status-hint'), '0'); // the page follows what is stored
  await p.change('key-layout', '1');
  assert.equal(registry.StatusBar, 0);
});

test('a rejected caption choice restores its preview as well as the selector', async () => {
  const p = page({ StatusBar: 1, refuse: true });
  const saved = p.change('float-mode', '1');
  const example = p.preview();
  assert.equal(example.hidden, false);
  await saved;
  assert.equal(p.shown('float-mode'), '0');
  assert.equal(example.hidden, true);
});

test('the hint itself is still stored from the page', async () => {
  const registry = { StatusBar: 2 };
  const p = page(registry);
  await p.change('status-hint', '1');
  assert.equal(registry.StatusBar, 1);
  assert.equal(p.saves.at(-1).status_hint, 1);
  registry.StatusBar = 2;
  await p.change('status-hint', '0');
  assert.equal(registry.StatusBar, 0);
});

test('a stored value the page has no option for shows as the status bar, as the text service reads it', async () => {
  const registry = { StatusBar: 2 };
  const p = page(registry);
  registry.StatusBar = 7;
  await p.change('line-size', '36');
  assert.equal(registry.StatusBar, 7);
  assert.equal(p.shown('status-hint'), '1');
});

test('the update panel distinguishes no result, a previous check and a new release', () => {
  const source = fs.readFileSync(path.join(__dirname, '../../ui/settings.js'), 'utf8');
  const nodes = new Map();
  function byId(id) {
    if (!nodes.has(id)) nodes.set(id, {});
    return nodes.get(id);
  }
  const context = vm.createContext({ byId });
  vm.runInContext(source.slice(source.indexOf('let update = null;'), source.indexOf("byId('update-check').addEventListener")), context);
  context.showUpdate({ current: '1.0', checked: 0, offered: null });
  assert.doesNotMatch(byId('update-title').textContent, /最新版/);
  assert.equal(byId('update-install').hidden, true);
  context.showUpdate({ current: '1.0', checked: 100, offered: null });
  assert.match(byId('update-title').textContent, /依上次檢查結果/);
  assert.doesNotMatch(byId('update-title').textContent, /已是最新版/);
  assert.match(byId('update-note').textContent, /1\.0/);
  context.showUpdate({ current: '1.0', checked: 200, offered: { version: 'v1.1' } });
  assert.equal(byId('update-title').textContent, '有新版 1.1');
  assert.equal(byId('update-install').textContent, '開啟下載頁');
  assert.equal(byId('update-install').hidden, false);
});

test('a refused shortcut change leaves the settings page out of key capture', async () => {
  const source = fs.readFileSync(path.join(__dirname, '../../ui/settings.js'), 'utf8');
  let action, message;
  const control = { addEventListener: (_, callback) => { action = callback; } };
  const context = vm.createContext({
    listening: false, byId: () => control, say: text => { message = text; },
    invoke: async () => { throw '請先放開錄音快捷鍵。'; },
  });
  vm.runInContext(source.slice(source.indexOf("byId('hotkey-change').addEventListener"),
    source.indexOf("byId('hotkey-off').addEventListener")), context);
  await action();
  assert.equal(context.listening, false);
  assert.match(message, /放開/);
});

test('disabling a shortcut while choosing it ends capture before another key can be saved', async () => {
  const source = fs.readFileSync(path.join(__dirname, '../../ui/settings.js'), 'utf8');
  const calls = [];
  let click;
  const context = vm.createContext({
    listening: true, storing: Promise.resolve(), readHotkey: () => ({ Modifiers: 3 }),
    byId: () => ({ addEventListener: (_, action) => { click = action; } }),
    saveHotkey: (_, key) => calls.push(key), showHotkey() {},
    stopListening: () => { context.listening = false; calls.push('stop'); },
  });
  vm.runInContext(source.slice(source.indexOf("byId('hotkey-off').addEventListener"),
    source.indexOf('// Microphone test')), context);
  await click();
  assert.deepEqual(calls, [0, 'stop']);
  assert.equal(context.listening, false);
});
