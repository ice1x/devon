#!/bin/sh
# Gets the drevo source for cargo. Cargo cannot read SHA-256 git repositories
# yet (rust-lang/cargo#14942), but git can.
set -eu
cd "$(dirname "$0")"
commit=5e3f5f900b8ef7064f7c92df01d58dad42f726c6c23f1a2968b7982445643d04 # v0.0.118
[ "$(git -C drevo rev-parse HEAD 2>/dev/null)" = "$commit" ] && exit
rm -rf drevo
git init -q --object-format=sha256 drevo
git -C drevo fetch -q --depth 1 https://github.com/ice1x/drevo "$commit"
git -C drevo -c advice.detachedHead=false checkout -q FETCH_HEAD
