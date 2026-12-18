const fs=require('fs'),test=require('node:test'),assert=require('node:assert/strict');
const c=fs.readFileSync('app/ui/style.css','utf8');
const b=c.split('/* Keep the same button and drag target.')[1].split('/* The only motion')[0];
const selectors=b.match(/\.capsule\[data-layout="docked"\]\[data-state="idle"\]:not\(:hover, :focus-within\) (\.bar::before|\.key)/g);
test('only docked idle artwork dims; the mic input target, visibility, and size are not altered',()=>{
assert.equal(selectors.length,6);
assert.match(b,/opacity: 0\.3/);
assert.doesNotMatch(b,/pointer-events|visibility|display:|\.mic|width:|height:|transform:/);
});
test('hover and keyboard or mouse focus remove both idle declarations; touch-only does not dim',()=>{
assert.match(b,/@media \(hover: hover\) \{/); assert(selectors.every(x=>x.includes(':not(:hover, :focus-within)')));
});
test('ordinary fade uses the existing token, with no motion under reduced motion and no dim under reduced transparency',()=>{
assert.match(b,/@media \(hover: hover\) and \(prefers-reduced-motion: no-preference\)/);
assert.match(b,/transition: opacity var\(--motion-fast\) ease-out/);
assert.match(b,/@media \(prefers-reduced-transparency: reduce\)[\s\S]+opacity: 1;\s+transition: none/);
});
