// Voice delivery lifecycle acceptance (T01–T14) at the overlay page's boundary.
// The whole of app.js runs against a fake clock, a fake Tauri event bus and a log of
// every command the page sends to Rust. The page owns only what it shows and when it
// asks Rust to put the window away, so these cases check exactly that; recording,
// recognition and insertion are checked by the Rust tests.
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const path = require('node:path');

const SOURCE = fs.readFileSync(path.join(__dirname, '../../ui/app.js'), 'utf8');
const ALERT_MS = 4000;
const CARD_MS = 140;

function element(id) {
  const listeners = new Map();
  const node = {
    id, textContent: '', value: '', hidden: true, title: '', dataset: {}, style: {}, children: [],
    scrollTop: 0, scrollHeight: 0, clientHeight: 0, parentNode: null,
    attributes: new Map(),
    classes: new Set(),
    get childElementCount() { return this.children.length; },
    hasAttribute(name) { return this.attributes.has(name); },
    toggleAttribute(name, on) { if (on) this.attributes.set(name, ''); else this.attributes.delete(name); return on; },
    removeAttribute(name) { this.attributes.delete(name); },
    setAttribute(name, value) { this.attributes.set(name, String(value)); },
    getAttribute(name) { return this.attributes.has(name) ? this.attributes.get(name) : null; },
    addEventListener(name, fn) { if (!listeners.has(name)) listeners.set(name, []); listeners.get(name).push(fn); },
    dispatch(name, event = {}) { for (const fn of listeners.get(name) || []) fn({ preventDefault() {}, button: 0, buttons: 1, ...event }); },
    querySelector: () => node.key || (node.key = element('key')),
    querySelectorAll: () => [],
    replaceChildren(...kids) { this.children = kids; kids.forEach(kid => { kid.parentNode = this; }); },
    appendChild(kid) { this.children.push(kid); kid.parentNode = this; return kid; },
    insertBefore(kid, before) {
      const at = before ? this.children.indexOf(before) : -1;
      if (at < 0) this.children.push(kid); else this.children.splice(at, 0, kid);
      kid.parentNode = this;
      return kid;
    },
    remove() { if (this.parentNode) { const list = this.parentNode.children; list.splice(list.indexOf(this), 1); this.parentNode = null; } },
    focus() { node.focused = true; },
    setPointerCapture(id) { node.captured = id; },
    releasePointerCapture(id) { if (node.captured === id) node.captured = null; },
    getBoundingClientRect: () => ({}),
    get offsetWidth() { return 0; },
  };
  node.style.setProperty = (name, value) => { node.style[name] = value; };
  node.style.removeProperty = name => { delete node.style[name]; };
  node.classList = {
    add: (...names) => names.forEach(name => node.classes.add(name)),
    remove: (...names) => names.forEach(name => node.classes.delete(name)),
    contains: name => node.classes.has(name),
  };
  return node;
}

// A page with its own clock. Timers run in time order; between them every pending promise settles, so
// `await wait(ms)` inside app.js behaves as it does in the WebView.
function page({ reducedMotion = false, facts = {}, history = () => [], hide = () => true, peek = () => true } = {}) {
  const nodes = new Map();
  const byId = id => { if (!nodes.has(id)) nodes.set(id, element(id)); return nodes.get(id); };
  const capsule = byId('capsule');
  const root = element('html');
  const events = new Map();
  const calls = [];
  let now = 0, nextTimer = 1;
  const timers = new Map();
  const schedule = (fn, ms, every) => {
    const id = nextTimer++;
    timers.set(id, { fn, at: now + Math.max(0, Number(ms) || 0), every });
    return id;
  };
  const answers = {
    facts: () => ({
      platform: 'windows', mode: '', layout: 'docked', side: { left: false, above: true },
      appearance: 0, accent: null, text_size: 14, shortcut: 'Ctrl+Shift+Space',
      state: 'idle', recording_id: 0, capturing: false, waiting: false, message: '', text: '',
      streaming_preview: { version: 0, recording_id: null, sentences: [], pending: 0, fallback: false },
      ...facts,
    }),
    history_list: () => history(),
    copy_preview: () => true,
    hide_capsule: args => hide(args),
    peek: args => peek(args),
  };
  const context = vm.createContext({
    window: {
      __TAURI__: {
        core: { invoke(name, args) { calls.push({ name, args, at: now }); return Promise.resolve(answers[name]?.(args)); } },
        event: { listen(name, fn) { events.set(name, fn); return Promise.resolve(() => {}); } },
        window: { getCurrentWindow: () => ({ startDragging() { calls.push({ name: 'startDragging', at: now }); } }) },
      },
    },
    document: {
      documentElement: root,
      querySelector: () => capsule,
      getElementById: byId,
      createElement: () => element('p'),
      addEventListener: root.addEventListener,
      hasFocus: () => false,
      activeElement: null,
    },
    Option: function Option(text, value) { this.text = text; this.value = value; },
    matchMedia: () => ({ matches: reducedMotion }),
    getComputedStyle: () => ({ getPropertyValue: () => '', transform: 'none' }),
    performance: { now: () => now },
    setTimeout: (fn, ms) => schedule(fn, ms, 0),
    clearTimeout: id => timers.delete(id),
    setInterval: (fn, ms) => schedule(fn, ms, ms),
    clearInterval: id => timers.delete(id),
    requestAnimationFrame: () => 0,
    cancelAnimationFrame() {},
    Promise, Number, String, Boolean, Math, Date, Set, Map, parseFloat,
  });
  vm.runInContext(SOURCE, context);
  const settle = () => new Promise(done => setImmediate(done));

  const p = {
    calls,
    count: name => calls.filter(call => call.name === name).length,
    get now() { return now; },
    capsule,
    byId,
    async ready() { for (let i = 0; i < 5; i++) await settle(); },
    async advance(ms) {
      const until = now + ms;
      for (;;) {
        await settle();
        let due = null;
        for (const [id, timer] of timers) if (timer.at <= until && (!due || timer.at < due[1].at)) due = [id, timer];
        if (!due) break;
        const [id, timer] = due;
        now = timer.at;
        if (timer.every) timer.at += timer.every; else timers.delete(id);
        timer.fn();
      }
      now = until;
      await settle();
    },
    async emit(name, payload) { events.get(name)({ payload }); await settle(); },
    // What Rust sends for one change: the voice event, then the shape and the alert from layout.rs.
    async voice(value) { await p.emit('voice', { message: '', text: '', capturing: false, waiting: false, ...value }); },
    async alert(on) { await p.emit('alert', on); },
    async layout(shape) { await p.emit('layout', shape); },
    async problem(state, recording_id, message) {
      await p.voice({ state, recording_id, message });
      await p.layout('compact');
      await p.alert(true);
    },
    async startRecording(recording_id) {
      await p.voice({ state: 'recording', recording_id, capturing: true, message: '錄音中，再按一次停止' });
      await p.layout('compact');
      await p.alert(false);
    },
    pointer(inside) { root.dispatch(inside ? 'pointerenter' : 'pointerleave'); },
    click(id) { byId(id).dispatch('click'); },
    status: () => byId('status').textContent,
    edge: () => capsule.dataset.edge,
  };
  return p;
}

test('T01 normal dictation: timer, outline and a sent result that Rust folds away itself', async () => {
  const p = page();
  await p.ready();
  await p.startRecording(1);
  await p.advance(2000);
  assert.equal(p.status(), '00:02');
  assert.equal(p.edge(), 'recording');
  await p.voice({ state: 'working', recording_id: 1, message: '辨識中・可按「取消」' });
  assert.equal(p.edge(), 'working');
  await p.voice({ state: 'done', recording_id: 1, waiting: false, message: '已輸入文字', text: '語音甲' });
  await p.advance(10_000);
  assert.equal(p.edge(), undefined);
  // Inserted text is folded away by layout.rs (hide_after_insert); the page never asks for it.
  assert.equal(p.count('hide_capsule'), 0);
});

for (const [name, state, message] of [
  ['T02 microphone permission refused', 'error', '無法開啟麥克風，請確認 Windows 的麥克風權限'],
  ['T04 recognition failed', 'error', '沒有辨識到文字，點圖示重新錄音'],
  ['T05 retry offer times out', 'retry', '線上未回傳文字・點圖示改用本機辨識'],
]) {
  test(`${name}: the problem goes by itself once, after ${ALERT_MS} ms and the fade`, async () => {
    const p = page();
    await p.ready();
    await p.startRecording(1);
    await p.problem(state, 1, message);
    assert.equal(p.edge(), 'attention');
    await p.advance(ALERT_MS - 1);
    assert.equal(p.count('hide_capsule'), 0);
    await p.advance(1);
    assert.ok(p.capsule.classes.has('fade-out'), 'fades before Rust hides it');
    assert.equal(p.count('hide_capsule'), 0, 'waits for the fade');
    await p.advance(CARD_MS);
    assert.equal(p.count('hide_capsule'), 1);
    await p.advance(60_000);
    assert.equal(p.count('hide_capsule'), 1, 'never asks twice');
  });
}

test('T05 the pointer on the problem holds it, and leaving gives it the full time again', async () => {
  const p = page();
  await p.ready();
  await p.problem('retry', 1, '線上未回傳文字・點圖示改用本機辨識');
  p.pointer(true);
  await p.advance(ALERT_MS * 3);
  assert.equal(p.count('hide_capsule'), 0);
  p.pointer(false);
  await p.advance(ALERT_MS - 1);
  assert.equal(p.count('hide_capsule'), 0);
  await p.advance(1 + CARD_MS);
  assert.equal(p.count('hide_capsule'), 1);
});

test('T05 reduced motion hides without waiting for a fade', async () => {
  const p = page({ reducedMotion: true });
  await p.ready();
  await p.problem('retry', 1, '線上未回傳文字・點圖示改用本機辨識');
  await p.advance(ALERT_MS);
  assert.equal(p.count('hide_capsule'), 1);
});

test('T06 retrying on this computer before the time is up cancels the put-away', async () => {
  const p = page();
  await p.ready();
  await p.problem('retry', 1, '線上未回傳文字・點圖示改用本機辨識');
  await p.advance(3000);
  p.click('mic');
  assert.equal(p.count('toggle_recording'), 1);
  // Rust starts a local round: a new recording_id in the working state, and the alert is withdrawn.
  await p.voice({ state: 'working', recording_id: 2, message: '本機辨識中・可按「取消」' });
  await p.alert(false);
  await p.advance(ALERT_MS * 2);
  assert.equal(p.count('hide_capsule'), 0);
  await p.voice({ state: 'done', recording_id: 2, message: '已輸入文字', text: '語音甲' });
  await p.advance(ALERT_MS * 2);
  assert.equal(p.count('hide_capsule'), 0);
});

test('T03 a substitute microphone is shown while recording and cleared after', async () => {
  const p = page();
  await p.ready();
  await p.startRecording(1);
  await p.emit('microphone', '麥克風在錄音中斷線');
  assert.equal(p.byId('detail').textContent, '麥克風在錄音中斷線');
  await p.voice({ state: 'working', recording_id: 1, message: '麥克風斷線，辨識已錄內容・可按「取消」' });
  assert.equal(p.byId('detail').textContent, '');
  await p.problem('error', 1, '麥克風在錄音中斷線，沒有可辨識的內容');
  await p.startRecording(2);
  assert.equal(p.byId('detail').textContent, '', 'the next round does not inherit the old substitute');
});

test('T08 recording again at once stops a put-away that was under way', async () => {
  const p = page();
  await p.ready();
  await p.voice({ state: 'done', recording_id: 1, waiting: true, message: '辨識完成・可編輯後複製', text: '語音甲' });
  await p.layout('editor');
  p.click('collapse');
  await p.advance(CARD_MS / 2);
  await p.startRecording(2);
  await p.advance(1000);
  assert.equal(p.count('hide_capsule'), 0);
  assert.ok(!p.capsule.classes.has('fade-out'));
});

test('T08 a copy that finishes after a new recording started does not put the window away', async () => {
  const p = page();
  await p.ready();
  await p.voice({ state: 'done', recording_id: 1, waiting: true, message: '辨識完成・可編輯後複製', text: '語音甲' });
  await p.layout('editor');
  p.click('copy-all');
  await p.startRecording(2);
  await p.advance(5000);
  assert.equal(p.count('hide_capsule'), 0);
});

// The SPEC's A1: an alert timer that already fired and is fading must check its own round again.
test('T09 an old alert timer cannot put away a newer round that failed the same way', async () => {
  for (const state of ['error', 'retry']) {
    const p = page();
    await p.ready();
    await p.problem(state, 1, '第一輪的問題');
    await p.advance(ALERT_MS + CARD_MS / 2);
    assert.ok(p.capsule.classes.has('fade-out'), 'round 1 is fading');
    // Within the fade: the user starts round 2, which fails at once the same way.
    await p.startRecording(2);
    await p.problem(state, 2, '第二輪的問題');
    await p.advance(CARD_MS);
    const early = p.calls.filter(call => call.name === 'hide_capsule' && call.at < ALERT_MS * 2);
    assert.equal(early.length, 0, `${state}: round 1's timer put round 2 away at ${early[0]?.at} ms`);
    await p.advance(ALERT_MS * 2);
    assert.equal(p.count('hide_capsule'), 1, `${state}: round 2 still goes by itself once`);
  }
});

test('T09 the put-away request names the round it was meant for', async () => {
  const p = page();
  await p.ready();
  await p.problem('retry', 7, '線上未回傳文字・點圖示改用本機辨識');
  await p.advance(ALERT_MS + CARD_MS);
  const [call] = p.calls.filter(c => c.name === 'hide_capsule');
  assert.ok(call?.args && Object.values(call.args).includes(7), 'Rust needs the round to refuse an old request');
  assert.ok(Object.values(call.args).includes('retry'), 'and the state, so a retry that became an error stays');
});

test('T09 when Rust refuses a stale put-away, the window stays drawn as it is', async () => {
  const p = page({ hide: () => false });
  await p.ready();
  await p.problem('error', 3, '找不到麥克風');
  await p.advance(ALERT_MS + CARD_MS);
  assert.equal(p.count('hide_capsule'), 1);
  assert.ok(!p.capsule.classes.has('fade-out'), 'a refused request must not leave the window faded out');
  // The same holds for the editor's own put-away.
  const q = page({ hide: () => false });
  await q.ready();
  await q.voice({ state: 'done', recording_id: 4, waiting: true, message: '辨識完成・可編輯後複製', text: '語音甲' });
  await q.layout('editor');
  q.click('collapse');
  await q.advance(CARD_MS);
  assert.equal(JSON.stringify(q.calls.find(c => c.name === 'hide_capsule').args), JSON.stringify({ recordingId: 4 }));
  assert.ok(!q.capsule.classes.has('fade-out'));
});

test('T09 a state change inside the same round makes the old alert timer stand down', async () => {
  const p = page();
  await p.ready();
  await p.problem('retry', 5, '線上未回傳文字・點圖示改用本機辨識');
  await p.advance(ALERT_MS - 500);
  // The same round turns into an error without a new recording id.
  await p.voice({ state: 'error', recording_id: 5, message: '本機辨識失敗' });
  await p.advance(600 + CARD_MS);
  assert.equal(p.count('hide_capsule'), 0);
});

test('T10 a late result from an older round changes nothing on screen', async () => {
  const p = page();
  await p.ready();
  await p.startRecording(2);
  await p.advance(3000);
  await p.voice({ state: 'done', recording_id: 1, waiting: true, message: '舊結果', text: '語音甲' });
  await p.voice({ state: 'error', recording_id: 1, message: '舊錯誤' });
  assert.equal(p.status(), '00:03');
  assert.equal(p.edge(), 'recording');
  assert.equal(p.byId('text').value, '');
  await p.emit('level', { recording_id: 1, peak: 1 });
  assert.notEqual(p.byId('level').style.transform, 'scaleX(1.000)');
  await p.emit('voice-preview', { version: 5, recording_id: 2, sentences: ['語音乙'], pending: 0, fallback: false });
  await p.emit('voice-preview', { version: 4, recording_id: 1, sentences: ['語音甲'], pending: 0, fallback: false });
  assert.deepEqual(p.byId('streaming-preview').children.map(line => line.textContent), ['語音乙']);
});

test('T12 hidden by Rust: the page drops its fade and captions and sends nothing by itself', async () => {
  const p = page();
  await p.ready();
  await p.problem('retry', 1, '線上未回傳文字・點圖示改用本機辨識');
  await p.emit('hidden');
  assert.ok(p.capsule.classes.has('gone'));
  assert.ok(!p.capsule.classes.has('fade-out'));
  // In the hidden mode layout::alert hides the window without an alert event. The page then never asks
  // to put the retry away, so Rust alone has to release the kept recording (SPEC A3).
  const q = page();
  await q.ready();
  await q.voice({ state: 'retry', recording_id: 1, message: '線上未回傳文字・點圖示改用本機辨識' });
  await q.emit('hidden');
  await q.advance(ALERT_MS * 3);
  assert.equal(q.count('hide_capsule'), 0);
});

test('T14 choosing a past dictation asks Rust for that item, and a slow old list cannot replace a newer one', async () => {
  const lists = [];
  const p = page({ history: () => new Promise(done => lists.push(done)) });
  await p.ready();
  await p.voice({ state: 'done', recording_id: 1, waiting: true, message: '辨識完成', text: '語音乙' });
  await p.layout('editor');
  const recent = p.byId('history');
  // The person opens the list again before the first read came back.
  p.byId('edit').dispatch('click');
  await p.emit('edit-requested', 'history');
  assert.equal(lists.length, 2);
  lists[1]([{ at: 0, text: '語音乙', inserted: false, before: '語音乙前' }, { at: 0, text: '語音甲', inserted: true }]);
  await p.advance(0);
  lists[0]([{ at: 0, text: '舊清單', inserted: true }]);
  await p.advance(0);
  assert.deepEqual(recent.children.map(option => option.text.trim()), ['最近紀錄…', '08:00（未貼上） 語音乙', '└ 潤稿前 語音乙前', '08:00 語音甲']
    .map(text => text.replace('08:00', new Date(0).toLocaleTimeString('zh-TW', { hour: '2-digit', minute: '2-digit', hour12: false }))));
  recent.value = '0:before';
  recent.dispatch('change');
  const call = p.calls.at(-1);
  assert.equal(JSON.stringify(call.args), JSON.stringify({ index: 0, before: true }));
  assert.equal(call.name, 'history_use');
  assert.equal(recent.value, '');
});

test('T01–T10 a hundred mixed rounds leave no timer running and no extra put-away', async () => {
  const p = page();
  await p.ready();
  let expected = 0;
  for (let run = 1; run <= 100; run++) {
    await p.startRecording(run);
    await p.advance(200 + (run % 7) * 50);
    switch (run % 4) {
      case 0: // stop → inserted
        await p.voice({ state: 'working', recording_id: run, message: '辨識中' });
        await p.voice({ state: 'done', recording_id: run, message: '已輸入文字', text: run % 8 ? '語音甲' : '語音乙' });
        break;
      case 1: // cancel
        await p.voice({ state: 'idle', recording_id: run, message: '已取消' });
        await p.layout('docked');
        break;
      case 2: // online failure, left alone
        await p.voice({ state: 'working', recording_id: run, message: '辨識中' });
        await p.problem('retry', run, '線上未回傳文字・點圖示改用本機辨識');
        await p.advance(ALERT_MS + CARD_MS);
        expected++;
        break;
      case 3: // online failure, then the next round starts before the alert goes
        await p.voice({ state: 'working', recording_id: run, message: '辨識中' });
        await p.problem('retry', run, '線上未回傳文字・點圖示改用本機辨識');
        await p.advance(1000);
        break;
    }
  }
  await p.voice({ state: 'idle', recording_id: 101 });
  await p.alert(false);
  await p.advance(ALERT_MS * 3);
  assert.equal(p.count('hide_capsule'), expected);
});

// The line and its panel.
const peeks = p => JSON.parse(JSON.stringify(p.calls.filter(call => call.name === 'peek').map(call => call.args.on)));

test('cancel in the panel only discards the round, and the line itself only stops it', async () => {
  for (const state of ['recording', 'working']) {
    const p = page();
    await p.ready();
    await p.voice({ state, recording_id: 1, capturing: state === 'recording' });
    await p.layout('compact');
    p.click('cancel');
    assert.equal(p.count('discard_result'), 1);
    assert.equal(p.count('toggle_recording'), 0);
    p.click('mic');
    assert.equal(p.count('discard_result'), 1);
    // A second click on the mark, after the one that stopped it, must not throw the words away.
    assert.equal(p.count('toggle_recording'), state === 'recording' ? 1 : 0);
  }
});

test('the panel is asked for once while the pointer is on a dictation, and closed a moment after it leaves', async () => {
  const p = page();
  await p.ready();
  p.pointer(true);
  await p.advance(1000);
  assert.deepEqual(peeks(p), [], 'the resting mark has no panel');
  // The recording starts under the pointer that clicked it.
  await p.startRecording(1);
  await p.advance(1000);
  assert.deepEqual(peeks(p), [true]);
  await p.emit('peek', true);
  p.pointer(false);
  await p.advance(100);
  p.pointer(true);
  await p.advance(1000);
  assert.deepEqual(peeks(p), [true], 'brushing past the edge changes nothing');
  p.pointer(false);
  await p.advance(1000);
  assert.deepEqual(peeks(p), [true, false]);
});

test('while the window is dragged the panel waits, then follows where the pointer ended up', async () => {
  let held = true;
  const p = page({ peek: () => !held });
  await p.ready();
  await p.startRecording(1);
  p.pointer(true);
  await p.advance(1000);
  assert.ok(peeks(p).length > 1 && peeks(p).every(on => on), 'keeps asking while refused');
  p.pointer(false);
  await p.advance(1000);
  const refused = peeks(p).length;
  held = false;
  p.pointer(true);
  await p.advance(1000);
  assert.deepEqual(peeks(p).slice(refused), [true]);
});

test('a substituted microphone is named in the tooltip of the mark and the panel', async () => {
  const p = page();
  await p.ready();
  await p.startRecording(1);
  await p.emit('microphone', '找不到選定的麥克風，改用預設');
  assert.match(p.byId('mic').title, /^找不到選定的麥克風，改用預設/);
  assert.equal(p.byId('note').title, '找不到選定的麥克風，改用預設');
});

test('the words about a finished result are not closed by the page', async () => {
  const p = page();
  await p.ready();
  await p.startRecording(1);
  await p.voice({ state: 'sent', recording_id: 1, message: '已複製文字・可手動貼上' });
  await p.emit('peek', true);
  await p.layout('compact');
  await p.advance(5000);
  assert.deepEqual(peeks(p), []);
  assert.equal(p.byId('note').textContent, '已複製');
});

test('a window hidden under the pointer does not open the panel when it comes back', async () => {
  const p = page();
  await p.ready();
  p.pointer(true);
  await p.emit('hidden');
  await p.startRecording(1);
  await p.advance(1000);
  assert.deepEqual(peeks(p), []);
});

test('a problem names itself beside a retry button that starts again', async () => {
  const p = page();
  await p.ready();
  await p.problem('retry', 1, '線上未回傳文字・點圖示改用本機辨識');
  assert.equal(p.byId('note').textContent, '沒有辨識到');
  assert.equal(p.byId('note').title, '線上未回傳文字・點圖示改用本機辨識');
  assert.equal(p.byId('again').getAttribute('aria-label'), '重試：改用本機辨識');
  await p.problem('error', 1, '沒有辨識到文字，點圖示重新錄音');
  assert.equal(p.byId('note').textContent, '沒有辨識到');
  for (const [message, short] of [
    ['無法開啟麥克風，請確認 Windows 的麥克風權限', '無法錄音'],
    ['麥克風在錄音中斷線，沒有可辨識的內容', '麥克風斷線'],
    ['線上辨識失敗：登入已過期，請開啟 Codex 一次讓登入更新・點圖示改用本機辨識', '需要登入'],
    ['線上辨識逾時，請檢查網路', '等候逾時'],
    ['線上辨識失敗：連不上服務，請檢查網路或代理設定', '連線失敗'],
    ['線上辨識失敗：服務要求稍後再試・點圖示改用本機辨識', '線上辨識失敗'],
    ['本機辨識程式未產生結果', '本機辨識失敗'],
    ['用語音改寫選取的文字，要先在設定的「語音」頁填好 AI 潤稿服務', '需要設定潤稿'],
    ['沒有改寫：潤稿服務的用量已達上限或請求太頻繁，請稍後再試。', '沒有改寫'],
    ['沒有改寫：連不上潤稿服務，請檢查網址、網路或代理設定。', '沒有改寫'],
    ['此版本未開放 Claude 語音辨識：訂閱的登入不能在這裡使用', '這版未開放'],
    ['錄音中斷', '錄音中斷'],
    ['辨識服務的網址須以 https:// 開頭；只有本機服務可以用 http://', '檢查辨識設定'],
    ['線上辨識失敗：金鑰無效或已過期，請重新填入', '檢查辨識設定'],
    ['本機語音模型尚未就緒，請到設定的「語音」頁下載模型', '需下載模型'],
    ['無法讀取這個 WAV 音檔', '音檔無法辨識'],
    ['這個音檔沒有聲音', '沒有聲音'],
    ['從來沒見過的問題', '需要處理'],
  ]) {
    await p.problem('error', 1, message);
    assert.equal(p.byId('note').textContent, short);
    assert.equal(p.byId('note').title, message);
    assert.equal(p.byId('announcement').textContent, message);
  }
  p.click('again');
  assert.equal(p.count('toggle_recording'), 1);
});

test('a quick drag of the small mark moves the window and does not start a recording', async () => {
  const p = page();
  await p.ready();
  const mic = p.byId('mic');
  mic.dispatch('pointerdown', { pointerId: 7, screenX: 100, screenY: 100 });
  // Without the capture the first move, already outside the mark, would never reach it.
  assert.equal(mic.captured, 7);
  mic.dispatch('pointermove', { pointerId: 7, screenX: 100, screenY: 160 });
  assert.equal(p.count('startDragging'), 1);
  assert.equal(mic.captured, null);
  mic.dispatch('click');
  assert.equal(p.count('toggle_recording'), 0);
  mic.dispatch('pointerdown', { pointerId: 8, screenX: 50, screenY: 50 });
  mic.dispatch('pointerup', { pointerId: 8 });
  mic.dispatch('click');
  assert.equal(p.count('toggle_recording'), 1);
});
