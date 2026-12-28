const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const path = require('node:path');

// Runs the settings page's engine choice against a stand-in page: the reason Claude cannot be
// used is shown only while Claude is the chosen or saved engine.
function render({ saved, chosen, available = false, problem = null, optedIn = false }) {
  const source = fs.readFileSync(path.join(__dirname, '../../ui/settings.js'), 'utf8');
  const start = source.indexOf('// A missing product gate');
  const code = source.slice(start, source.indexOf('// Describe the saved common shortcut', start));
  const nodes = new Map();
  const byId = id => {
    if (!nodes.has(id)) nodes.set(id, { id, value: '', hidden: false, textContent: '', title: '' });
    return nodes.get(id);
  };
  byId('engine').value = chosen;
  const button = engine => ({ dataset: { engine }, disabled: false, title: '', setAttribute() {} });
  const context = vm.createContext({
    byId,
    panel: { claude_product_available: available, claude_problem: problem, engine_busy: false,
      prefs: { Engine: saved, ClaudeDictation: { use_claude_login: optedIn } } },
    savedEngine: () => saved, engineButtons: ['local', 'api', 'codex', 'claude'].map(button),
    voiceBusy: null, choosingEngine: false, local: { ready: true },
    engineNames: { local: '本機 Whisper', api: '自訂服務', codex: 'Codex', claude: 'Claude' },
    showShortcutNote() {},
  });
  vm.runInContext(`${code}\nrenderEngineChoice();`, context);
  return byId('claude-reason');
}

test('the Claude reason stays hidden while another engine is chosen', () => {
  for (const engine of ['local', 'api', 'codex']) {
    const reason = render({ saved: engine, chosen: engine });
    assert.equal(reason.hidden, true, engine);
  }
});

test('the Claude reason shows once Claude is chosen or saved', () => {
  assert.equal(render({ saved: 'codex', chosen: 'claude' }).hidden, false);
  const saved = render({ saved: 'claude', chosen: 'claude' });
  assert.equal(saved.hidden, false);
  assert.match(saved.textContent, /^Claude：/);
});

test('nothing is shown when Claude is ready', () => {
  assert.equal(render({ saved: 'claude', chosen: 'claude', available: true, problem: null, optedIn: true }).hidden, true);
});

test('caption guidance follows the saved engine and never turns on streaming', () => {
  const source = fs.readFileSync(path.join(__dirname, '../../ui/settings.js'), 'utf8');
  const nodes = new Map();
  const byId = id => {
    if (!nodes.has(id)) nodes.set(id, { textContent: '', hidden: false });
    return nodes.get(id);
  };
  const prefs = { Engine: 'codex', StreamingAsr: false, FloatVisibility: 'brief' };
  const context = vm.createContext({ byId, panel: { prefs }, savedEngine: () => prefs.Engine });
  const start = source.indexOf('function showFloatPreview()');
  vm.runInContext(source.slice(start, source.indexOf("listen('voice'", start)), context);
  function note() {
    context.showFloatPreview();
    return byId('float-mode-note').textContent;
  }
  byId('float-mode').value = '0';
  note();
  assert.ok(byId('float-preview-caption').hidden);
  byId('float-mode').value = '1';
  assert.match(note(), /邊講邊出字/);
  assert.equal(prefs.StreamingAsr, false);
  prefs.StreamingAsr = true;
  assert.match(note(), /有即時稿/);
  for (const engine of ['local', 'api']) {
    prefs.Engine = engine;
    byId('engine').value = 'codex'; // A different choice is still waiting for its setup.
    assert.match(note(), /停止錄音後/);
  }
  prefs.FloatVisibility = 'hidden';
  assert.match(note(), /完全隱藏/);
  assert.equal(prefs.StreamingAsr, true);
});
