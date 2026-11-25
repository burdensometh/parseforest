#!/usr/bin/env sh
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"
cargo build --quiet --release --locked
source_text='let anchor = a+b*c+d*e+f*g+h*i;\nlet tail = anchor + 1;'
{
  printf 'PARSE %s\n' "$source_text"
  printf '%s\n' 'COMPARE_FULL' 'STATS'
  printf '%s\n' 'EDIT 1 13 14 z' 'COMPARE_FULL' 'STATS'
  printf '%s\n' 'EDIT 2 0 0 let prefix = 0;\n' 'COMPARE_FULL' 'STATS'
  printf '%s\n' 'QUIT'
} | target/release/parseforest

