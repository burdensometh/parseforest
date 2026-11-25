#!/usr/bin/env sh
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"
mkdir -p fixtures/v1
cargo run --quiet --locked --bin parseforest-legacy -- fixtures/v1/minilang-rules-v1.pfg

