// The window only shows state; recording, recognition and insertion all happen in the Rust side.
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const capsule = document.querySelector('.capsule');
const byId = id => document.getElementById(id);
const mic = byId('mic'), status = byId('status'), detail = byId('detail'), level = byId('level'), editor = byId('text');
const micLabels = { recording: '停止錄音', working: '取消辨識', retry: '改用本機辨識' };
const streamingPreview = byId('streaming-preview');
const announcement = byId('announcement');
function say(node, value) { if (node.textContent !== value) node.textContent = value; }
let previewVersion = -1;

let previewRecording = null, shownSentences = [];
const pendingLine = document.createElement('p');
pendingLine.className = 'pending';

function receiveStreamingPreview(preview) {
  if (preview.version <= previewVersion) return;
  previewVersion = preview.version;
  const { recording_id, sentences } = preview;
  const newRecording = recording_id !== previewRecording;
  const followTail = newRecording || streamingPreview.hidden ||
    streamingPreview.scrollHeight - streamingPreview.scrollTop - streamingPreview.clientHeight <= 2;
  if (newRecording) {
    streamingPreview.replaceChildren();
    shownSentences = [];
    previewRecording = recording_id;
  }
  capsule.toggleAttribute('data-streaming', recording_id != null);
  // Preserve stable lines (including a screen reader's current line). A
  // revision only replaces text in its own line; none of this types text.
  for (let i = sentences.length; i < shownSentences.length; i++) {
    streamingPreview.children[sentences.length].remove();
  }
  for (let i = 0; i < sentences.length; i++) {
    if (sentences[i] === shownSentences[i]) continue;
    let line = streamingPreview.children[i];
    if (!line || line === pendingLine) {
      line = document.createElement('p');
      streamingPreview.insertBefore(line, pendingLine.parentNode ? pendingLine : null);
    }
    line.textContent = sentences[i];
  }
  shownSentences = sentences;
  if (preview.fallback || preview.pending > 0) {
    const message = preview.fallback ? '停止錄音後會辨識還沒出字的部分' : '辨識中…';
    if (pendingLine.textContent !== message) pendingLine.textContent = message;
    if (!pendingLine.parentNode) streamingPreview.appendChild(pendingLine);
  } else {
    pendingLine.remove();
  }
  streamingPreview.hidden = !streamingPreview.childElementCount;
  if (followTail && !streamingPreview.hidden) streamingPreview.scrollTop = streamingPreview.scrollHeight;
}

let voice = { state: 'idle', recording_id: 0, capturing: false, message: '', text: '' };
let idleText = '點圖示開始錄音';
// What the Zhuyin input method is typing, once it has said so.
let mode = '';
let recordingSince = 0, clock = 0, noticeTimer = 0;
// Set when this recording uses the default microphone because the chosen one could not be used.
let substitute = '';
const key = mic.querySelector('.key');
const still = matchMedia('(prefers-reduced-motion: reduce)');
// Animation times from tokens.css; the numbers after them only stand in if the sheet failed to load.
const motion = (name, fallback) => parseFloat(getComputedStyle(document.documentElement).getPropertyValue(`--motion-${name}`)) || fallback;
const CARD_MS = motion('fast', 140), PILL_MS = motion('base', 200);
// Latest microphone level (square-rooted) and what the bars currently show.
let heard = 0, shown = 0, frame = 0, tapTimer = 0, levelAt = 0;

// Fast attack, slower release, so the bars fall back instead of flickering.
function releaseStaleLevel() {
  if (heard > 0 && performance.now() - levelAt > 150) {
    heard = 0;
    level.style.transform = 'scaleX(0.000)';
  }
}

function follow() {
  releaseStaleLevel();
  shown = Math.max(heard, shown * 0.85);
  key.style.setProperty('--level', shown.toFixed(3));
  frame = requestAnimationFrame(follow);
}

function startBars() {
  heard = shown = 0;
  if (!still.matches && !frame) frame = requestAnimationFrame(follow);
}

function stopBars() {
  cancelAnimationFrame(frame);
  frame = 0;
  heard = shown = 0;
  level.style.transform = '';
  key.style.removeProperty('--level');
}

// The keycap dips once, as if the key had been pressed.
function tap() {
  if (still.matches) return;
  clearTimeout(tapTimer);
  mic.classList.add('tap');
  tapTimer = setTimeout(() => mic.classList.remove('tap'), CARD_MS);
}

function elapsed() {
  const seconds = Math.floor((performance.now() - recordingSince) / 1000);
  return `錄音中 ${String(Math.floor(seconds / 60)).padStart(2, '0')}:${String(seconds % 60).padStart(2, '0')}`;
}

// The slim window has room for about six characters, so each outcome there gets its own short name.
// The whole sentence stays in the tooltip and is what a screen reader hears. Only a sentence that
// starts by saying the text went in counts as inserted; an unconfirmed write never does.
function shortOutcome(message) {
  if (/無法確認/.test(message)) return '未確認輸入';
  if (/^請點複製/.test(message)) return '請手動複製';
  if (/^已(逐句|即時)?(插入|輸入)/.test(message)) return /並複製/.test(message) ? '已輸入並複製' : '已輸入';
  if (/預覽|取回|可編輯/.test(message)) return '保留預覽';
  if (/^已複製/.test(message)) return '已複製';
  return message;
}

function render() {
  // The timer also runs when reduced motion disables animation frames.
  releaseStaleLevel();
  const { state, message, text } = voice;
  capsule.dataset.state = state;
  // With a result, the text is the main line and what happened to it sits above in small type.
  // The open editor already shows the text, so the bar then says only what happened.
  const textInBar = state === 'done' && capsule.dataset.layout === 'bar';
  // The pill is short while dictating, so "click again to cancel" moves to the tooltip.
  const said = state === 'working' ? message.split('・')[0] : message;
  const capturing = voice.capturing;
  // Layout and terminal events travel separately. A compact pill does not prove insertion.
  const result = said || (state === 'done' ? '辨識完成' : idleText);
  const slim = capsule.dataset.layout === 'compact';
  const shown = textInBar ? text
    : state === 'recording' && capturing ? (slim ? elapsed().replace('錄音中', '錄音') : elapsed())
    : slim && state === 'working' ? '辨識中'
    : slim && (state === 'done' || state === 'sent') && said ? shortOutcome(said)
    : result;
  say(status, shown);
  // A visible seconds counter is not a new announcement every half-second.
  say(announcement, state === 'recording' && capturing ? message || '錄音中' : result);
  status.title = textInBar ? text : state === 'recording' && substitute ? `${substitute}。${message}` : message || (shown !== result ? result : '');
  detail.textContent = textInBar ? message : state === 'recording' ? substitute : state === 'idle' && mode ? `注音輸入法：${mode}` : '';
  detail.title = state === 'recording' ? substitute : '';
  mic.setAttribute('aria-pressed', String(state === 'recording'));
  mic.setAttribute('aria-label', micLabels[state] || '開始錄音');
  mic.title = mic.getAttribute('aria-label');
  if (state !== 'recording') level.style.transform = '';
}

const dictating = state => state === 'recording' || state === 'working';
const bars = [...key.querySelectorAll('.key-bar')];

function receive(next) {
  if (next.recording_id < voice.recording_id) return;
  const was = voice.state;
  // Recognition is over: the bars ease back from wherever the wave left them, rather than jump.
  const held = was === 'working' && next.state !== 'working' && !still.matches ? bars.map(bar => getComputedStyle(bar).transform) : null;
  const capturing = next.state === 'recording' && next.capturing;
  const wasCapturing = was === 'recording' && voice.capturing;
  if (capturing && (!wasCapturing || next.recording_id !== voice.recording_id)) {
    clearInterval(clock);
    recordingSince = performance.now();
    clock = setInterval(render, 500);
    startBars();
    tap();
  } else if (!capturing) {
    clearInterval(clock);
    substitute = '';
    if (wasCapturing) { stopBars(); tap(); }
    else if (next.state === 'done' && was !== 'done') tap();
  }
  if (next.state !== 'done') stopSettling();
  // A new dictation stops a fold that was under way, and one the page was about to start.
  if (dictating(next.state) && (!dictating(was) || (was === 'working' && next.state === 'recording'))) {
    focusRequest = null;
    round++;
    capsule.classList.remove('closing', 'card-closing');
  }
  // A dictation that ends before its pill has shortened gives the pill back whole.
  if (!dictating(next.state)) capsule.classList.remove('shortening');
  voice = next;
  if (editor.value !== next.text) editor.value = next.text;
  render();
  if (held) {
    bars.forEach((bar, index) => { bar.style.transform = held[index]; });
    void key.getBoundingClientRect();
    requestAnimationFrame(() => bars.forEach(bar => bar.style.removeProperty('transform')));
  }
}

// A short confirmation, such as "copied", that gives the line back afterwards.
function notice(text) {
  clearTimeout(noticeTimer);
  say(detail.textContent ? detail : status, text);
  say(announcement, text);
  noticeTimer = setTimeout(render, 2000);
}

// Recent dictations, newest first; choosing one brings its text back into the editor. A refined dictation is
// followed by the text as it was before refinement, so the two can be compared.
const recent = byId('history');
const shortened = (text) => (text.length > 18 ? text.slice(0, 18) + '…' : text);
let historyRead = 0;
async function loadRecent() {
  const mine = ++historyRead;
  // The choices are keyed by list index. Do not expose old indices during a refresh.
  recent.replaceChildren(new Option('讀取紀錄中…', ''));
  let items;
  try { items = await invoke('history_list'); }
  catch {
    if (mine === historyRead) recent.replaceChildren(new Option('無法讀取最近紀錄', ''));
    return;
  }
  if (mine !== historyRead) return;
  recent.replaceChildren(new Option('最近紀錄…', ''), ...items.flatMap((item, index) => {
    const time = new Date(item.at * 1000).toLocaleTimeString('zh-TW', { hour: '2-digit', minute: '2-digit', hour12: false });
    const options = [new Option(`${time}${item.inserted ? '' : '（未貼上）'} ${shortened(item.text)}`, String(index))];
    if (item.before) options.push(new Option(`　└ 潤稿前 ${shortened(item.before)}`, `${index}:before`));
    return options;
  }));
}
recent.addEventListener('change', () => {
  if (recent.value !== '') {
    const [index, which] = recent.value.split(':');
    invoke('history_use', { index: Number(index), before: which === 'before' });
  }
  recent.value = '';
});

// Which edge the keycap is on, and whether the editor card opens above the pill.
function setSide(side) {
  capsule.dataset.side = side.left ? 'left' : 'right';
  capsule.dataset.above = String(side.above);
}

// Everything folds back the way it came: the card into the pill, then the pill into the keycap.
// The window only shrinks once the fold has played. Both times come from tokens.css, which style.css
// animates with too; layout.rs checks that its own copy of the pill's time matches.
const wait = ms => new Promise(done => setTimeout(done, ms));
const timers = { grow: 0, card: 0, compact: 0 };
// Counts the put-aways asked for; a newer one, a new dictation or typing makes an older one stand down.
let round = 0;

// Plays the fold from the current shape towards `to`; resolves when the window may shrink.
async function fold(to, mine = round) {
  const from = capsule.dataset.layout;
  if (still.matches || from === to || from === 'docked') return;
  capsule.classList.remove('opening', 'card-opening');
  if (from === 'editor') {
    capsule.classList.add('card-closing');
    await wait(CARD_MS);
    if (mine !== round || capsule.dataset.layout !== from) return;
  }
  if (to === 'docked') {
    capsule.style.setProperty('--shown', '72px');
    capsule.classList.add('closing');
    await wait(PILL_MS);
  }
}

// A dictation started with the pill or the editor open: the card rolls up into the pill, then the pill's far end
// folds back to `width`, the short pill's length. The Rust side shrinks the window once both have played.
async function shorten(width) {
  if (still.matches) return;
  capsule.classList.remove('opening', 'card-opening');
  if (capsule.dataset.layout === 'editor') {
    const mine = round;
    capsule.classList.add('card-closing');
    await wait(CARD_MS);
    if (mine !== round || capsule.dataset.layout !== 'editor' || !dictating(voice.state)) return;
  }
  capsule.style.setProperty('--shown', `${width}px`);
  capsule.classList.add('shortening');
}

// Folds the window back to `to`, after `delay` so a confirmation such as "copied" can be read.
async function putAway(to, delay = 0) {
  stopSettling();
  const mine = ++round;
  if (delay) await wait(delay);
  if (mine !== round || capsule.dataset.layout === to) return;
  await fold(to, mine);
  if (mine === round) invoke('arrange', { shape: to });
}

// Back to the keycap or the pill, whichever the user had before the dictation opened the window.
async function goHome(delay = 0) {
  const mine = ++round;
  if (delay) await wait(delay);
  if (mine === round) await invoke('hide_capsule');
}

// The window has already grown when this runs, so the pill is clipped back to its old width and opens from there.
let width = innerWidth;
addEventListener('resize', () => {
  const from = width;
  width = innerWidth;
  // The window has shrunk to the folded pill, which now fills it.
  if (innerWidth < from) capsule.classList.remove('shortening');
  if (innerWidth <= from || still.matches || capsule.dataset.layout === 'compact') return;
  capsule.classList.remove('closing', 'card-closing', 'opening', 'shortening');
  capsule.style.setProperty('--shown', `${from}px`);
  void capsule.offsetWidth;
  capsule.classList.add('opening');
  clearTimeout(timers.grow);
  timers.grow = setTimeout(() => capsule.classList.remove('opening'), PILL_MS + 60);
});

// Only explicit interaction may move the keyboard. Automatic previews (even repeated
// layout events) leave the person's input field or currently chosen control alone.
let focusRequest = null;
function focusRequestedEditor() {
  if (!focusRequest || capsule.dataset.layout !== 'editor') return;
  focusRequest.focus({ preventScroll: true });
  focusRequest = null;
}
function requestEditor(target) {
  // An explicit re-open wins even when the shape was already Editor and a
  // previous copy is still waiting before hiding it.
  round++;
  stopSettling();
  if (target === recent && capsule.dataset.layout === 'editor') loadRecent();
  focusRequest = target;
  focusRequestedEditor();
}

// The small pill fades in when it appears: from hidden, or from another shape.
function compactIn() {
  capsule.classList.remove('gone', 'compact-out', 'compact-in');
  if (still.matches) return;
  void capsule.offsetWidth;
  capsule.classList.add('compact-in');
  clearTimeout(timers.compact);
  timers.compact = setTimeout(() => capsule.classList.remove('compact-in'), CARD_MS + 60);
}

// Rust hides the window once this has played (COMPACT_OUT_MS in layout.rs).
function compactOut() {
  if (capsule.dataset.layout !== 'compact') return;
  clearTimeout(timers.compact);
  capsule.classList.remove('compact-in');
  capsule.classList.add('compact-out');
}

function setLayout(shape) {
  const was = capsule.dataset.layout;
  const appearing = capsule.classList.contains('gone') || capsule.classList.contains('compact-out');
  capsule.classList.remove('closing', 'card-closing');
  if (shape === 'compact') {
    capsule.classList.remove('opening', 'card-opening', 'shortening');
    if (was !== 'compact' || appearing) compactIn();
  } else {
    clearTimeout(timers.compact);
    capsule.classList.remove('gone', 'compact-in', 'compact-out');
  }
  // The card unrolls out of the pill, downwards or upwards, as it folds back in.
  if (shape === 'editor' && was !== 'editor' && !still.matches) {
    capsule.classList.add('card-opening');
    clearTimeout(timers.card);
    timers.card = setTimeout(() => capsule.classList.remove('card-opening'), PILL_MS + 60);
  }
  capsule.dataset.layout = shape;
  if (shape === 'bar' && was !== 'bar') streamingPreview.scrollTop = streamingPreview.scrollHeight;
  render();
  if (shape === 'editor') {
    if (was !== 'editor') loadRecent();
    focusRequestedEditor();
  }
}

// When the preview opened over text that was already inserted, it folds back by itself once the user has
// left it alone for a while. Using the window (pointing, typing, scrolling, the recent list) starts the
// wait again; the Rust side says how long it is, and only for text that was inserted.
let settleMs = 0, settleTimer = 0, pointerInside = false;
function settleLater() {
  clearTimeout(settleTimer);
  if (settleMs) settleTimer = setTimeout(settle, settleMs);
}
function settle() {
  if (!settleMs || voice.state !== 'done' || capsule.dataset.layout !== 'editor') return stopSettling();
  // Still being read or chosen from: wait another round.
  if (pointerInside || document.activeElement === recent) return settleLater();
  goHome();
}
function stopSettling() {
  clearTimeout(settleTimer);
  settleMs = 0;
}
for (const type of ['pointerdown', 'pointermove', 'keydown', 'wheel', 'input', 'change']) {
  document.addEventListener(type, () => { if (settleMs) settleLater(); }, { capture: true, passive: true });
}
document.documentElement.addEventListener('pointerenter', () => { pointerInside = true; });
document.documentElement.addEventListener('pointerleave', () => { pointerInside = false; if (settleMs) settleLater(); });

// Copying is usually the last thing done with the text, so the window then folds back by itself.
async function copyAndPutAway() {
  const mine = round;
  if (await invoke('copy_preview') && mine === round && voice.state === 'done') goHome(700);
}

// Dragging the button moves the window; a press that stays put is a click.
const appWindow = window.__TAURI__.window.getCurrentWindow();
let pressAt = null, dragged = false;
mic.addEventListener('pointerdown', event => {
  if (event.button !== 0) return;
  pressAt = { x: event.screenX, y: event.screenY };
  dragged = false;
});
mic.addEventListener('pointermove', event => {
  if (!pressAt || dragged || !(event.buttons & 1)) return;
  if (Math.hypot(event.screenX - pressAt.x, event.screenY - pressAt.y) < 5) return;
  dragged = true;
  pressAt = null;
  appWindow.startDragging();
});
mic.addEventListener('pointerup', () => { pressAt = null; });
mic.addEventListener('click', event => {
  if (dragged) { dragged = false; event.preventDefault(); return; }
  invoke('toggle_recording');
});
// The docked button has no others beside it, so a right-click opens the full bar.
mic.addEventListener('contextmenu', event => { event.preventDefault(); invoke('arrange', { shape: 'bar' }); });
byId('copy').addEventListener('click', copyAndPutAway);
byId('copy-all').addEventListener('click', copyAndPutAway);
byId('edit').addEventListener('click', async () => {
  requestEditor(editor);
  try { await invoke('arrange', { shape: 'editor' }); }
  catch { focusRequest = null; }
});
byId('collapse').addEventListener('click', () => goHome());
byId('dock').addEventListener('click', () => goHome());
byId('discard').addEventListener('click', () => invoke('discard_result'));
byId('convert').addEventListener('click', () => invoke('convert_clipboard_script'));
byId('settings').addEventListener('click', () => invoke('open_settings'));
editor.addEventListener('input', () => { round++; voice.text = editor.value; invoke('set_preview', { text: editor.value }); });
document.addEventListener('keydown', event => { if (event.key === 'Escape' && capsule.dataset.layout === 'editor') goHome(); });

listen('settle', event => { settleMs = Number(event.payload) * 1000; settleLater(); });
listen('notice', event => notice(event.payload));
listen('microphone', event => { substitute = event.payload; render(); });
listen('closing', () => fold('docked'));
listen('compact-out', compactOut);
// A problem grows the slim outline to two lines; layout.rs sends this with every shape.
// It holds no text that could be lost, so it fades and goes by itself after a few seconds, unless the
// pointer is on it; the tray brings it back. ALERT_MS gives time to click the mark to retry locally.
const ALERT_MS = 4000;
let alertTimer = 0;
function alertLater() {
  clearTimeout(alertTimer);
  if (!capsule.hasAttribute('data-alert')) return;
  const state = voice.state;
  alertTimer = setTimeout(async () => {
    if (!capsule.hasAttribute('data-alert') || voice.state !== state) return;
    if (pointerInside) return alertLater();
    compactOut();
    await wait(still.matches ? 0 : CARD_MS);
    if (capsule.hasAttribute('data-alert') && voice.state === state) invoke('hide_capsule');
  }, ALERT_MS);
}
listen('alert', event => {
  capsule.toggleAttribute('data-alert', Boolean(event.payload));
  alertLater();
});
document.documentElement.addEventListener('pointerleave', () => alertLater());
// Captions open the slim window once there are words to read; layout.rs resizes the window around them.
listen('captions', event => {
  capsule.toggleAttribute('data-captions', Boolean(event.payload));
  if (event.payload) streamingPreview.scrollTop = streamingPreview.scrollHeight;
});
listen('hidden', () => { clearTimeout(timers.compact); capsule.classList.remove('compact-in', 'compact-out'); capsule.removeAttribute('data-captions'); capsule.classList.add('gone'); });
listen('shorten', event => shorten(Number(event.payload)));
// Square root keeps quiet speech visible on the meter.
listen('level', event => {
  if (!voice.capturing || voice.state !== 'recording' || event.payload.recording_id !== voice.recording_id) return;
  levelAt = performance.now();
  heard = Math.sqrt(Math.min(1, Math.max(0, Number(event.payload.peak) || 0)));
  level.style.transform = `scaleX(${heard.toFixed(3)})`;
});

function applyLook(look) {
  const root = document.documentElement;
  if (look.appearance === 1) root.dataset.theme = 'light';
  else if (look.appearance === 2) root.dataset.theme = 'dark';
  else delete root.dataset.theme;
  for (const [name, value] of [['--accent', look.accent?.[0]], ['--on-accent', look.accent?.[1]]]) {
    if (value) root.style.setProperty(name, value); else root.style.removeProperty(name);
  }
  root.style.setProperty('--preview-size', look.text_size + 'px');
  idleText = look.shortcut === '停用' ? '點圖示開始錄音' : `按 ${look.shortcut} 或點圖示開始錄音`;
  render();
}

// Install the live listeners before requesting the first snapshot. A delayed response must not
// overwrite a more recent event in any field, especially a completed transcript or its editor.
const liveFields = new Set();
const initialListener = (name, apply) => listen(name, ({ payload }) => {
  liveFields.add(name);
  apply(payload);
});
const setMode = next => { mode = next; render(); };
Promise.all([
  listen('edit-requested', ({ payload }) => requestEditor(payload === 'history' ? recent : editor)),
  initialListener('voice', receive),
  initialListener('layout', setLayout),
  initialListener('side', setSide),
  initialListener('look', applyLook),
  initialListener('mode', setMode),
  listen('voice-preview', ({ payload }) => receiveStreamingPreview(payload)),
]).then(() => invoke('facts')).then(facts => {
  if (facts.platform === 'macos') byId('paste-last-hint').textContent = 'Option+Shift+Z 再貼上一則';
  if (!liveFields.has('mode')) setMode(facts.mode);
  if (!liveFields.has('look')) applyLook(facts);
  if (!liveFields.has('side')) setSide(facts.side);
  if (!liveFields.has('layout')) {
    // A tray/second-launch Edit can precede listener installation. Its native
    // set_focus() still applies. Restore the caret only if this webview already
    // owns the keyboard and the person has not selected anything else.
    if (facts.layout === 'editor' && document.hasFocus() && document.activeElement === document.body) {
      focusRequest ??= editor;
    }
    setLayout(facts.layout);
  }
  if (!liveFields.has('voice')) receive({ state: facts.state, recording_id: facts.recording_id, capturing: facts.capturing, message: facts.message, text: facts.text });
  receiveStreamingPreview(facts.streaming_preview); // It already rejects snapshots older than its event version.
});
