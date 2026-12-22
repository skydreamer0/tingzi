// The window only shows state; recording, recognition and insertion all happen in the Rust side.
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const capsule = document.querySelector('.capsule');
const byId = id => document.getElementById(id);
const mic = byId('mic'), status = byId('status'), detail = byId('detail'), level = byId('level'), editor = byId('text');
const micLabels = { recording: '停止錄音', working: '辨識中', retry: '改用本機辨識' };
const streamingPreview = byId('streaming-preview');
const announcement = byId('announcement');
function say(node, value) { if (node.textContent !== value) node.textContent = value; }
const note = byId('note'), cancel = byId('cancel'), again = byId('again');
let pointerInside = false;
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

let voice = { state: 'idle', recording_id: 0, capturing: false, waiting: false, message: '', text: '' };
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
const CARD_MS = motion('fast', 140);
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
  key.style.setProperty('--voice', ripple(shown).toFixed(3));
  frame = 0;
  if (voice.capturing) wake();
}

// Runs only while the strokes follow the voice; style.css does everything else.
function wake() {
  if (still.matches || frame) return;
  frame = requestAnimationFrame(follow);
}

function startBars() {
  heard = shown = 0;
  wake();
}

function stopBars() {
  heard = shown = 0;
  level.style.transform = '';
  key.style.removeProperty('--level');
  key.style.removeProperty('--voice');
}

// The small mark's own scale: `level` is square-rooted, and 72 dB of range lets quiet speech move it too
// (-40 dBFS gives 0.44 of the full height). Anything below that range leaves its strokes low.
function ripple(level) {
  return Math.max(0, 1 + 40 * Math.log10(level) / 72);
}

// Rust makes room under the mark for the time and the cancel button while the pointer is on it.
// The window stays small otherwise, since even its clear parts take the clicks of what is behind them.
let peeking = false, peekTimer = 0;
function syncPeek() {
  clearTimeout(peekTimer);
  const on = pointerInside && capsule.dataset.layout === 'compact' && dictating(voice.state);
  if (on === peeking || (!on && !dictating(voice.state))) return;
  // Leaving gets a moment, so brushing past the edge does not close it.
  peekTimer = setTimeout(async () => {
    peeking = on;
    // Refused while the window is dragged; ask again for whatever is right once it has been put down.
    if (await invoke('peek', { on }) === false) {
      peeking = !on;
      clearTimeout(peekTimer);
      peekTimer = setTimeout(syncPeek, 120);
    }
  }, on ? 0 : 250);
}

// The mark dips once, as if a key had been pressed.
function tap() {
  if (still.matches) return;
  clearTimeout(tapTimer);
  mic.classList.add('tap');
  tapTimer = setTimeout(() => mic.classList.remove('tap'), CARD_MS);
}

// Only the time shows; the red mark or outline and its movement already say it is recording.
function elapsed() {
  const seconds = Math.floor((performance.now() - recordingSince) / 1000);
  return `${String(Math.floor(seconds / 60)).padStart(2, '0')}:${String(seconds % 60).padStart(2, '0')}`;
}

// The outline's colour follows only what Rust reports. Red starts once the microphone is really taking
// sound, not while it is being opened; text waiting because it was not typed in, and problems, are amber.
function edgeFor({ state, capturing, waiting }) {
  if (state === 'recording') return capturing ? 'recording' : '';
  if (state === 'working') return 'working';
  if (state === 'retry' || state === 'error') return 'attention';
  if (state === 'done' && waiting) return 'attention';
  return '';
}

// The small panel has room for about six characters, so each outcome there gets its own short name.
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

// A problem gets six characters at most beside its retry button. The first match names it, so the more
// telling causes come first; the whole sentence, with what to do about it, is in the tooltip and the bar.
const PROBLEMS = [
  [/先選取/, '請先選文字'], [/填好 AI 潤稿/, '需要設定潤稿'], [/改寫/, '沒有改寫'],
  [/快捷鍵/, '快捷鍵被占用'], [/觸發鍵/, '觸發鍵不能用'],
  [/找不到麥克風/, '找不到麥克風'], [/斷線/, '麥克風斷線'], [/錄音中斷/, '錄音中斷'],
  [/麥克風|取樣格式|無法(開始|啟動)(新)?錄音/, '無法錄音'],
  [/太短/, '錄音太短'], [/太大|分段錄/, '錄音太長'], [/沒有錄到|沒有聲音/, '沒有聲音'],
  [/沒有聽到|(沒有|未)辨識到|未回傳/, '沒有辨識到'],
  [/音檔/, '音檔無法辨識'], [/未開放/, '這版未開放'], [/下載模型/, '需下載模型'],
  [/登入/, '需要登入'], [/逾時/, '等候逾時'], [/網路|代理|連不上|連線|中斷/, '連線失敗'],
  [/網址|金鑰|模型名稱/, '檢查辨識設定'], [/本機/, '本機辨識失敗'], [/線上/, '線上辨識失敗'],
];
function shortProblem(message) {
  return PROBLEMS.find(([cause]) => cause.test(message))?.[1] || '需要處理';
}

function render() {
  // The timer also runs when reduced motion disables animation frames.
  releaseStaleLevel();
  const { state, message, text } = voice;
  capsule.dataset.state = state;
  capsule.toggleAttribute('data-capturing', state === 'recording' && voice.capturing);
  const edge = edgeFor(voice);
  if (edge) capsule.dataset.edge = edge; else delete capsule.dataset.edge;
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
    : state === 'recording' && capturing ? elapsed()
    : slim && state === 'working' ? '辨識中…'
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
  mic.setAttribute('aria-disabled', String(state === 'working'));
  // The small mark has no room for a warning, so a substituted microphone is named in its tooltip.
  mic.title = state === 'recording' && substitute ? `${substitute}・${micLabels.recording}` : mic.getAttribute('aria-label');
  const discard = state === 'recording' ? '取消錄音' : state === 'working' ? '取消辨識' : '捨棄這段錄音';
  byId('discard').title = discard;
  byId('discard').setAttribute('aria-label', discard);
  if (state !== 'recording') level.style.transform = '';
  // The panel has its own button for what the message says to click.
  const problem = state === 'error' || state === 'retry';
  say(note, problem ? shortProblem(result.replace(/・點圖示改用本機辨識$/, '')) : state === 'working' ? '辨識中' : shown);
  note.title = problem ? result : state === 'recording' ? substitute : '';
  cancel.setAttribute('aria-label', discard);
  again.title = state === 'retry' ? '改用本機辨識' : '重新錄音';
  again.setAttribute('aria-label', `重試：${again.title}`);
  wake();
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
  // A new dictation stops a put-away that was under way, and one the page was about to start.
  if (dictating(next.state) && (!dictating(was) || (was === 'working' && next.state === 'recording'))) {
    focusRequest = null;
    round++;
    capsule.classList.remove('card-closing');
  }
  voice = next;
  if (editor.value !== next.text) editor.value = next.text;
  render();
  syncPeek();
  if (held) {
    bars.forEach((bar, index) => { bar.style.transform = held[index]; });
    void key.getBoundingClientRect();
    requestAnimationFrame(() => bars.forEach(bar => bar.style.removeProperty('transform')));
  }
}

// A short confirmation, such as "copied", that gives the mark back afterwards.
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

// Which edge the mark is on, or whether it is in the middle, and whether the rest opens above it.
function setSide(side) {
  capsule.dataset.side = side.left ? 'left' : 'right';
  capsule.dataset.above = String(side.above);
  capsule.dataset.centre = String(Boolean(side.centre));
}

const wait = ms => new Promise(done => setTimeout(done, ms));
// Counts the put-aways asked for; a newer one, a new dictation or typing makes an older one stand down.
let round = 0;

// The bar and the editor appear and go with a short fade (motion.fast in tokens.css); the small mark
// goes back to grey, or fades where it does not stay, in the same time. Rust hides the window or changes its shape after that (COMPACT_OUT_MS in layout.rs).
let fadeTimer = 0;
function fadeIn() {
  clearTimeout(fadeTimer);
  capsule.classList.remove('fade-in', 'fade-out');
  if (still.matches) return;
  void capsule.offsetWidth;
  capsule.classList.add('fade-in');
  fadeTimer = setTimeout(() => capsule.classList.remove('fade-in'), CARD_MS + 60);
}
function fadeOut() {
  clearTimeout(fadeTimer);
  capsule.classList.remove('fade-in');
  capsule.classList.add('fade-out');
}

// Back to the resting mark or out of sight, whichever the user chose. The window fades first; a dictation that has started meanwhile keeps it. Rust also checks that the round it is asked to put
// away is still the current one, so a request that arrives late cannot clear a newer round.
async function goHome(delay = 0) {
  const mine = ++round;
  const recordingId = voice.recording_id;
  if (delay) await wait(delay);
  if (mine !== round || voice.recording_id !== recordingId) return;
  const fading = !still.matches && !dictating(voice.state);
  const from = capsule.dataset.layout;
  if (fading) {
    fadeOut();
    await wait(CARD_MS);
    if (mine !== round || voice.recording_id !== recordingId) { capsule.classList.remove('fade-out'); return; }
  }
  const done = await invoke('hide_capsule', { recordingId });
  if (done === false) { capsule.classList.remove('fade-out'); return; }
  // Rust answers with a new shape or by hiding the window; if it did neither, the window stays in sight.
  if (fading) setTimeout(() => {
    if (capsule.dataset.layout === from && !capsule.classList.contains('gone')) capsule.classList.remove('fade-out');
  }, 120);
}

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
  if (target === recent && capsule.dataset.layout === 'editor') loadRecent();
  focusRequest = target;
  focusRequestedEditor();
}

// Rust lets the mark settle before it shrinks or hides the window.
function compactOut() {
  if (capsule.dataset.layout === 'compact' || capsule.dataset.layout === 'docked') fadeOut();
}

function setLayout(shape) {
  const was = capsule.dataset.layout;
  const appearing = capsule.classList.contains('gone') || capsule.classList.contains('fade-out');
  capsule.classList.remove('gone', 'card-closing');
  // The editor opening from the pill fades in only its card; anything else new fades in whole.
  if (shape === 'editor' && was === 'bar' && !appearing) {
    if (!still.matches) {
      capsule.classList.add('card-opening');
      setTimeout(() => capsule.classList.remove('card-opening'), CARD_MS + 60);
    }
  } else if (appearing || was !== shape) {
    fadeIn();
  }
  capsule.dataset.layout = shape;
  if (shape === 'bar' && was !== 'bar') streamingPreview.scrollTop = streamingPreview.scrollHeight;
  render();
  syncPeek();
  if (shape === 'editor') {
    if (was !== 'editor') loadRecent();
    focusRequestedEditor();
  }
}

function setPointer(inside) {
  pointerInside = inside;
  syncPeek();
}
document.documentElement.addEventListener('pointerenter', () => setPointer(true));
document.documentElement.addEventListener('pointerleave', () => setPointer(false));

// Copying is usually the last thing done with the text, so the window then goes by itself.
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
  // The mark is so small that a quick drag leaves it before the first move is reported.
  mic.setPointerCapture(event.pointerId);
});
mic.addEventListener('pointermove', event => {
  if (!pressAt || dragged || !(event.buttons & 1)) return;
  if (Math.hypot(event.screenX - pressAt.x, event.screenY - pressAt.y) < 5) return;
  dragged = true;
  pressAt = null;
  mic.releasePointerCapture(event.pointerId);
  appWindow.startDragging();
});
mic.addEventListener('pointerup', () => { pressAt = null; });
mic.addEventListener('click', event => {
  if (dragged) { dragged = false; event.preventDefault(); return; }
  // Stopping is done; only the cancel button throws the words away. Rust checks this again.
  if (voice.state !== 'working') invoke('toggle_recording');
});
// The small mark has no buttons beside it, so a right-click opens the full bar.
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
cancel.addEventListener('click', () => invoke('discard_result'));
again.addEventListener('click', () => invoke('toggle_recording'));
byId('convert').addEventListener('click', () => invoke('convert_clipboard_script'));
byId('settings').addEventListener('click', () => invoke('open_settings'));
editor.addEventListener('input', () => { round++; voice.text = editor.value; invoke('set_preview', { text: editor.value }); });
document.addEventListener('keydown', event => { if (event.key === 'Escape' && capsule.dataset.layout === 'editor') goHome(); });

listen('notice', event => notice(event.payload));
listen('microphone', event => { substitute = event.payload; render(); });
listen('compact-out', compactOut);
listen('peek', event => { peeking = Boolean(event.payload); capsule.toggleAttribute('data-peek', peeking); });
// A problem opens a panel under the mark; layout.rs sends this with every shape.
// It holds no text that could be lost, so it fades and goes by itself after a few seconds, unless the
// pointer is on it; the tray brings it back. ALERT_MS gives time to click the retry button.
const ALERT_MS = 4000;
let alertTimer = 0;
// The round and state the alert on screen belongs to, and a count of alerts shown. A timer only puts away
// the alert it was started for: a new alert, a new round or a new state makes it stand down, before and
// after the fade, and Rust checks the round and state again before it clears anything.
let alertFor = null, alertShown = 0;
function alertLater() {
  clearTimeout(alertTimer);
  if (!capsule.hasAttribute('data-alert') || !alertFor) return;
  const mine = alertShown, { recording_id: recordingId, state } = alertFor;
  const current = () => mine === alertShown && capsule.hasAttribute('data-alert')
    && voice.recording_id === recordingId && voice.state === state;
  alertTimer = setTimeout(async () => {
    if (!current()) return;
    if (pointerInside) return alertLater();
    compactOut();
    await wait(still.matches ? 0 : CARD_MS);
    if (!current()) { capsule.classList.remove('fade-out'); return; }
    if (await invoke('hide_capsule', { recordingId, state }) === false) capsule.classList.remove('fade-out');
  }, ALERT_MS);
}
listen('alert', event => {
  const on = Boolean(event.payload);
  capsule.toggleAttribute('data-alert', on);
  alertShown++;
  alertFor = on ? { recording_id: voice.recording_id, state: voice.state } : null;
  alertLater();
});
document.documentElement.addEventListener('pointerleave', () => alertLater());
// Captions open the mark's window once there are words to read; layout.rs resizes the window around them.
listen('captions', event => {
  capsule.toggleAttribute('data-captions', Boolean(event.payload));
  if (event.payload) streamingPreview.scrollTop = streamingPreview.scrollHeight;
});
listen('hidden', () => { clearTimeout(fadeTimer); capsule.classList.remove('fade-in', 'fade-out'); capsule.removeAttribute('data-captions'); capsule.removeAttribute('data-peek'); capsule.classList.add('gone'); pointerInside = peeking = false; });
// A dictation started with the editor open: its card fades first, then Rust shrinks the window to the mark.
listen('shorten', () => { if (!still.matches && capsule.dataset.layout === 'editor') capsule.classList.add('card-closing'); });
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
  if (!liveFields.has('voice')) receive({ state: facts.state, recording_id: facts.recording_id, capturing: facts.capturing, waiting: facts.waiting, message: facts.message, text: facts.text });
  receiveStreamingPreview(facts.streaming_preview); // It already rejects snapshots older than its event version.
});
