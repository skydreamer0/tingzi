// Run with Node 20+: node app/qa/settings-engine-smoke.mjs <Chrome or Edge executable>
// This is a real settings-page DOM test with fake Tauri IPC, not audio or live service testing.
import { runDomSmoke } from './run-dom-smoke.mjs';

const injected = String.raw;
const preload = injected`
const calls = [];
const voice = {};
let reject = false, pending, defer = false, missingLocal = false;
let rejectCodex = false;
const apiReady = prefs => Boolean(prefs.ApiUrl && prefs.ApiModel);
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
    if (name === 'save_settings') {
      if (args.prefs.Engine === 'api' && !apiReady(args.prefs)) throw '請填寫服務網址和模型名稱。';
      seed.prefs = args.prefs; seed.zhuyin = args.zhuyin;
      return { file_verified: true, unconfirmed: [], startup: args.startup,
        zhuyin: [args.zhuyin.layout, Number(args.zhuyin.staged), args.zhuyin.candidate_size, args.zhuyin.line_size] };
    }
    if (name === 'save_claude_dictation') {
      if (args.choices.keyterms.includes('拒絕測試')) throw '詞彙未儲存';
      return seed.prefs.ClaudeDictation = structuredClone(args.choices);
    }
    if (name === 'choose_engine') {
      if (defer) await new Promise(resolve => pending = resolve);
      if (args.engine === 'claude' && reject) throw 'Claude 尚未接通';
      if (args.engine === 'codex' && rejectCodex) throw '請先在 Codex 登入，再重新選擇。';
      if (args.engine === 'api' && !apiReady(seed.prefs)) throw '請填寫服務網址和模型名稱。';
      if (args.engine === 'local' && missingLocal) throw '本機模型尚未就緒，請下載模型。';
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
  const change = (id, value) => {
    node(id).value = value;
    node(id).dispatchEvent(new Event('change', { bubbles: true }));
  };
  const visible = id => node(id).checkVisibility();
  const flush = async () => { await Promise.resolve(); await storing; await new Promise(r => setTimeout(r, 0)); };
  try {
    await new Promise(r => setTimeout(r, 10));
    check(node('claude-badge').textContent === '未開放' && engine('claude').disabled, 'blocked Claude label and affordance');
    engine('claude').click();
    check(choose().length === 0 && active('local') && !node('local-model-row').hidden, 'blocked click must not invoke IPC or change engine');
    check(visible('claude-reason') && node('claude-reason').textContent.includes(seed.claude_problem) && engine('claude').title === seed.claude_problem && node('claude-preferences-row').hidden, 'blocked choice keeps its reason without showing a second engine panel');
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
    check(engine('claude').disabled && visible('claude-reason') && node('claude-reason').textContent.includes('其他辨識方式'), 'missing product gate must fail closed even with no diagnostic');
    panel.prefs = { ...panel.prefs, Engine: 'claude' };
    node('engine').value = 'claude';
    showEngine();
    check(!active('claude') && !node('claude-reason').hidden && node('engine-current').textContent.startsWith('已儲存：') && node('engine-note').textContent === '', 'saved unavailable Claude distinct from working provider');
    check(['local','codex','api'].every(name => !engine(name).disabled), 'must permit manual selection of other providers');
    engine('codex').click();
    await flush();
    check(active('codex') && node('streaming-asr').checked && !node('streaming-asr').disabled, 'Codex and its streaming preference preserved');
    check(node('claude-preferences-row').hidden && visible('claude-reason') && !node('codex-streaming-row').hidden, 'Codex shows only Codex controls');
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
    // A rejected API/Whisper choice may keep a setup draft, but only one provider's
    // controls may be shown. The running engine must not change until acceptance.
    engine('codex').click();
    await flush();
    seed.prefs.ApiUrl = ''; seed.prefs.ApiModel = '';
    panel = structuredClone(seed); fill();
    engine('api').click();
    await flush();
    check(active('codex') && visible('api-url-row') && !visible('codex-streaming-row') &&
      !visible('claude-preferences-row') && !visible('local-model-row') &&
      node('streaming-asr').disabled, 'incomplete API must not expose saved Codex controls');
    check(node('engine-note').textContent.includes('模型名稱') && node('engine-note').textContent.includes('錄音會傳到') &&
      node('engine-current').textContent.includes('Codex'),
      'show setup problem and the still-active provider in the picker');
    // The actual first-run dialog borrows exactly this card; use its real next button.
    startWelcome();
    node('welcome-next').click();
    await flush();
    const callsBefore = calls.filter(([n]) => n === 'save_settings').length;
    change('api-url', 'http://localhost'); await flush();
    check(active('codex') && seed.prefs.Engine === 'codex' && visible('api-model-row'),
      'incomplete wizard form keeps original provider');
    change('api-model', 'mock-model'); await flush();
    check(active('api') && seed.prefs.ApiModel === 'mock-model' &&
      calls.filter(([n]) => n === 'save_settings').length === callsBefore + 2 &&
      !node('engine-note').textContent.includes('仍保留'), 'wizard applies completed provider form exactly once per edit');
    node('welcome-next').click(); await flush(); // moving on gives the card back synchronously
    welcome.close(); await flush();
    engine('codex').click(); await flush();
    missingLocal = true;
    engine('local').click(); await flush();
    check(active('codex') && visible('local-model-row') && !visible('codex-streaming-row'),
      'incomplete Whisper must not expose saved Codex controls');
    missingLocal = false;
    change('local-model', 'ggml-base.bin'); await flush();
    check(active('local') && seed.prefs.Engine === 'local', 'completing pending Whisper setup activates only the intended engine');
    local.ready = false; showEngine();
    check(node('engine-current').textContent.includes('尚未就緒') && node('engine-note').textContent.includes('已有模型'),
      'a saved but unready Whisper does not claim working recognition or missing files');
    local.ready = true; showEngine();
    const beforeGesture = choose().length;
    change('hold', '1'); await flush();
    check(seed.prefs.HoldToTalk && node('hotkey-note').textContent.includes('按住'), 'common hold gesture is reflected after saving');
    change('hold', '0'); await flush();
    check(!seed.prefs.HoldToTalk && node('hotkey-note').textContent.includes('再按一次'), 'common tap gesture is reflected after saving');
    node('hotkey-off').click(); await flush();
    check(seed.prefs.Hotkey.Key === 0 && node('hotkey-note').textContent.includes('已停用') &&
      !node('hotkey-note').textContent.includes('再按一次'), 'disabled gesture does not invite the user to press a disabled key');
    check(choose().length === beforeGesture, 'changing common gestures never chooses or starts an engine');
    startWelcome();
    node('welcome-next').click(); await flush();
    node('welcome-next').click(); await flush();
    const practice = node('welcome-shortcut').textContent;
    check(practice.includes('已停用') && practice.includes('系統匣') && !practice.includes('再按一次'),
      'wizard uses the saved gesture, with a working alternative when disabled');
    node('welcome-next').click(); await flush();
    check(node('welcome-intro').textContent.includes('已停用') && !node('welcome-intro').textContent.includes('再按一次'),
      'completing first-run never instructs pressing a disabled key');
    welcome.close(); await flush();
    rejectCodex = true;
    engine('codex').click(); await flush();
    check(active('local') && visible('local-model-row') && !visible('codex-streaming-row') &&
      node('status').textContent.includes('登入'), 'rejected Codex remains inactive and tells the user what to do');
    rejectCodex = false;
    // A registered fixture only: exercise the existing public UI, never a real account.
    seed.prefs.ClaudeDictation.use_claude_login = true;
    seed.prefs.ClaudeDictation.language = 'zh-TW';
    panel = structuredClone(seed); fill();
    reject = false;
    engine('claude').click(); await flush();
    check(active('claude') && node('claude-mode').disabled && node('claude-delay').disabled,
      'no extra Claude key: its unused mode and delay are disabled');
    change('claude-trigger', 'f14'); await flush();
    check(!node('claude-mode').disabled && !node('claude-delay').disabled &&
      node('hotkey-note').textContent.includes('F14') && seed.prefs.Hotkey.Key === 0 && !seed.prefs.HoldToTalk,
      'extra key remains independent of the disabled common shortcut and its mode');
    change('claude-mode', 'toggle'); await flush();
    check(!node('claude-mode').disabled && node('claude-delay').disabled &&
      node('hotkey-note').textContent.includes('按一下開始／停止'), 'toggle disables irrelevant Claude hold delay');
    engine('codex').click(); await flush();
    check(!visible('claude-preferences-row') && !node('hotkey-note').textContent.includes('F14') &&
      visible('codex-streaming-row'), 'optional Claude trigger never leaks into another engine');
    seed.prefs.ClaudeDictation.use_claude_login = false;
    seed.prefs.ClaudeDictation.language = '';
    seed.prefs.ClaudeDictation.trigger_key = null;
    reject = false; panel = structuredClone(seed); fill();
    const beforeConsent = choose().length;
    engine('claude').click();
    check(claudeConsent.open && active('codex') && !visible('claude-preferences-row'), 'unapproved Claude opens consent without switching');
    claudeConsent.querySelector('[value=cancel]').click(); await flush();
    check(!claudeConsent.open && claudeConsent.returnValue === 'cancel' && active('codex') && !seed.prefs.ClaudeDictation.use_claude_login && choose().length === beforeConsent,
      'cancel leaves both the original engine and its consent unchanged');
    panel.version = '0.11.0'; delete panel.source_sha; delete panel.executable; fill();
    check(node('build-sha').textContent.includes('未提供') && node('running-file').textContent.includes('無法讀取'), 'missing build proof is unknown');
    panel.source_sha = 'c'.repeat(40); panel.executable = 'C:/fixture/TingziFloat.exe'; fill();
    check(node('build-sha').textContent.endsWith(panel.source_sha) && node('running-file').textContent.endsWith(panel.executable), 'show active process path and full source SHA');
    delete panel.prefs.FloatVisibility; fill();
    check(node('float-visibility').value === 'brief', 'old settings keep the transient Windows cue');
    for (const mode of ['hidden','always','brief','follow']) {
      const caption = node('float-mode').value;
      change('float-visibility', mode); await flush();
      check(seed.prefs.FloatVisibility === mode && node('float-mode').value === caption, 'save visibility independently: ' + mode);
      panel = structuredClone(seed); fill();
      check(node('float-visibility').value === mode, 'visibility survives settings reopen: ' + mode);
    }
    panel.platform = 'macos'; wordForSystem(); fill();
    check(node('float-visibility').querySelector('[value=follow]').hidden, 'follow is not offered on macOS');
    check(node('float-visibility').value === 'brief' && collect().prefs.FloatVisibility === 'follow', 'macOS uses brief but an unrelated edit preserves the Windows preference');
    output.textContent = 'PASS ' + passes;
  } catch (error) { output.textContent = 'FAIL ' + error.message; }
})();
`;

runDomSmoke('settings.html', 'Settings', preload, verify);
