#!/usr/bin/env python3
"""Insert locale keys in sorted position, English value = the key itself.

Usage: insert_locale_keys.py <en.json> <zh-CN.json> <spec.json>

<spec.json> is {"Message key": "中文译文"}. Each key is written to the English
file with the key itself as its value (the repo convention), and to the other
file with the given translation. Keys land at their sorted position, the last
key line loses any trailing comma, and the script ends by asserting that both
files parse and list the same keys in the same order.
"""

import json
import re
import sys

LINE = re.compile(r'^  ("(?:[^"\\]|\\.)*"): ')


def key_of(line):
    match = LINE.match(line)
    return json.loads(match.group(1)) if match else None


def insert(path, entries):
    with open(path, encoding='utf-8') as handle:
        lines = handle.read().split('\n')
    for key, value in entries:
        if any(key_of(line) == key for line in lines):
            sys.exit(f'{path}: key already present: {key!r}')
        entry = (
            '  '
            + json.dumps(key, ensure_ascii=False)
            + ': '
            + json.dumps(value, ensure_ascii=False)
            + ','
        )
        index = next(
            (i for i, line in enumerate(lines)
             if (other := key_of(line)) is not None and other > key),
            None,
        )
        if index is None:
            index = next(
                (i for i, line in enumerate(lines) if line.rstrip() == '}'),
                None,
            )
        if index is None:
            sys.exit(f'{path}: no closing brace, not a locale file?')
        lines.insert(index, entry)
    last = max(i for i, line in enumerate(lines) if key_of(line) is not None)
    if lines[last].endswith(','):
        lines[last] = lines[last][:-1]
    with open(path, 'w', encoding='utf-8') as handle:
        handle.write('\n'.join(lines))


def main():
    if len(sys.argv) != 4:
        sys.exit(__doc__)
    english_path, translated_path, spec_path = sys.argv[1:]
    with open(spec_path, encoding='utf-8') as handle:
        spec = json.load(handle)
    insert(english_path, [(key, key) for key in spec])
    insert(translated_path, [(key, spec[key]) for key in spec])
    with open(english_path, encoding='utf-8') as handle:
        english = json.load(handle)
    with open(translated_path, encoding='utf-8') as handle:
        translated = json.load(handle)
    if list(english) != list(translated):
        sys.exit(f'{english_path} and {translated_path} disagree on key order')
    print(f'{len(spec)} keys inserted, {len(english)} keys, order identical')
    for key in spec:
        print(repr(key), '->', repr(english[key]), '/', repr(translated[key]))


if __name__ == '__main__':
    main()
