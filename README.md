# ParseForest

ParseForest is a dependency-free Rust parsing engine for a bounded language called MiniLang. It keeps every valid expression family in a shared packed parse forest, chooses a tree only when a caller supplies a policy, applies UTF-8 byte edits transactionally, records structural reuse, recovers at grammar-owned statement boundaries, and compares every revision with an independent full rebuild.

The production crate is divided by responsibility rather than transport: `lexicon` owns tokens and byte spans, `grammar` owns stable rules and legacy migration, `parser` builds chart evidence, `forest` owns packed nodes and queries, `incremental` owns revision commits and reuse, `diagnostics` owns recovery meaning, and `protocol` exposes the engine over a deterministic line protocol.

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
COMPARE_FULL
EDIT 1 8 9 total
SAVE /tmp/example.pf
LOAD /tmp/example.pf
QUIT
```

`EDIT` coordinates are UTF-8 bytes and include an expected revision. A stale revision, reversed range, out-of-bounds range, or half-code-point boundary is rejected before state changes. `SAVE` writes a complete digest-trailed snapshot to a temporary sibling before rename; `LOAD` rejects missing or mismatched trailers, tail corruption, unresolved references, and any digest drift without touching the current revision.

## Demonstrations and evidence

- `scripts/demo.sh` runs ambiguous parsing, a local edit, missing-parenthesis recovery, and full-reference comparison.
- `scripts/workload.sh` generates a representative chain, applies repeatable edits, and checks the full reference after every revision.
- `scripts/generate-v1.sh` invokes the real legacy encoder and writes `fixtures/v1/minilang-rules-v1.pfg`.
- `tests/` covers normal, boundary, recovery, migration, transaction, reuse, snapshot, and protocol behavior.

The engine intentionally exposes fault points only through its Rust API. They are deterministic authoring hooks, not hidden environment switches. An injected failure before commit leaves the prior revision readable.

## Snapshot compatibility

Two snapshot layouts are understood:

- **Version 3 (current, always written).** A digest-trailed text format that persists the normalized parse result, not just the source. It stores the grammar content identity, revision, and parse status; a source summary (byte length plus source hash); the root and partial-root sets; every node with an explicit per-node content digest; every packed family with its rule, split, precedence, recovery cost, label, and children; every diagnostic (code, severity, span, message, expected tokens, recovery action, related root, revision); the hex-encoded source; and a `COMMIT` digest over the whole body.
- **Version 2 (legacy, read-only).** The historical source-only layout holding the source, grammar identity, revision, and commit digest. Version 2 files still load, but because they carry no forest they are always rebuilt by re-parsing the source. New saves never use this layout.

On load, version 3 snapshots pass layered verification before any engine state changes: the `COMMIT` trailer must match the body and end the file (tail corruption, half writes, and appended garbage are rejected); the source length and hash must match; every node and family reference must resolve, spans must nest, leaves and branches must be well-formed, the graph must be reachable and acyclic; family ids and leaf ids are recomputed as content hashes, and each branch node is checked against its saved content digest; finally the saved forest and diagnostic digests and the grammar identity are cross-checked, and every family rule key must resolve in the engine's grammar.

Two load modes are available. `LOAD` (restore) materializes the verified forest and diagnostics directly, re-lexing only the token stream. `LOAD_RECOMPUTE` instead runs a fresh full parse and compares the canonical forest signature, diagnostic semantic keys, status, and both digests against the saved payload, item by item, before committing. In both modes a rejected snapshot — malformed grammar, broken trailer, or drift — returns an error and leaves the current revision intact.

The separate v1 grammar fixture stores rule indices plus the historical semantic signature. Migration resolves each signature to exactly one current stable rule key and rejects missing or ambiguous mappings.

## Correctness reference

`COMPARE_FULL` disables reuse by constructing a fresh parse from the current source. It compares canonical roots and diagnostic semantic keys instead of node allocation order. Performance work must keep this comparison true; fewer families are not accepted as an optimization.

