# ParseForest

ParseForest is a dependency-free Rust parsing engine for a bounded language called MiniLang. It keeps every valid expression family in a shared packed parse forest, chooses a tree only when a caller supplies a policy, applies UTF-8 byte edits transactionally, records structural reuse, recovers at grammar-owned statement boundaries, and compares every revision with an independent full rebuild.

The production crate is divided by responsibility rather than transport: `lexicon` owns tokens and byte spans, `grammar` owns stable rules and legacy migration, `parser` builds chart evidence, `forest` owns packed nodes and queries, `incremental` owns revision commits and reuse, `diagnostics` owns recovery meaning and the diagnostic lifecycle ledger, and `protocol` exposes the engine over a deterministic line protocol.

## MiniLang

MiniLang accepts declarations and expression statements:

```text
let total = price + tax * rate;
emit(total, 2 + 3);
```

Binary operators are intentionally ambiguous in the forest. A caller can select precedence, left-associative, right-associative, lowest-recovery, or stable-family policy without losing the alternatives. Calls, parentheses, Unicode identifiers, line comments, and integer literals are supported. Diagnostics use UTF-8 byte spans.

## Run

Build with a stable Rust toolchain:

```bash
cargo build --locked
cargo test --locked
```

Start the protocol server with `cargo run --bin parseforest`. It prints a greeting and accepts one command per line. Tabs delimit response fields; text arguments use `\n`, `\t`, `\\`, and `\u{...}` escapes.

```text
PARSE let x = a+b*c;
ROOTS
STATS
DIAGNOSTICS
DIAG_LEDGER 1
COMPARE_FULL
EDIT 1 8 9 total
SAVE /tmp/example.pf
LOAD /tmp/example.pf
QUIT
```

`EDIT` coordinates are UTF-8 bytes and include an expected revision. A stale revision, reversed range, out-of-bounds range, or half-code-point boundary is rejected before state changes. `SAVE` writes a complete digest-trailed snapshot to a temporary sibling before rename; `LOAD` rejects missing or mismatched trailers.

`DIAG_LEDGER [page-size] [cursor]` publishes the diagnostic lifecycle account book for the current revision. With no arguments it returns the first page (default size 20); pass the `next=` cursor from a response to walk pages. The verb aliases `DIAGNOSTIC_LEDGER`, `DIAG_LIFECYCLE`, `LIFECYCLE_LEDGER`, and `LEDGER` are accepted. A cursor is encoded as `<revision>:<anchor-id-hex|->` (the three-field `<ledger-id>:<revision>:<anchor>` form is also decoded).

## Demonstrations and evidence

- `scripts/demo.sh` runs ambiguous parsing, a local edit, missing-parenthesis recovery, and full-reference comparison.
- `scripts/ledger.sh` demonstrates the diagnostic lifecycle ledger: shift identity preservation, fix invalidation, region regeneration, and cursor pagination.
- `scripts/workload.sh` generates a representative chain, applies repeatable edits, and checks the full reference after every revision.
- `scripts/generate-v1.sh` invokes the real legacy encoder and writes `fixtures/v1/minilang-rules-v1.pfg`.
- `tests/` covers normal, boundary, recovery, migration, transaction, reuse, snapshot, diagnostic lifecycle ledger, and protocol behavior.

The engine intentionally exposes fault points only through its Rust API. They are deterministic authoring hooks, not hidden environment switches. An injected failure before commit leaves the prior revision readable.

## Snapshot compatibility

Version 2 snapshots store the source, grammar content identity, revision, and a commit digest. The forest is rebuilt on load so no pointer or process-local ordering enters the durable contract. The v1 grammar fixture stores rule indices plus the historical semantic signature. Migration resolves each signature to exactly one current stable rule key and rejects missing or ambiguous mappings.

## Diagnostic lifecycle ledger

`DIAGNOSTICS` returns the current revision's flat list, so after an edit the client cannot tell which problems were fixed, shifted, or regenerated. The `diagnostics::lifecycle` module publishes an immutable **lifecycle ledger** for every edit transition (and an initial birth ledger at first parse). The engine keeps an append-only `DiagnosticLedgerArchive` of every period; each `DiagnosticLifecycleLedger` is owned data that later edits never mutate.

For a transition `from -> to` driven by one edit with its `SpanMap`, every previous diagnostic is classified into one `LifecycleKind`:

- `invalidated` — its span intersects the edit region (positive overlap, or a point span covered by the region boundary). The thread identity is force-closed and is never linked to a successor.
- `preserved` / `shifted` — it lies outside the region, its span maps through the `SpanMap`, and a same-code counterpart has the same span-independent semantics. The **same `DiagnosticId`** continues; the row carries the old-to-new association, both revisions, both spans, and the associated partial root.
- `reidentified` — a same-code positional counterpart exists but its semantics changed (message, expected tokens, or recovery shape). The old identity closes and the new manifestation receives a fresh `DiagnosticId`; the row still records the `old_id -> new_id` link.
- `fixed` — an outside item maps cleanly but has no counterpart in the new parse (the problem disappeared, including parse-level consequences of the edit).
- `born` — a new diagnostic with no old thread (a regenerated problem, including replacements inside the edited region).

Each row (`DiagnosticLifecycleRow`) exposes `id`, `kind`, `old_id`/`new_id`, the full `old`/`new` `DiagnosticOccurrence`s (revision, span, and `related_root`), `mapped_span`, and `related_partial_root` (the new revision's recovery partial root, falling back to the old). `row.association()` returns a compact `DiagnosticAssociation`. The ledger digest (`ledger_id`) is a deterministic hash of the whole account book.

Pagination mirrors the forest cursor contract:

```rust
let ledger = engine.diagnostic_ledger();          // current period (or .diagnostic_ledger_snapshot() for an owned clone)
let page = ledger.page(DiagnosticLedgerCursor::first(ledger.to_revision), 20)?;
let next = page.next;                            // revision-pinned cursor
let following = ledger.page(next.unwrap(), 20)?;
```

Cursors are pinned to the ledger's target revision; a mismatch yields `DiagnosticLedgerError::RevisionChanged`, an unknown anchor yields `UnknownAnchor`, and a zero page size yields `ZeroPageSize`. Because a ledger is an immutable owned snapshot, paging a held ledger while the engine applies further edits returns identical rows; through the engine archive, cursors from older periods keep resolving via `Engine::diagnostic_ledger_page`. `DiagnosticLifecycleLedger::audit()` (or `audit_diagnostic_lifecycle`) checks the intersection rule, span-map consistency, identity-link rules, root association, id uniqueness, and counts.

The same contract is available over the line protocol as `DIAG_LEDGER [page-size] [cursor]`; each row is rendered as one tab-field `row id=… identity=… kind=… disposition=… old_id=… new_id=… revisions=…->… edit=… old=<code>@<span> new=<code>@<span> mapped=… root=…`. `scripts/ledger.sh` walks through shift, fix, regeneration, and pagination scenarios.

## Correctness reference

`COMPARE_FULL` disables reuse by constructing a fresh parse from the current source. It compares canonical roots and diagnostic semantic keys instead of node allocation order. Performance work must keep this comparison true; fewer families are not accepted as an optimization.

