# Transpiling the Rust backends to JS — the feature list

Status: survey, 2026-11-08. Measured against the dogfood snapshot
`8e82a1a2df25e834`, release `rust-frontend`, `TMO=300`, `PAR=8`.
This document lists **features that do not exist yet**, not bugs. It is
the porting backlog for turning `sh2perl/src/*_backend.rs` into JS that
runs under the sh2 runtime and emits byte-identical target source.

Scope: the 14 backend renderers, plus the core modules they call on the
hot path (`ir.rs`, `shir.rs`, `estree.rs`, `shir_json_in.rs`,
`parser/`). The backends are where the Rust-to-shIR mapping earns its
keep: they are mostly `&IrProgram -> String`, i.e. tree walks plus text
emission. `shir.rs` (72k lines) is a different problem and is only
listed where it gates a backend.

## 0. Why this port is tractable at all

A backend renderer is a pure function over the A1 contract:

```rust
pub fn shir_to_c(prog: &IrProgram) -> String
pub fn shir_to_java(prog: &IrProgram) -> Result<String, String>
```

It reads an `IrProgram` and builds text. There is no I/O, no async, no
threading, no lifetimes escaping a call, and almost no external crates.
That is the easy half of Rust. What makes it hard is exactly what the
current `None ≡ ""` / `Ty::Arr` value model cannot express: structs with
mutable fields, maps and sets, real `Option`, recursive `Box<dyn …>`
trees, and `write!`-style string building.

The port should therefore be staged on the **A1 JSON boundary**: a
transpiled backend is a JS function `(prog) => string`, fed the same
`--shir` JSON the Rust binary consumes. That keeps the shell parser out
of the port and makes byte equality testable immediately (§7).

## 1. Where the pipeline stands today

Dogfood baseline (FRONTEND.md v0.72): **16/237 files lowered (6.8%)** at
`TMO=600`. That number is TMO-sensitive and the corpus is rewritten by
fleet workers, so treat it as a floor and compare `src hash` values.

Fresh first-blocker probe over the backends (each file stops at its
first refusal, so this is a frontier, not a census):

| file | lines | first blocker (this snapshot) |
|---|---:|---|
| `c_backend.rs` | 57,611 | nested item `is_ident` shadows a top-level name |
| `rust_backend.rs` | 22,891 | nested item `is_ident` shadows a top-level name |
| `fish_backend.rs` | 11,439 | for-loop iterator (ranges and Vec/array only) |
| `estree.rs` | 9,700 | nested item `is_sh2_call` shadows a top-level name |
| `python_backend.rs` | 7,074 | method `map` on receiver (no proven JS-equivalent) |
| `go_backend.rs` | 6,960 | call to unknown function `crate::transforms::builtin::fallback_builtin_to_exec` |
| `zsh_backend.rs` | 6,614 | `&mut` borrow (mutation through a borrow) |
| `sh_backend.rs` | 5,394 | `&mut` borrow (mutation through a borrow) |
| `glsl_backend.rs` | 5,135 | nested item `walk_stmt` shadows a top-level name |
| `zig_backend.rs` | 4,266 | nested item `is_ident` shadows a top-level name |
| `java_backend.rs` | 4,146 | statement form (linked callee; line 22) |
| `perl_backend.rs` | 3,310 | nested item `brace_nested` shadows a top-level name |
| `cuda_backend.rs` | 1,286 | `push` on an unproven (non-array) receiver |
| `lint_backend.rs` | 882 | call to unknown function `PassContext::default` |
| `vulkan_backend.rs` | 334 | `push` on an unproven (non-array) receiver |
| `parser/mod.rs` | 13 | **lowers clean** (a 13-line `mod` shell — not evidence the parser is covered) |
| `shir.rs` | 72,155 | nested item `call` shadows a top-level name |
| `shir_json_in.rs` | 2,622 | nested item `walk_expr` shadows a top-level name |
| `ir.rs` | 17,672 | generic function (type/const parameters) — the serde impl |

137k lines across the 14 backends; `c_backend.rs` alone is 42% of that.
The only clean row is `parser/mod.rs`, 13 lines of `mod` declarations —
no parser logic has been ported yet, so "one file lowers" is not
coverage of anything.
Two snapshots ago `cuda_backend` and `vulkan_backend` lowered clean
(FRONTEND.md v0.58); they now stop at `push`, which is a snapshot change
in the corpus, not a frontend regression — check the hash before
concluding either way.

> **Post-fix status (2026-11-08), same snapshot.** The shadowing half of
> F1 and the `String::push` half of C4/C5 are now implemented in the
> frontend. Re-probing the eight files above: none stops on `nested
> item`; `c_backend`, `rust_backend`, `estree` and `glsl_backend` run
> past a 300 s bound (timeouts, not passes), `zig_backend` and
> `perl_backend` stop at the linked `fallback_builtin_to_exec` call,
> `shir_json_in` at `map_err`, and `shir` at `trim_start_matches`;
> `cuda_backend` and `vulkan_backend` now stop at `is_ascii_digit`. The
> table above remains the pre-fix frontier.

The whole-tree histogram (v0.72) still names the deep classes:
`call to unknown function` 58 files, ``method `X` on receiver`` 42,
`&mut borrow` 27, `nested item shadows` 12, `assignment target` 12.
Each refused file carries **10–49 blockers**, so no single fix moves the
16/237 count; the class a fix removes is the progress measure.

## 2. The four layers a "feature" can land in

| layer | where | what it can fix |
|---|---|---|
| **F — frontend** | `rust-frontend/src/main.rs` | syntax and method arms that map onto existing shIR |
| **C — contract** | `sh2perl/src/ir.rs`, `shir.rs`, `shir_json_in.rs`, `estree.rs` | value-model gaps shIR cannot carry today |
| **R — runtime** | `harness/sh2-namespace.mjs` (+ `sh2runtime`) | operations the emitted JS calls at run time |
| **T — tooling** | `harness/`, `frontend-js-gate.sh` | scale, measurement, acceptance |

A feature that is listed as C cannot be closed by another match arm in
the frontend; that is the single most expensive lesson in FRONTEND.md
(v0.56 §2, v0.72 `assignment target`).

---

## 3. Feature list

### 3.1 Name resolution and modules

**F1 — Nested-item hygiene (scope-qualified names).**
Today a nested `fn`/`struct`/`enum`/`const` is lifted to the top level
and the pass refuses if the name collides with any existing item:
`nested item \`is_ident\` shadows a top-level name (one flat table per
program)`. This is the **first blocker for 8 of the 19 probed files**,
including the three largest (`c_backend`, `rust_backend`, `shir.rs`).
Fix: mangle lifted items by their declaration path
(`Render::is_ident` → `Render__is_ident`) and resolve call sites through
a scope stack instead of one flat table. That also removes the
"12-file nested item" histogram class and the shadowing refusal in
v0.65 without weakening `refuse > guess`.
*Layer: F. Unblocks the frontier of 8 files.*

**F2 — Real module graph and visibility.**
Cross-file linking exists (item-level extraction, `[link+]` trace), but
`go_backend` stops at a call into
`crate::transforms::builtin::fallback_builtin_to_exec` and `lint_backend`
at `PassContext::default`. Needed: a module graph that resolves
`crate::`/`super::`/`self::` paths through `mod` declarations and
`pub(crate)`/`pub(super)` visibility, plus re-exports (`pub use`) and
`impl` blocks joining their type across files. The current linker is
path-string based and per-item; it does not model visibility or
`pub use`.
*Layer: F + linker. Unblocks the "unknown function behind 58 files"
class one native at a time.*

**F3 — Associated items and `derive` semantics.**
`PassContext::default()` is `#[derive(Default)]`; backends also use
`Type::new`, `String::new`, `Vec::new`, `Default::default()`.
Needed: resolve associated functions/consts on a type, and implement
`Clone`/`Copy`/`Default`/`Debug` derives as real generated behaviour
(deep vs shallow clone matters: a `Vec<String>` clone must not alias the
source array). `#[derive(Clone, Copy)]` on an enum is already needed by
the `thread_local` model (`Cell<Mode>::get` requires `Copy`).
*Layer: F. Unblocks `lint_backend` and most struct-heavy files.*

### 3.2 Values and data structures

**C1 — Structs as objects, with field lvalues.**
`AssignTarget` is `{ var, sigil, indices }` — there is **no field path**
(`ir.rs:508`), and a dotted `var` is dropped by the ESTree backend. So
`self.out.push_str(..)`, `self.indent += 1`, `cfg.flags |= F` have
nowhere to land. The runtime already has `objNew`/`objGet`/`objSet`/
`objFieldLen`; the frontend emits **none of them**. Needed:
(1) a field-path lvalue on the contract (or a `FieldWrite` node),
(2) `objGet`/`objSet` emission for struct reads/writes,
(3) `&mut self` field mutation inside methods.
Evidence: 2,860 `field` sites and 12 files whose first blocker is
`assignment target (only plain variables)`; `c_backend` has a 3-block
`impl Render` with `fn emit(&mut self, s: &str)`.
*Layer: C + F. This is the single biggest blocker for the renderers.*

**C2 — Enums as tagged values, with full pattern matching.**
The AST the backends walk is enum-heavy: `IrExpr` has 25 variants,
`IrStmt` 35, and the backends match them everywhere (4,043 struct
patterns, 3,736 tuple-struct patterns, 875 or-patterns, 1,525 `match`).
Today a payload is a spliced array (`[tag, f0, ..]`) and `None ≡ ""`,
which is enough for the small pins but not for nested payloads read
twice, `ref`/`ref mut` bindings, `@` bindings in payload position,
range patterns over payloads, or match arms that bind and then pass the
binding to a helper. Needed: a first-class sum value (tag + fields) with
pattern compilation to tag tests + field reads, including `or` patterns
with slot unification and rest patterns (both partially exist).
*Layer: C + F. Unblocks `c_backend`, `python_backend`, `shir_json_in`.*

**C3 — Maps and sets.**
`HashMap`/`BTreeMap`/`HashSet`/`BTreeSet` appear throughout the
renderers: `c_backend` has ~297 map/entry sites, `rust_backend` 31,
`glsl` 17; tree-wide `insert` 256, `get` 315, `iter` 734. Needed:
`mapNew`/`mapSet`/`mapGet` as **first-class values** (not string keys
into the scalar store), `entry` (or/and_modify), iteration with
**deterministic order** for `BTreeMap`/`BTreeSet`, `keys`/`values`/
`contains_key`/`remove`, and set ops (`union`/`difference`).
The runtime has `mapNew`/`mapSet`/`mapGet`; nothing emits them yet.
*Layer: C + R. Unblocks every backend that indexes by name.*

**C4 — Collections as growable lists.**
`Vec` is the workhorse: `push` 906, `len` 1,102, `is_empty` 579,
`iter` 734, `collect` 393, `vec!` 1,122, plus `insert`, `remove`,
`sort`/`sort_by`/`sort_unstable`, `dedup`, `join` (102), `extend`,
`truncate`, `retain`, `drain`, slicing (`&v[a..b]`), and `get(i)`
returning a real `Option`. Today `push` refuses unless the receiver type
is **proven** an array — that is the first blocker in `cuda_backend`
and `vulkan_backend`, and a recurring wall behind struct fields.
*Layer: F (arms) + C (field receivers). Unblocks 2 immediately, many
after C1.*

**C5 — String builders and the `write!` family.**
A textual backend is a string builder. `format!` is lowered, but
`write!`/`writeln!`/`format_args!` have **zero arms** in the frontend,
and `push_str` (690 sites) only works on a plain variable. Needed:
`write!(out, "…")` / `writeln!` into a `String` target (field, local, or
`&mut String`), `push_str`, `push(char)`, `String::new`,
`String::with_capacity`, and `+=`/`push_str(&format!(..))` composed
without quadratic copying. This is the highest-frequency idiom in
`c_backend` (1,943 `write!`/`writeln!`/`format!`/`push_str`/`String::new`
sites) and `rust_backend` (1,155).
*Layer: F + R (`strAppend`). Unblocks the renderers' inner loops.*

**C6 — Real `Option`/`Result`, not `None ≡ ""`.**
The sentinel makes `Some("")` indistinguishable from `None`. A backend
returns `Option<&str>` from lookups where the empty string is a legal
value (`strip_prefix`, `find`, `get`), and `OnceLock`/`get_or_init`
needs uninitialized ≠ empty (v0.65). Needed: a tagged option value
(`Some(v)`/`None`) or a shadow presence bit, adopted at call boundaries
and in field/collection positions. This is contract work; every
frontend-local workaround (`Some(v) ≡ v`) leaks on exactly these cases.
*Layer: C. Gates `Option`-returning helpers across all backends.*

**C7 — Boxed and recursive values.**
The IR is a tree: `Box<IrExpr>`, `Vec<Box<dyn …>>`, enum payloads that
contain the same enum. The array-splice payload trick does not survive
recursion (a payload read twice, or a `Box` deref passed to a helper).
Needed: `Box::new(x) ≡ x` in the value model (it already is at the call
boundary), explicit `*b` reads in field/index position, and payload
arrays that are **references**, not copies, where Rust shares them.
*Layer: C. Gates `shir_json_in`, `ir.rs`, every AST walker.*

**C8 — Numeric and byte operations.**
The renderers do width-sensitive work: `usize` indices, `as u32`
char casts, `{:03o}`/`{:#x}` formatting, `is_ascii_digit` (123),
`is_ascii_alphanumeric` (117), `as_bytes` (126), `from_utf8` (4).
Needed: `as` casts with Rust truncation/sign rules, `u8` byte indexing
(`s.as_bytes()[i]` is bytes, not UTF-16 units), `char` code-point
iteration (`[...s]`, not `s.split("")` — already the v0.58 rule),
`checked_*`/`saturating_*`/`wrapping_*`, and `{:?}`-free numeric
formatting with width/precision/alternate forms.
*Layer: F + R. Gates `c_backend`'s escaping loop and GLSL/C literal
printing.*

### 3.3 Functions and dispatch

**F4 — `&mut self` methods and mutable borrows.**
27 files stop at `&mut borrow`; `zsh_backend` and `sh_backend` are two
of them. Needed: methods taking `&mut self` with field writes (C1),
`let mut v = self.field` aliasing, `&mut` arguments that mutate the
caller's value (today a copy is made, which is why the refusal exists),
and `RefCell`/`borrow_mut()` only where the code actually requires
interior mutability (`rust_backend` has 102 borrow sites).
*Layer: C + F. Unblocks the two shell-family backends first.*

**F5 — Closures with captures, and higher-order parameters.**
1,067 closures in the backends (`c_backend` 1,607 by raw grep,
`rust_backend` 867). Signatures like
`fn for_each_stmt(stmts: &[IrStmt], f: &mut impl FnMut(&IrStmt))` exist
in `c_backend`, and `impl Fn`/`FnMut` have **no arms**. Needed: closure
capture by value/`&mut`, passing a closure to a function parameter,
calling through a function-typed parameter, and `FnMut` state that
persists across calls.
*Layer: F + C. Gates the tree-walk helpers every backend uses.*

**F6 — Iterator adapters as one lowering family.**
`collect` 393, `any` 247, `map` 241, `all` 180, `enumerate` 112,
`filter` 70, `fold`, `find`, `position`, `chain`, `zip`, `rev`,
`skip`/`take`, `cloned`/`copied`, `flat_map`. Today `map` on an
unproven receiver is a first blocker (`python_backend`) because
`Option::map` and `Iterator::map` are ambiguous (v0.71). Needed:
receiver-type-directed dispatch, lazy chains compiled to loops (not
materialized arrays where the source is huge), and `Option::map`
distinct from `Iterator::map`.
*Layer: F. Unblocks `python_backend` and the "method 42 files" class.*

**F7 — Generics (erased or monomorphized).**
`ir.rs` stops at `generic function (type/const parameters)` — the manual
`impl serde::Serialize for IrType` with `fn serialize<S: Serializer>`.
The backends use generics mainly for small helpers
(`fn sorted_join<T: Ord>`). Needed: a decision — erase type parameters
(JS is untyped; bounds are not needed for codegen) or monomorphize the
call sites. Erasure is the smaller feature and is sound only if no
method resolution depends on `T`; monomorphization is exact but needs a
call-graph instantiation pass.
*Layer: C + F. Gates `ir.rs` and generic helpers.*

**F8 — Traits and trait-object dispatch.**
No `dyn Trait` receiver arm exists, and a single 3-line body
(`ExprRenderCtx::child`: `f.render_child(e)` where `f` is
`&mut dyn ChildExprRenderer`) is the wall behind 18 files (v0.56 §2).
The backends themselves have only two `dyn` sites (`c_backend`), but the
core they call needs the dispatch. Needed: trait declarations, impl
registration, method lookup on a `dyn` receiver (static dispatch when
the concrete type is proven, a tagged vtable when not), and `Display`
impls for `to_string`.
*Layer: C + F. Unblocks `shir.rs`/`render_ext_expr`, hence 18 files.*

**F9 — `?` and `return` in every position.**
`?` appears 1,107 times tree-wide (213 in `c_backend`, 223 in
`java_backend`). v0.68 fixed arm bodies and the propagation target, but
`?` inside closures, inside `match` guards, and in `if let` chains still
lacks a path, and `return` from a closure vs the enclosing fn must
differ. Needed: a return-target stack, and propagation that returns the
enclosing function's currency at every nesting level.
*Layer: F. Unblocks the Java/Go/Python renderers' error paths.*

### 3.4 Syntax and macros

**F10 — Remaining statement forms.**
`loop { … break value }` (refused, t97), labeled `break`/`continue`
(t22 pin), `while let` chains, `let … else` in nested scopes, and
`if let … && …` let-chains. `java_backend`'s first blocker is a bare
`statement form`, which needs a diagnostic pass (the class name alone
does not say which form).
*Layer: F. Small, mechanical, but blocks three backends' entry points.*

**F11 — The macro family.**
`write!`/`writeln!`/`format_args!` (C5), `vec![x; n]`, `concat!` in
value position, `stringify!`, `matches!` (299 sites in the backends),
`assert!`/`assert_eq!` with custom messages (1,053 + 208),
`debug_assert!`, `unreachable!` (9), `todo!`. Each needs an exact
expansion rule; `assert_eq!` must print the two values the way the Rust
test harness does if the transpiled code is to fail identically.
*Layer: F. Unblocks diagnostics and the `write!` idiom.*

**F12 — `Debug`/`Display` formatting.**
`{:?}` on a non-integer is a wall (v0.70): the backends format vectors,
option payloads, and enum values into comments and error strings.
Needed: a `debugFormat` runtime service with Rust's derive-like output
(`[a, b]`, `Some(x)`, `Variant { field: … }`), plus `Display` impls and
`{:#?}` if the corpus uses it (`c_backend` formats GLSL comments).
*Layer: R + F. Gates error paths and test oracles.*

### 3.5 Runtime and target

**R1 — Emit the object/map/list runtime ops.**
`harness/sh2-namespace.mjs` already implements `objNew`/`objGet`/
`objSet`/`objFieldLen`, `mapNew`/`mapSet`/`mapGet`, `listNew`/`listPush`/
`listGet`/`listSet`/`listLen`/`listSlice`, `json*`, and `arrayStore`.
The frontend emits **none of them** (0 occurrences of each name in
`main.rs`). The contract and runtime are ahead of the frontend; the
features above are mostly about emitting them with exact semantics
(especially `arrayStore` preserving non-scalar values, v0.56 §4).
*Layer: F. Cheapest large win once C1–C4 exist.*

**R2 — `strToInt` / `parse` with Rust semantics.**
`str::parse::<i64>()` is an offer to the contract, not a frontend guess
(v0.66): Rust accepts an optional sign then digits only, rejects spaces,
hex, and overflow, and reports failure as `None`; bash `$((…))` is `0`
on garbage. Needed: `sh2.strAtoi` with a presence result (`strAtoi` and
`strAtoiOk`, or `{ok, value}`), used by `parse` and by `from_str_radix`.
*Layer: C + R. Unblocks capability parsers (`head.rs`, `tail.rs`) and
any backend that parses numbers out of source text.*

**R3 — Deterministic collections.**
`HashMap` iteration order must not leak into emitted output. Needed:
`BTreeMap`/`BTreeSet` semantics as sorted iteration, `HashMap` iteration
either sorted-for-output or explicitly refused in output position, and
`sort_by_key`/`sort_unstable_by` with a total order on strings/ints.
This is a correctness feature for a transpiler, not a nicety: two runs
of the JS backend must emit the same bytes.
*Layer: C + R. Gates every backend's symbol tables.*

**R4 — Process and file surface for the CLI.**
The transpiled backend is useless without `process.argv`, `fs.readFile`
(`read_to_string`), `fs.writeFile`, `stdout`/`stderr`, and
`process.exit(code)`. `sh2` has some of this; the frontend has
`std::fs` (16 mentions) and `std::process::exit` (6). Needed: exact
Rust-error-to-JS-error mapping for `Result` returns from `fs::*`, and
`env::args` handling that matches `std::env::args()` (UTF-8, argv[0]).
*Layer: R + F.*

**R5 — One ESM entry point per backend.**
137k lines of Rust is multiple MB of JS if emitted as one bundle. Each
backend should be a separate module (`c.mjs`, `go.mjs`, …) importing
only the shared shIR helpers, with the CLI as a thin dispatcher. This
also makes the byte-equality oracle per-backend.
*Layer: T.*

### 3.6 Scale and acceptance

**T1 — Incremental per-item lowering.**
`c_backend.rs` (57k lines) is the corpus's slowest input: a 45 s bound
was not enough on this box, the v0.58 sweep hit >600 s on the largest
files, and even a warm 300 s run spends most of its time in the
module-closure sweep. The whole-tree gate spends ~20–90 s per file. Needed: a content-addressed per-item lowering cache (the frontend
already caches clean module checks), per-item parallel lowering, and a
resumable work queue, so a 57k-line file is a few seconds warm and a
timeout names the item, not the file.
*Layer: T + F internals.*

**T2 — Blocker census per backend.**
First-blockers are a frontier; a port needs the *depth* (10–49 blockers
per file). Needed: a mode that reports every blocker in a file (or the
next N after each fix) with site counts, plus the per-backend
aggregation this document used by hand. Without it, "8 files unblocked"
will keep meaning "8 files advanced one wall".
*Layer: T.*

**T3 — The real acceptance gate: byte equality.**
Nothing above proves the port correct. Needed: a gate that, for each
backend, runs

```
Rust binary:  otranspilerl-cli <example.sh> - --target <lang>
JS port:      node port/<lang>.mjs < example.shir.json
```

and compares stdout **byte for byte** over the 552-example corpus, plus
the `--shir` JSONs generated from it. A JS backend that renders
"almost the same C" is a failure. This gate subsumes the A1 ingress and
executed-stdout checks for this use case, and it is the only number
worth reporting in FRONTEND.md for the port.
*Layer: T.*

---

## 4. Dependency-ordered waves

| wave | features | what moves |
|---|---|---|
| **0 — frontier** | F1, F3, C4 (`push` on proven arrays), C5 (`write!`), F10 | 8 files' first blocker; 2 backends (`cuda`, `vulkan`); the `write!` inner loop |
| **1 — value model** | C1, C2, C3, C6 | struct/enum/map code in `c_backend`, `rust_backend`, `python_backend`, `shir_json_in` |
| **2 — dispatch** | F4, F5, F6, F7, F8, F9 | `&mut self` renderers, tree-walk closures, `map` disambiguation, `dyn` dispatch, error paths |
| **3 — fidelity** | C7, C8, F11, F12, R1–R4 | recursive ASTs, byte-exact formatting, diagnostics, the CLI surface |
| **4 — scale & proof** | T1–T3, R5 | 57k-line files, per-backend modules, byte-equality gate |

Wave 0 is deliberately small and unglamorous: it is what the *measured*
frontier names, not what the architecture wants next. Wave 1 is where
the contract changes start; each one should be filed as a core-request
with an A1-free repro, per the workspace rule.

## 5. What is deliberately not on the list

- **A general Rust compiler.** Lifetimes, borrow checking, async,
  `unsafe`, macros-by-example, and trait coherence stay out. The subset
  is "renderer Rust": tree walks, string building, maps, small enums.
- **Porting `c_backend` first.** It is 42% of the backend code and the
  worst first target. `vulkan` (334), `lint` (882), `cuda` (1,286), and
  `perl` (3,310) are the calibration set; `c_backend` is last.
- **Reusing the shell store for structs.** A dotted variable name is not
  a field. If C1 lands as "a `.` in the var name", the ESTree backend
  will drop it (measured) and the port will fail quietly.
- **Guessing `parse`, `{:?}`, or float formatting.** Each has an exact
  contract answer (R2, F12, the float pin t19). A guess that prints a
  plausible wrong answer is worse than a refusal.
- **Blessing per-backend partial output.** The gate is byte equality;
  a JS backend that emits compilable-but-different code is red.

## 6. First five changes, in order

1. **F1** nested-item mangling — the single highest file count, and it
   makes the three biggest files diagnosable at all.
2. **T2** per-file blocker census — needed so every change after this
   one can be scored by class depth, not by the pass count.
3. **C5 + F11** `write!`/`writeln!`/`push_str` on a `String` — the
   renderers' dominant idiom and a self-contained frontend+runtime pair.
4. **C4** `push`/`len`/`is_empty` on receivers whose array type comes
   from a struct field or parameter (depends on C1 for the field case).
5. **C1** field-write lvalue on the contract, with `objSet` emission —
   the first genuine contract change, and the one that turns "stringly
   renderer" into "object renderer".

## 7. How to measure this

```bash
# whole-tree score (compare the hash, never the count across hashes)
harness/rust-dogfood.sh --quiet

# the frontier, raw method names and lines (defaults to $ROOT/sh2perl/src)
TMO=300 PAR=8 .dogfood/first-blocker.sh > /tmp/fb.tsv 2>/tmp/fb.err

# per-backend first blockers (the table in §1): keep the backend rows
# from the same probe. first-blocker.sh is the loop the table used.
command grep -E '_backend|estree\.rs|shir\.rs|ir\.rs|shir_json_in' /tmp/fb.tsv

# idiom weights (the numbers quoted above)
cd sh2perl/frontends/rust-frontend && ./target/debug/census ../../../sh2perl/src/*_backend.rs
```

Two rules for reading any of it:

- **Quote the snapshot hash and the TMO.** The box's load changes the
  timeout count; the fleet rewrites `sh2perl/src` between runs.
- **Score classes, not files.** A fix that moves a file one wall deeper
  is progress even when the pass count does not move; a fix that removes
  a class from the histogram is the only kind that changes the shape of
  the port.
