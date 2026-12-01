// Real product DOM; controlled Tauri replies. No foreground app, microphone or system clipboard.
import { runDomSmoke } from './run-dom-smoke.mjs';

const preload = reducedMotion => String.raw`
const expectReducedMotion = ${reducedMotion};
const handlers = new Map(), calls = [], deferred = new Map(), order = [];
const trace = event => order.push(event + '@' + Math.round(performance.now()));
const emit = (name,payload) => handlers.get(name)({payload});
window.__TAURI__ = {
  event: { async listen(name, fn){ handlers.set(name, fn); } },
  core: { async invoke(name, args) {
    calls.push([name, args]);
    if (name === 'arrange') trace('arrange:' + args?.shape + ':r' + args?.revision);
    if (name === 'facts') return {revision:1,platform:'macos', side:{left:false,above:false}, layout:'docked', state:'idle',
      message:'', text:'', text_size:20, shortcut:'F8', streaming_preview:{version:0,recording_id:null,sentences:[],pending:0,fallback:false}};
    if (name === 'history_list') return [];
    if (name === 'home' || name === 'copy_preview') return new Promise(resolve => deferred.set(name,resolve));
    if (name !== 'arrange' && name !== 'set_preview' && name !== 'history_use') throw Error('unexpected: '+name);
  }},
  window:{getCurrentWindow:()=>({})}
};`;
const verify = String.raw`
(async () => {
  const output = document.getElementById('smoke'), checks = [], failures = [];
  function check(ok,name){ checks.push(name); if(!ok) failures.push(name); }
  const waitFor = ms => new Promise(r=>setTimeout(r,ms));
  let revision = 0;
  const say = (state,text='')=>emit('voice',{state,text,message:'',revision:++revision});
  const count = name=>calls.filter(([op])=>op===name).length;
  const click = id=>document.getElementById(id).click();
  const tray = document.querySelector('.capsule'), field = document.querySelector('#text');
  const motionQuery = matchMedia('(prefers-reduced-motion: reduce)');
  const animation = () => getComputedStyle(document.querySelector('.editor')).animationName;
  // Observe the class as fold() sets it, before the native resize. Don't guess how long
  // Chromium takes to begin the animation on a CI runner.
  function cardFoldStarted() {
    return new Promise((resolve, reject) => {
      const watch = new MutationObserver(() => {
        if (!tray.classList.contains('card-closing')) return;
        clearTimeout(timeout); watch.disconnect();
        resolve(animation());
      });
      const timeout = setTimeout(() => {
        watch.disconnect(); reject(Error('editor fold never became active'));
      }, 1000);
      watch.observe(tray,{attributes:true,attributeFilter:['class']});
    });
  }
  const report = lead => lead + ' [media=' + (motionQuery.matches ? 'reduce' : 'no-preference') + '; ' + order.join(', ') + ']';
  function finish(txt){say('done',txt); emit('layout','editor');}
  try {
    await waitFor(5);
    check(motionQuery.matches === expectReducedMotion,'browser honors forced motion preference');
    finish('第一輪');
    check(field.value==='第一輪','live state wins even if startup facts carried its revision');
    click('collapse');
    const staleHome = deferred.get('home');
    say('recording'); emit('layout','bar');
    trace('recording-before-stale-home:r' + revision);
    staleHome('docked');
    await waitFor(220);
    check(count('arrange')===0,'late home reply must not hide new recording');
    emit('closing');
    check(!tray.classList.contains('closing'),'queued native auto-fold cannot hide a recording');
    finish('收到結果');
    click('copy-all');
    const outstandingHome = count('home');
    field.value='重新編輯 ECG🙂'; field.dispatchEvent(new Event('input',{bubbles:true}));
    deferred.get('copy_preview')(true);
    await waitFor(5);
    check(count('home')===outstandingHome,'late copy reply must not start dismissal after a draft edit');
    check(field.value==='重新編輯 ECG🙂','edited text survived');
    field.setSelectionRange(1,3);
    emit('preview-paste-feedback',[revision,'過期貼上確認']);
    emit('voice',{state:'done',text:'收到結果',message:'已送出貼上鍵',revision});
    check(field.value==='重新編輯 ECG🙂' && field.selectionStart===1 && field.selectionEnd===3,'old or duplicate acknowledgment cannot replace an edited draft or its selection');
    calls.length=0;
    document.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',isComposing:true,bubbles:true}));
    check(count('home')===0,'IME Escape belongs to candidate selection');
    document.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',keyCode:229,bubbles:true}));
    check(count('home')===0,'legacy IME processing key does not dismiss');
    const beforeEscape = count('home');
    document.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true}));
    check(count('home')===beforeEscape+1,'plain Escape still collapses the result');
    if (!expectReducedMotion) {
      const started = cardFoldStarted();
      deferred.get('home')('docked');
      check((await started)==='card-close','editor has an active CSS card fold');
      trace('card-fold-active');
      check(count('arrange')===0,'no native resize before active fold');
      say('recording');
      trace('recording-during-fold:r' + revision);
      check(!tray.classList.contains('card-closing'),'recording clears the old card fold without waiting for layout');
      emit('layout','bar');
      const tokens = getComputedStyle(document.documentElement);
      const foldMs = ['fast','base'].reduce((ms,key) => ms + parseFloat(tokens.getPropertyValue('--motion-'+key)), 0);
      // Drain both old animation timers so a sneaky late arrange can't pass unseen.
      await waitFor(foldMs + 30);
      check(!tray.classList.contains('closing'),'old card fold must not hide new status strip');
      check(count('arrange')===0,'new recording cancels in-flight card fold');
    } else {
      const dismissalRevision = revision;
      trace('reduced-home-resolved:r' + revision);
      deferred.get('home')('docked');
      await waitFor(0); // Drain only promise work, not the animation durations.
      check(count('arrange')===1 && calls.some(([name,args])=>name==='arrange' && args.shape==='docked' && args.revision===dismissalRevision),'reduced motion immediately arranges the completed draft');
      check(!tray.classList.contains('card-closing') && animation()==='none','reduced motion performs no card animation');
      say('recording'); emit('layout','bar');
      trace('recording-after-valid-dismissal:r' + revision);
      await waitFor(220);
      check(count('arrange')===1 && tray.dataset.state==='recording','reduced motion never re-arranges an already active recording');
    }
    finish('已插入的原文');
    emit('settle',0.025);
    field.value='未貼上的修訂稿'; field.dispatchEvent(new Event('input',{bubbles:true}));
    const afterEdit = count('home');
    emit('settle',0.025); // queued before the edit, delivered afterwards
    await waitFor(55);
    check(count('home')===afterEdit,'edited but not yet inserted text must remain in editor');
    say('working'); finish('這段已插入');
    emit('settle',0.025);
    const beforeCompose = count('home');
    field.dispatchEvent(new CompositionEvent('compositionstart',{bubbles:true}));
    await waitFor(55);
    check(count('home')===beforeCompose,'a pending composition must remain visible');
    field.dispatchEvent(new CompositionEvent('compositionend',{bubbles:true}));
    const eligible = count('home');
    await waitFor(55);
    check(count('home')===eligible+1,'untouched inserted text still auto-collapses after composition');
    deferred.get('home')('bar'); await waitFor(165);
    check(calls.some(([name,args])=>name==='arrange' && args?.shape==='bar' && args.revision===revision),'normal dismissal returns to remembered shape');
    check(!calls.some(([name])=>name==='toggle_recording' || name==='discard_result'),'no recording or discard on dismiss');
    output.textContent = report(failures.length ? 'FAIL '+failures.join('; ') : 'PASS '+checks.length);
  } catch(e) {output.textContent=report('FAIL '+e.message);}
})();`;
for (const reducedMotion of [false,true]) {
  runDomSmoke('index.html','Overlay dismiss',preload(reducedMotion),verify,{reducedMotion});
}
