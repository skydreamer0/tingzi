const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const path = require('node:path');

const SOURCE = fs.readFileSync(path.join(__dirname, '../app.js'), 'utf8');
const STYLE = fs.readFileSync(path.join(__dirname, '../style.css'), 'utf8');

// The recording part of the page (state, timer, outline and the mark's level) with a fake clock. Timers run
// in time order, so the clock and the level's hold can be followed to the millisecond.
function page() {
  const motion = { matches: false };
  const nodes = new Map();
  const node = id => {
    if (!nodes.has(id)) {
      let text = '';
      nodes.set(id, {
        writes: 0, value: '', title: '', hidden: true, dataset: {}, attributes: new Set(), values: new Map(),
        get textContent() { return text; },
        set textContent(value) { this.writes++; text = String(value); },
        toggleAttribute(name, on) { if (on) this.attributes.add(name); else this.attributes.delete(name); },
        style: { setProperty(name, value) { this[name] = value; }, removeProperty(name) { delete this[name]; } },
        classList: { add() {}, remove() {}, contains() { return false; } },
        querySelector: () => node('key'), querySelectorAll: () => [], getBoundingClientRect() { return {}; },
        setAttribute(name, value) { this.values.set(name, String(value)); }, getAttribute(name) { return this.values.get(name) ?? null; },
      });
    }
    return nodes.get(id);
  };
  const listeners = new Map();
  let now = 1000, nextTimer = 1;
  const timers = new Map();
  const context = vm.createContext({
    window: { __TAURI__: { core: { invoke() {} }, event: { listen(name, fn) { listeners.set(name, fn); } } } },
    document: { querySelector: () => node('capsule'), getElementById: node, createElement: () => node('pending') },
    matchMedia: () => motion, getComputedStyle: () => ({ getPropertyValue: () => '' }),
    performance: { now: () => now },
    setTimeout(fn, ms = 0) { const id = nextTimer++; timers.set(id, { fn, at: now + ms }); return id; },
    clearTimeout(id) { timers.delete(id); },
    setInterval() { throw new Error('the page keeps no interval'); },
    requestAnimationFrame() { throw new Error('the page keeps no animation loop'); },
    focusRequest: null, round: 0,
  });
  vm.runInContext(SOURCE.slice(0, SOURCE.indexOf('// A short confirmation')), context);
  vm.runInContext(SOURCE.slice(SOURCE.indexOf("listen('level',"), SOURCE.indexOf('\nfunction applyLook')), context);
  const key = node('key');
  return {
    send(value) { context.next = { message: '', text: '', ...value }; vm.runInContext('receive(next)', context); },
    render() { vm.runInContext('render()', context); },
    level(value) { listeners.get('level')({ payload: value }); },
    reduce(on) { motion.matches = on; },
    advance(ms) {
      const end = now + ms;
      for (;;) {
        let due = null;
        for (const [id, timer] of timers) if (timer.at <= end && (!due || timer.at < due[1].at)) due = [id, timer];
        if (!due) break;
        timers.delete(due[0]);
        now = due[1].at;
        due[1].fn();
      }
      now = end;
    },
    timers: () => timers.size,
    nextAt: () => Math.min(...[...timers.values()].map(timer => timer.at)),
    get now() { return now; },
    status: () => node('status').textContent,
    statusNode: () => node('status'),
    mic: () => node('mic'),
    edge: () => node('capsule').dataset.edge,
    capturing: () => node('capsule').attributes.has('data-capturing'),
    layout(value) { node('capsule').dataset.layout = value; },
    shown: () => key.style['--level'],
    signal: () => key.attributes.has('data-signal'),
  };
}

test('capture starts the timer before provider readiness and messages do not restart it', () => {
  const p = page();
  p.send({ state: 'recording', recording_id: 1, capturing: false, message: '準備中…' });
  p.advance(5000);
  assert.equal(p.status(), '準備中…');
  assert.equal(p.timers(), 0);
  p.send({ state: 'recording', recording_id: 1, capturing: true, message: '等待連線' });
  p.advance(2000);
  assert.equal(p.status(), '00:02');
  p.send({ state: 'recording', recording_id: 1, capturing: true, message: '可以說話' });
  p.advance(1000);
  assert.equal(p.status(), '00:03');
  assert.equal(p.timers(), 1);
  p.send({ state: 'working', recording_id: 1, capturing: false });
  assert.equal(p.timers(), 0);
});

test('the time turns over on each whole second since the start, whenever the page last drew', () => {
  const p = page();
  const start = p.now;
  p.send({ state: 'recording', recording_id: 1, capturing: true });
  assert.equal(p.status(), '00:00');
  p.advance(999);
  assert.equal(p.status(), '00:00');
  p.advance(1);
  assert.equal(p.status(), '00:01');
  // Something else redraws in between: the next turn is still on the whole second, not a second later.
  p.advance(300);
  p.send({ state: 'recording', recording_id: 1, capturing: true, message: '可以說話' });
  assert.equal(p.nextAt(), start + 2000);
  p.advance(700);
  assert.equal(p.status(), '00:02');
  p.advance(58_000);
  assert.equal(p.status(), '01:00');
});

test('drawing again without a change leaves the words as they are', () => {
  const p = page();
  p.send({ state: 'recording', recording_id: 1, capturing: true });
  p.advance(1000);
  const writes = p.statusNode().writes;
  p.render();
  p.send({ state: 'recording', recording_id: 1, capturing: true, message: '可以說話' });
  p.render();
  assert.equal(p.statusNode().writes, writes);
  p.advance(1000);
  assert.equal(p.statusNode().writes, writes + 1);
});

test('each level sets the mark at once on a 72 dB scale, quiet input included', () => {
  const p = page();
  p.send({ state: 'recording', recording_id: 4, capturing: true });
  const show = peak => { p.level({ recording_id: 4, peak }); return Number(p.shown()); };
  assert.equal(show(0), 0);
  assert.equal(p.signal(), false);
  assert.equal(show(0.0001), 0); // -80 dBFS: below the scale.
  assert.equal(show(0.001), 0.167); // -60 dBFS
  assert.equal(p.signal(), true);
  assert.equal(show(0.01), 0.444); // -40 dBFS, quiet speech
  assert.equal(show(0.25), 0.833);
  assert.equal(show(2), 1);
  assert.ok(show(0.004) > show(0.001));
});

// The share of each upright stroke style.css draws, as it computes it, at a level (0..1) in a state.
const MARK = fs.readFileSync(path.join(__dirname, '../index.html'), 'utf8');
const REST = Number(STYLE.match(/\.key \{ --rest: ([\d.]+); \}/)[1]);
const BARS = ['b1', 'b2', 'b3', 'b4'].map(bar => ({
  bar,
  k: Number(STYLE.match(new RegExp(`\\.key-bar\\.${bar} \\{ --k: ([\\d.]+); \\}`))[1]),
  path: MARK.match(new RegExp(`<path class="key-bar ${bar}"[^>]*>`))[0],
}));
const DRAWN = /\[data-state="recording"\] \.key-bar \{ stroke-dasharray: min\(1, calc\(var\(--rest\) \+ \(1 - var\(--rest\)\) \* var\(--level, 0\) \* var\(--k\)\)\) 2; \}/;
function drawn(state, level, k) {
  return state === 'recording' ? Math.min(1, REST + (1 - REST) * level * k) : 1;
}

test('the mark as drawn is the loudest it gets: no stroke ever reaches past its end', () => {
  assert.match(STYLE, DRAWN);
  // Only the recording state shortens the strokes, and nothing else changes their shape or size.
  assert.equal(STYLE.match(/stroke-dasharray:/g).length, 1);
  assert.doesNotMatch(STYLE, /\.key-bar[^{]*\{[^}]*(transform|scale|stroke-width)/);
  for (const { bar, k, path: stroke } of BARS) {
    // Each stroke is measured along its own line from its base end, so a share of 1 is the stroke in the mark.
    assert.match(stroke, /pathLength="1"/, bar);
    for (let level = 0; level <= 1; level += 0.01) {
      assert.ok(drawn('recording', level, k) <= 1, `${bar} at ${level}`);
    }
    assert.equal(drawn('recording', 2, k), 1, `${bar} past full scale`);
    // Loud, every stroke is back to its whole length.
    assert.equal(drawn('recording', 1, k), 1, bar);
    for (const state of ['idle', 'working', 'done', 'sent', 'error', 'retry']) {
      for (const level of [0, 0.444, 1]) assert.equal(drawn(state, level, k), 1, `${bar} ${state}`);
    }
  }
});

test('in silence while recording the strokes shrink towards their base, and quiet speech moves them', () => {
  assert.ok(REST >= 0.35 && REST <= 0.45, `rest share ${REST}`);
  // Base ends: b2 and b3 stand on the lower horizontal (y=38), b4 and the slanted b1 start at their lower ends.
  const starts = Object.fromEntries(BARS.map(({ bar, path: stroke }) => [bar, stroke.match(/d="M([\d.]+) ([\d.]+)/).slice(1).map(Number)]));
  assert.deepEqual(starts, { b1: [16, 42], b2: [27, 38], b3: [36, 38], b4: [46, 44] });
  for (const { bar, k, path: stroke } of BARS) {
    assert.match(stroke, /d="M[\d.]+ [\d.]+(v-|l)/, `${bar} is drawn upwards from its base`);
    assert.equal(drawn('recording', 0, k), REST, bar);
    // Quiet speech (-40 dBFS, level 0.444) already adds at least a quarter of the stroke.
    assert.ok(drawn('recording', 0.444, k) - REST >= 0.25, `${bar} hardly moves for quiet speech`);
  }
});

test('with reduced motion the mark still follows the voice, only without easing', () => {
  const p = page();
  p.reduce(true);
  p.send({ state: 'recording', recording_id: 6, capturing: true });
  p.level({ recording_id: 6, peak: 0.25 });
  assert.equal(p.shown(), '0.833');
  p.advance(1000);
  assert.equal(p.status(), '00:01');
  // The only transition in the voice window is the strokes' easing, and only without reduced motion.
  const easing = STYLE.match(/@media \(prefers-reduced-motion: no-preference\) \{\s*([^\n]*)\n\}/)[1];
  assert.match(easing, /\.key\[data-signal\] \.key-bar \{ transition: stroke-dasharray var\(--motion-meter\) linear; \}/);
  assert.equal(STYLE.match(/transition:/g).length, 1);
  assert.doesNotMatch(STYLE, /animation|@keyframes|@starting-style|prefers-reduced-motion: reduce/);
});

test('150 ms after the last level the mark goes back to rest, and a new level starts the wait again', () => {
  const p = page();
  p.send({ state: 'recording', recording_id: 9, capturing: true });
  p.level({ recording_id: 9, peak: 0.1 });
  assert.equal(p.shown(), '0.722');
  p.advance(100);
  p.level({ recording_id: 9, peak: 0.1 });
  p.advance(149);
  assert.equal(p.shown(), '0.722');
  assert.equal(p.signal(), true);
  p.advance(1);
  assert.equal(p.shown(), '0.000');
  assert.equal(p.signal(), false);
  // The clock is not disturbed by the levels' own timer.
  p.advance(750);
  assert.equal(p.status(), '00:01');
});

test('stopped or superseded rounds cannot move the mark', () => {
  const p = page();
  p.send({ state: 'recording', recording_id: 1, capturing: true });
  p.level({ recording_id: 1, peak: 1 });
  p.send({ state: 'working', recording_id: 1, capturing: false });
  assert.equal(p.shown(), undefined);
  p.level({ recording_id: 1, peak: 1 });
  assert.equal(p.shown(), undefined);
  p.send({ state: 'recording', recording_id: 3, capturing: true });
  assert.equal(p.shown(), undefined);
  p.level({ recording_id: 1, peak: 1 });
  assert.equal(p.shown(), undefined);
  // A level for this round before the microphone opened is not shown either.
  p.send({ state: 'recording', recording_id: 4, capturing: false });
  p.level({ recording_id: 4, peak: 1 });
  assert.equal(p.shown(), undefined);
  assert.equal(p.timers(), 0);
});

test('the slim pill says at most five characters and keeps the whole sentence in the tooltip', () => {
  const p = page();
  p.layout('compact');
  const lines = [];
  const line = value => { p.send(value); lines.push(p.status()); return p.status(); };
  assert.equal(line({ state: 'recording', recording_id: 1, capturing: false, message: '準備中…' }), '準備中');
  assert.equal(line({ state: 'recording', recording_id: 1, capturing: true, message: '錄音中，再按一次停止' }), '00:00');
  assert.match(p.mic().title, /錄音中，再按一次停止/);
  assert.match(p.mic().title, /停止錄音/);
  assert.equal(line({ state: 'working', recording_id: 1, message: '辨識中・再點一下取消' }), '辨識中');
  assert.equal(line({ state: 'done', recording_id: 1, message: '已輸入文字', text: '好' }), '✓ 已輸入');
  assert.equal(line({ state: 'sent', recording_id: 1, message: '已輸入並複製到剪貼簿', text: '好' }), '✓ 已輸入');
  assert.equal(p.statusNode().title, '已輸入並複製到剪貼簿');
  assert.equal(line({ state: 'done', recording_id: 2, waiting: true, message: '無法確認已完整輸入，請先檢查欄位；不會自動重送' }), '未確認輸入');
  assert.equal(line({ state: 'done', recording_id: 3, waiting: true, message: '請點複製，再貼到要用的地方' }), '請手動複製');
  assert.equal(line({ state: 'done', recording_id: 4, waiting: true, message: '完整結果保留預覽' }), '保留預覽');
  assert.equal(line({ state: 'idle', recording_id: 5 }), '可以錄音');
  for (const shown of lines) assert.ok([...shown].length <= 5, `${shown} does not fit the slim pill`);
  // A problem keeps its whole sentence on two lines.
  assert.equal(line({ state: 'error', recording_id: 6, message: '找不到麥克風' }), '找不到麥克風');
});

test('the outline turns red only while sound is taken, and follows the real state after', () => {
  const p = page();
  p.send({ state: 'recording', recording_id: 1, capturing: false, message: '準備中…' });
  assert.equal(p.edge(), undefined);
  assert.equal(p.capturing(), false);
  p.send({ state: 'recording', recording_id: 1, capturing: true });
  assert.equal(p.edge(), 'recording');
  assert.equal(p.capturing(), true);
  p.advance(3000);
  assert.equal(p.edge(), 'recording');
  p.send({ state: 'working', recording_id: 1, capturing: false, message: '辨識中・再點一下取消' });
  assert.equal(p.edge(), 'working');
  assert.equal(p.capturing(), false);
  p.send({ state: 'done', recording_id: 1, waiting: false, message: '已輸入文字', text: '好' });
  assert.equal(p.edge(), undefined);
  p.send({ state: 'done', recording_id: 2, waiting: true, message: '無法確認已完整輸入，請先檢查欄位；不會自動重送', text: '好' });
  assert.equal(p.edge(), 'attention');
  p.send({ state: 'retry', recording_id: 3, message: '線上未回傳文字・點圖示改用本機辨識' });
  assert.equal(p.edge(), 'attention');
  p.send({ state: 'error', recording_id: 3, message: '找不到麥克風' });
  assert.equal(p.edge(), 'attention');
  p.send({ state: 'idle', recording_id: 3 });
  assert.equal(p.edge(), undefined);
});

test('an older round cannot bring back its colour or restart the timer', () => {
  const p = page();
  p.send({ state: 'recording', recording_id: 2, capturing: true });
  p.advance(4000);
  p.send({ state: 'error', recording_id: 1, message: '舊錯誤' });
  p.send({ state: 'recording', recording_id: 1, capturing: true });
  assert.equal(p.edge(), 'recording');
  assert.equal(p.status(), '00:04');
});

// The whole page with a fake clock, to follow the alert and put-away timers across rounds. Every call to Rust
// is recorded; hide_capsule answers as Rust would (true unless a test says otherwise).
function wholePage() {
  const nodes = new Map();
  const node = id => {
    if (!nodes.has(id)) {
      const classes = new Set(), handlers = new Map();
      nodes.set(id, {
        id, textContent: '', value: '', title: '', hidden: true, dataset: {}, attributes: new Set(), children: [],
        childElementCount: 0, scrollTop: 0, scrollHeight: 0, clientHeight: 0,
        hasAttribute(name) { return this.attributes.has(name); },
        removeAttribute(name) { this.attributes.delete(name); },
        toggleAttribute(name, on) { if (on) this.attributes.add(name); else this.attributes.delete(name); },
        style: { setProperty(name, value) { this[name] = value; }, removeProperty(name) { delete this[name]; } },
        classList: { add: (...names) => names.forEach(n => classes.add(n)), remove: (...names) => names.forEach(n => classes.delete(n)), contains: n => classes.has(n) },
        querySelector: () => node('key'), querySelectorAll: () => [],
        setAttribute() {}, getAttribute() { return ''; },
        addEventListener(name, fn) { handlers.set(name, [...(handlers.get(name) || []), fn]); }, fire(name, event = {}) { (handlers.get(name) || []).forEach(fn => fn(event)); },
        replaceChildren() {}, appendChild() {}, insertBefore() {}, remove() {}, focus() {}, getBoundingClientRect() { return {}; },
      });
    }
    return nodes.get(id);
  };
  const listeners = new Map(), calls = [];
  let now = 0, timers = [], nextTimer = 1, hideAnswer = true;
  const answers = {
    facts: () => ({ layout: 'docked', side: { left: false, above: false }, state: 'idle', recording_id: 0, capturing: false, waiting: false,
      message: '', text: '', mode: '', platform: 'windows', streaming_preview: { version: 0, recording_id: null, sentences: [], pending: 0 } }),
    hide_capsule: () => hideAnswer,
    copy_preview: () => true,
    history_list: () => [],
  };
  const root = node('root');
  const context = vm.createContext({
    window: { __TAURI__: {
      core: { invoke(name, args) { calls.push({ name, args, at: now }); return Promise.resolve(answers[name]?.(args)); } },
      event: { listen(name, fn) { listeners.set(name, fn); return Promise.resolve(); } },
      window: { getCurrentWindow: () => ({ startDragging() {} }) },
    } },
    document: { querySelector: () => node('capsule'), getElementById: node, createElement: () => node('p'), documentElement: root,
      addEventListener() {}, hasFocus: () => false, activeElement: null, body: null },
    matchMedia: () => ({ matches: false }), getComputedStyle: () => ({ getPropertyValue: () => '' }),
    performance: { now: () => now },
    setTimeout(fn, ms = 0) { const id = nextTimer++; timers.push({ id, at: now + ms, fn }); return id; },
    clearTimeout(id) { timers = timers.filter(timer => timer.id !== id); },
    Option: function Option() {},
  });
  vm.runInContext(SOURCE, context);
  const settle = () => new Promise(resolve => setImmediate(resolve));
  const capsule = node('capsule');
  const emit = async (name, payload) => { listeners.get(name)({ payload }); await settle(); };
  return {
    emit,
    async voice(value) { await emit('voice', { capturing: false, waiting: false, message: '', text: '', ...value }); },
    // Shows a problem as layout.rs does: the voice event first, then the alert with the shape.
    async problem(recording_id, state = 'retry') {
      await this.voice({ state, recording_id });
      await emit('alert', true);
      await emit('layout', 'compact');
    },
    async advance(ms) {
      const end = now + ms;
      for (;;) {
        await settle();
        const due = timers.filter(timer => timer.at <= end).sort((a, b) => a.at - b.at || a.id - b.id)[0];
        if (!due) break;
        timers = timers.filter(timer => timer !== due);
        now = due.at;
        due.fn();
        await settle();
      }
      now = end;
      await settle();
    },
    // Plain copies: the page's objects come from another realm.
    hides: () => JSON.parse(JSON.stringify(calls.filter(call => call.name === 'hide_capsule').map(call => call.args))),
    hideTimes: () => calls.filter(call => call.name === 'hide_capsule').map(call => call.at),
    gone: () => capsule.classList.contains('gone'),
    capsule,
    pointer(inside) { root.fire(inside ? 'pointerenter' : 'pointerleave'); },
    click: id => node(id).fire('click', { preventDefault() {} }),
    answerHide(value) { hideAnswer = value; },
    shown: () => node('key').style['--level'],
    settle,
  };
}

test('the level carries over when the shape changes, and its hold still ends it', async () => {
  const p = wholePage();
  await p.settle();
  await p.emit('layout', 'editor');
  await p.voice({ state: 'recording', recording_id: 1, capturing: true });
  await p.emit('level', { recording_id: 1, peak: 0.25 });
  await p.emit('layout', 'compact');
  assert.equal(p.shown(), '0.833');
  await p.advance(150);
  assert.equal(p.shown(), '0.000');
});

test('the window keeps its outline to the frame Rust gives it', async () => {
  const p = wholePage();
  await p.settle();
  await p.emit('frame', [96, 24]);
  assert.equal(p.capsule.style.maxWidth, '96px');
  assert.equal(p.capsule.style.maxHeight, '24px');
  await p.emit('frame', [320, 48]);
  assert.equal(p.capsule.style.maxWidth, '320px');
});

test('a retry alert goes after four seconds, at once, and names its own round and state', async () => {
  const p = wholePage();
  await p.settle();
  await p.problem(1);
  await p.advance(3999);
  assert.deepEqual(p.hides(), []);
  await p.advance(1);
  assert.deepEqual(p.hides(), [{ recordingId: 1, state: 'retry' }]);
  assert.deepEqual(p.hideTimes(), [4000]);
});

test('an old alert timer cannot put away the next round, even when it also ends in a retry', async () => {
  const p = wholePage();
  await p.settle();
  await p.problem(1);
  await p.advance(3000);
  // Round 2 records, fails online again and shows its own retry before round 1's four seconds are up.
  await p.voice({ state: 'recording', recording_id: 2, capturing: true });
  await p.emit('alert', false);
  await p.voice({ state: 'working', recording_id: 2 });
  await p.problem(2);
  await p.advance(1500);
  assert.deepEqual(p.hides(), [], 'round 1 timer fired into round 2');
  await p.advance(3000);
  assert.deepEqual(p.hides(), [{ recordingId: 2, state: 'retry' }]);
});

test('a new alert in the same round starts its own four seconds', async () => {
  const p = wholePage();
  await p.settle();
  await p.problem(1);
  await p.advance(3999);
  // Just before it would go, the same round moves from retry to an error, with its own alert.
  await p.problem(1, 'error');
  await p.advance(1);
  assert.deepEqual(p.hides(), []);
  await p.advance(3999);
  assert.deepEqual(p.hides(), [{ recordingId: 1, state: 'error' }]);
});

test('the pointer on the alert keeps it, and leaving starts the four seconds again', async () => {
  const p = wholePage();
  await p.settle();
  await p.problem(3);
  p.pointer(true);
  await p.advance(10000);
  assert.deepEqual(p.hides(), []);
  p.pointer(false);
  await p.advance(3900);
  assert.deepEqual(p.hides(), []);
  await p.advance(300);
  assert.deepEqual(p.hides(), [{ recordingId: 3, state: 'retry' }]);
});

test('an alert Rust refuses to put away stays in sight', async () => {
  const p = wholePage();
  await p.settle();
  p.answerHide(false);
  await p.problem(4);
  await p.advance(4200);
  assert.equal(p.hides().length, 1);
  assert.ok(!p.gone());
});

test('collapsing asks Rust at once, and a copy that is overtaken by a newer round puts nothing away', async () => {
  const p = wholePage();
  await p.settle();
  await p.voice({ state: 'done', recording_id: 5, waiting: true, text: '甲' });
  await p.emit('layout', 'editor');
  p.click('collapse');
  await p.settle();
  // No fade to wait for.
  assert.deepEqual(p.hides(), [{ recordingId: 5 }]);
  assert.deepEqual(p.hideTimes(), [0]);
  // A copy puts the text away a moment later; a result from a newer round in between, without a recording,
  // such as a recognised file, is not put away.
  await p.voice({ state: 'done', recording_id: 6, waiting: true, text: '乙' });
  p.click('copy-all');
  await p.advance(50);
  await p.voice({ state: 'done', recording_id: 7, waiting: true, text: '丙' });
  await p.advance(1000);
  assert.deepEqual(p.hides(), [{ recordingId: 5 }]);
});
