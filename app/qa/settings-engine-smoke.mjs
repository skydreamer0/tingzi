// Run with Node 20+: node app/qa/settings-engine-smoke.mjs <Chrome or Edge executable>
// This is a real settings-page DOM test with fake Tauri IPC, not audio or live service testing.
import { runDomSmoke } from './run-dom-smoke.mjs';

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
  engine_busy: false, claude_product_available: false, claude_problem: 'Claude 尚未接通'
};
window.__TAURI__ = {
  core: { async invoke(name, args) {
    calls.push([name, args]);
    if (name === 'load_settings') return structuredClone(seed);
    if (name === 'local_state') return { ready: true, updates: [], files: ['ggml-base.bin'], models: [] };
    if (name === 'update_state') return { current: 'test' };
    if (name === 'take_welcome' || name === 'take_report') return false;
    if (name === 'save_settings') { seed.prefs = args.prefs; seed.zhuyin = args.zhuyin; return; }
    if (name === 'save_claude_dictation') {
      if (args.choices.keyterms.includes('拒絕測試')) throw '詞彙未儲存';
      return seed.prefs.ClaudeDictation = structuredClone(args.choices);
    }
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
  const flush = async () => { await Promise.resolve(); await storing; await new Promise(r => setTimeout(r, 0)); };
  try {
    await new Promise(r => setTimeout(r, 10));
    check(node('claude-badge').textContent === '未開放' && engine('claude').disabled, 'blocked Claude label and affordance');
    engine('claude').click();
    check(choose().length === 0 && active('local') && !node('local-model-row').hidden, 'blocked click must not invoke IPC or change engine');
    check(node('claude-reason').hidden && engine('claude').title === seed.claude_problem && node('claude-preferences-row').hidden, 'blocked choice keeps its reason without showing a second engine panel');
    check(!node('claude-preferences').open, 'Claude preferences do not expand the ordinary engine picker');
    node('claude-preferences').open = true;
    node('claude-language').value = 'zh-TW';
    node('claude-language').dispatchEvent(new Event('change', { bubbles: true }));
    await flush();
    node('claude-terms').value = '台大醫院\nTNF-α inhibitor\nEmoji🧪';
    node('claude-terms').dispatchEvent(new Event('change', { bubbles: true }));
    await flush();
    check(seed.prefs.ClaudeDictation.language === 'zh-TW' &&
      seed.prefs.ClaudeDictation.keyterms.join('|') === '台大醫院|TNF-α inhibitor|Emoji🧪', 'store multilingual preferences locally');
    check(active('local') && engine('claude').disabled && choose().length === 0 &&
      calls.every(([name]) => name !== 'save_settings'), 'saving B2 preferences cannot switch engine, record or apply unrelated settings');
    fill();
    check(node('claude-language').value === 'zh-TW' && node('claude-terms').value.endsWith('🧪'), 'read back saved preferences');
    node('claude-terms').value = '拒絕測試';
    node('claude-terms').dispatchEvent(new Event('change', { bubbles: true }));
    await flush();
    check(node('claude-pref-status').textContent.includes('詞彙未儲存') &&
      node('claude-terms').value === '拒絕測試' && !panel.prefs.ClaudeDictation.keyterms.includes('拒絕測試'), 'refused change keeps the editable draft but not a false success');
    fill();
    // The wizard moves the same engine card outside .pages.
    borrow(node('engine-card'));
    try {
      node('claude-language').value = 'en';
      node('claude-language').dispatchEvent(new Event('change', { bubbles: true }));
      await flush();
      check(seed.prefs.ClaudeDictation.language === 'en' &&
        calls.every(([name]) => name !== 'save_settings'), 'first-run wizard saves the same local preferences');
      check(calls.filter(([name]) => name === 'save_claude_dictation').length === 4,
        'borrowed card must not double-submit');
    } finally { giveBack(); }
    delete panel.claude_product_available;
    panel.claude_problem = null;
    renderEngineChoice();
    check(engine('claude').disabled && node('claude-reason').hidden, 'missing product gate must fail closed even with no diagnostic');
    panel.prefs = { ...panel.prefs, Engine: 'claude' };
    node('engine').value = 'claude';
    showEngine();
    check(!active('claude') && !node('claude-reason').hidden && node('engine-current').textContent.startsWith('已儲存：') && node('engine-note').textContent === '', 'saved unavailable Claude distinct from working provider');
    check(['local','codex','api'].every(name => !engine(name).disabled), 'must permit manual selection of other providers');
    engine('codex').click();
    await flush();
    check(active('codex') && node('streaming-asr').checked && !node('streaming-asr').disabled, 'Codex and its streaming preference preserved');
    check(node('claude-preferences-row').hidden && node('claude-reason').hidden && !node('codex-streaming-row').hidden, 'Codex shows only Codex controls');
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
    // An isolated future-provider fixture exercises UI only; not a real authorization or service.
    seed.claude_product_available = true;
    seed.claude_problem = null;
    seed.prefs.ClaudeDictation.use_claude_login = true;
    panel = structuredClone(seed);
    fill();
    check(!engine('claude').disabled && node('claude-reason').hidden, 'only explicit ready permits selection');
    defer = true;
    engine('claude').click();
    await new Promise(r => setTimeout(r, 0));
    check(engineButtons.every(b => b.disabled) && active('local'), 'serializing choose leaves preceding provider as active until accepted');
    pending();
    await flush();
    check(active('claude') && seed.prefs.Engine === 'claude' && !seed.prefs.Online && node('engine-note').textContent.includes('Claude'), 'verified readiness allows normal saving');
    check(!node('claude-preferences-row').hidden && node('codex-streaming-row').hidden, 'Claude shows only Claude controls');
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

runDomSmoke('settings.html', 'Settings', preload, verify);
