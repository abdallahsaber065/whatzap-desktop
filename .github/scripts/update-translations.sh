#!/usr/bin/env bash
# Updates the translation template and catalogs with GNU gettext (xgettext 0.24
# or later, whose Rust reader recognizes our gettext calls). Qualified calls
# such as `crate::i18n::gettext(...)` are normalized in a temporary tree first,
# because xgettext only extracts unqualified calls.
#
# Pass --check to change nothing and fail if the template is out of date.
set -euo pipefail
cd "$(dirname "$0")/../.."

mode=update
merge=(--no-fuzzy-matching)
for arg in "$@"; do
    case "$arg" in
        --check) mode=check ;;
        --fuzzy-matching) merge=() ;;
        *) echo "usage: $0 [--check] [--fuzzy-matching]" >&2; exit 2 ;;
    esac
done

tree=$(mktemp -d)
trap 'rm -rf "$tree"' EXIT
mkdir -p "$tree/assets/i18n"
python3 - "$tree" <<'PYEOF'
import re, sys
from pathlib import Path
tree = Path(sys.argv[1])
potfiles = [line.strip() for line in Path('assets/i18n/POTFILES').read_text().splitlines() if line.strip()]
for rel in potfiles:
    src = Path(rel)
    dst = tree / rel
    dst.parent.mkdir(parents=True, exist_ok=True)
    text = src.read_text()
    text = re.sub(
        r'\b(?:[A-Za-z_][A-Za-z0-9_]*::)+(gettext|ngettext|pgettext|translated)\s*\(',
        lambda m: m.group(1) + '(',
        text,
    )
    dst.write_text(text)
(tree / 'assets/i18n/POTFILES').write_text('\n'.join(potfiles) + '\n')
PYEOF

extracted="$tree/zapfast.pot"
(cd "$tree" && xgettext --language=Rust --from-code=UTF-8 \
    --keyword= --keyword=gettext:2 --keyword=ngettext:2,3 --keyword=pgettext:2c,3 \
    --keyword=translated:2 \
    --add-comments=Translators: \
    --flag=ngettext:2:rust-format --flag=ngettext:3:rust-format \
    --package-name="WhatZap Desktop" \
    --copyright-holder="WhatZap Desktop contributors" \
    --msgid-bugs-address="https://github.com/abdallahsaber065/whatzap-desktop/issues" \
    --files-from=assets/i18n/POTFILES --output="$extracted")

if [[ $mode == check ]]; then
    diff -u <(sed '/^"POT-Creation-Date:/d' assets/i18n/zapfast.pot) \
        <(sed '/^"POT-Creation-Date:/d' "$extracted")
else
    cp "$extracted" assets/i18n/zapfast.pot
    for catalog in assets/i18n/*.po; do
        [[ -e $catalog ]] || continue
        msgmerge --update --backup=none "${merge[@]}" "$catalog" assets/i18n/zapfast.pot
        msgattrib --no-obsolete --output-file="$catalog" "$catalog"
    done
fi
for catalog in assets/i18n/*.po; do
    [[ -e $catalog ]] || continue
    msgfmt --check --check-format --output-file=/dev/null "$catalog"
done
