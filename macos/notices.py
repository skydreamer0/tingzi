"""Write the third-party notices that go inside Tingzi.app, from the output of `cargo metadata`."""
import json
from pathlib import Path
import re
import sys

# The Windows packager already knows which licences have been reviewed and where each package keeps its text.
sys.path.insert(0, str(Path(__file__).resolve().parent.parent / 'windows'))
from package_release import dependency_notices


def notices(metadata_paths, destination):
    # One `cargo metadata` per kind of Mac; a package used by either is listed once.
    metadata = {'workspace_members': [], 'packages': []}
    seen = set()
    for path in metadata_paths:
        part = json.loads(path.read_text(encoding='utf-8-sig'))
        metadata['workspace_members'] += part['workspace_members']
        for item in part['packages']:
            if item['id'] not in seen:
                seen.add(item['id'])
                metadata['packages'].append(item)
    entries = {}
    dependencies = dependency_notices(metadata, entries)
    combined = ['Third-party notices for Tingzi on macOS\n',
                'Rust packages and Git revisions are pinned in Cargo.lock. For packages distributed by crates.io under MPL-2.0, the source is available there.\n',
                'Online recognition uses the third-party codex-asr library: https://github.com/wangnov/codex-asr\n']
    # Only display a reviewed public origin and the revision Cargo actually resolved.
    # Never echo arbitrary metadata URLs (which can include local paths or credentials).
    cpal_revisions = set()
    for item in metadata['packages']:
        if item['name'] == 'cpal':
            pinned = re.fullmatch(r'git\+https://github\.com/RustAudio/cpal(?:\.git)?(?:\?[^#]*)?#([0-9a-f]{40})',
                                  item.get('source') or '')
            if pinned:
                cpal_revisions.add(pinned[1])
    for revision in sorted(cpal_revisions):
        combined.append('macOS audio uses upstream CPAL: https://github.com/RustAudio/cpal/tree/' + revision + '\n')
    for item in dependencies:
        combined.append('\n===== Rust dependency ' + item['name'] + ' ' + item['version'] + ' (' + item['license'] + ') =====\n')
        for name in sorted(item['notices']):
            combined.extend(['\n--- ' + name + ' ---\n', entries[name].decode('utf-8-sig', errors='replace')])
    destination.write_text(''.join(combined), encoding='utf-8')
    print(str(len(dependencies)) + ' packages listed in ' + destination.name)


if __name__ == '__main__':
    if len(sys.argv) < 3:
        sys.exit('usage: notices.py <cargo-metadata.json>... <THIRD-PARTY-NOTICES.txt>')
    notices([Path(arg) for arg in sys.argv[1:-1]], Path(sys.argv[-1]))
