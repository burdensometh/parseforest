#!/usr/bin/env sh
# Demonstrates the diagnostic lifecycle ledger:
#   - edit-region intersection forces invalidation
#   - outside diagnostics are span-mapped and keep their identity (shift)
#   - fixes close the old thread; region edits birth replacement identities
#   - pagination cursors stay pinned to an immutable ledger period
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"
cargo build --quiet --locked
PF="$root/target/debug/parseforest"

section() {
  printf '\n===== %s =====\n' "$1"
}

section "1. Shift: the missing-semicolon diagnostic moves with the identifier edit"
printf '%s\n' \
  'PARSE let first = 1 let second = 2;' \
  'DIAG_LEDGER' \
  'EDIT 1 4 9 firstname' \
  'DIAG_LEDGER' \
  'QUIT' | "$PF"

section "2. Fix: inserting the missing semicolon invalidates the old thread"
printf '%s\n' \
  'PARSE let first = 1 let second = 2;' \
  'EDIT 1 13 13 ;' \
  'DIAGNOSTICS' \
  'DIAG_LEDGER' \
  'QUIT' | "$PF"

section "3. Regeneration: balancing the paren invalidates PF2004 and births PF2005"
printf '%s\n' \
  'PARSE let broken = (1 + 2 let kept = 9;' \
  'EDIT 1 18 19 2)' \
  'DIAG_LEDGER' \
  'QUIT' | "$PF"

section "4. Pagination: page size 1 over three born threads (next cursor follows)"
printf '%s\n' \
  'PARSE let a = 1 let b = 2 let c = 3 let d = 4;' \
  'DIAG_LEDGER 1' \
  'QUIT' | "$PF"

section "All ledger demonstrations completed."
