const fs = require('node:fs'), path = require('node:path'), test = require('node:test'), assert = require('node:assert/strict');

const css = fs.readFileSync(path.join(__dirname, '../style.css'), 'utf8');
const block = css.split('/* Idle and docked, the circle is faint')[1].split('@media (forced-colors')[0];
const idle = '.capsule[data-layout="docked"][data-state="idle"]:not(:hover, :focus-within)';

test('only the docked idle circle dims; its button, drag target and size are not altered', () => {
  assert.equal(block.split(idle).length - 1, 2);
  assert.match(block, /opacity: 0\.3/);
  assert.doesNotMatch(block, /pointer-events|visibility|display:|\.mic|width:|height:|transform:/);
});

test('hover and keyboard or mouse focus bring it back; touch-only does not dim', () => {
  assert.match(block, /@media \(hover: hover\) \{\s*\.capsule\[data-layout="docked"\]\[data-state="idle"\]:not\(:hover, :focus-within\) \{ opacity: 0\.3; \}/);
});

test('the change is immediate, and reduced transparency keeps the circle solid', () => {
  assert.doesNotMatch(block, /transition|animation/);
  assert.match(block, /@media \(prefers-reduced-transparency: reduce\) \{\s*[^{]+\{ opacity: 1; \}/);
});

test('the docked circle fills its window, so its corners are the only space around it', () => {
  assert.match(css, /\.capsule\[data-layout="docked"\] \{ border-radius: 50%; \}/);
  assert.match(css, /\.capsule:is\(\[data-layout="compact"\], \[data-layout="docked"\]\) \.mic \{\s*position: absolute;\s*inset: 0;/);
});
