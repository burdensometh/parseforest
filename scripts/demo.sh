#!/usr/bin/env sh
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"
cargo build --quiet --locked
printf '%s\n' \
  'PARSE let x = a+b*c;' \
  'STATS' \
  'ROOTS' \
  'COMPARE_FULL' \
  'EDIT 1 8 9 total' \
  'STATS' \
  'PARSE let broken = (1 + 2 let kept = 9;' \
  'DIAGNOSTICS' \
  'ROOTS' \
  'COMPARE_FULL' \
  'QUIT' | target/debug/parseforest

