# rust-frontend (dir: /home/llm/sh2loop/frontends/rust-frontend)

Rust source -> A1 shIR JSON (the sh2perl frontend contract). The first
Rust-hosted frontend in the fleet (syn-based — stable crates.io parser,
no nightly, no rustc-dev; the rustc_parse/rustc_private path was
rejected per `frontends/cxx-rust-adequacy.md` + the syn-vs-tree-sitter
comparison: typed AST mirroring rustc, zero toolchain churn).

## v0.1 subset (REFUSE > GUESS)

Expressible (each pinned by a testdata/*.rs stdout example, t01–t12):
- `fn main()` only — no other items, no attrs, no async/unsafe/const,
  no args/return type (anything else REFUSES)
- `let`/`let mut` integer and string bindings; `let x;` deferred-init
  declarations are DROPPED (Rust guarantees assignment before use, the
  native oracle enforces it — the c-sh-go `int i;` pattern)
- plain assigns `x = e;` and compound `x += e;` / `-=` / `*=` / `/=` /
  `%=` (lowered to `x = x OP e` — the c-sh-go compound shape)
- integer arithmetic `+ - * / %` (the ESTree renderer truncates `/`),
  literals incl. hex/bin/octal and `_` separators (normalized to decimal
  — the store is decimal-string-typed), unary minus (`-x` -> `0 - x`)
- if/else, `else if` chains (lowered to a NESTED If in the else
  position — the shell frontend's elif shape, never the `elsifs`
  field), while, `for i in 0..N` / `0..=N` — LITERAL bounds only (A1
  Range is INCLUSIVE: `0..N` -> `{start:0, end:N-1}`, `0..=N` ->
  `{start:0, end:N}`)
- print!/println! with `{}` placeholders -> `exec printf` with `%s`
  (safe for the string-typed store — ints and strings both print
  correctly); literal `%` -> `%%` (the runtime printf would misread a
  lone `%`); `{{`/`}}` -> `{`/`}`; placeholder count must equal arg
  count; `println!` appends the newline; eprintln!/eprint! use the
  IDENTICAL formatting wrapped in the `>&2` Redirect (fd 2 — probe-verified
  byte-identical stream split against native rustc)
- conditions: comparisons == != < <= > >= (-> the `test` string
  grammar `-eq -ne -lt -le -gt -ge`), `&&`/`||` (-> `-a`/`-o`, binding
  order matches Rust), `!`, parens; operands are variables or integer
  literals
- bare `return;` lowers to the A1 `Exit` statement (it ENDS the program —
  not a no-op; regression t25) and bare `x;` (no-op) is dropped

## v0.2 additions (the src/ coverage push, tier-1 = JS/ESTree)

The goal: parse ALL the Rust in sh2perl's `src/` (30 files, ~109k lines).
Architecture stance (per the core owner):
  - the frontend emits NATURAL Rust semantics in shIR — no shell-shaped
    encodings, no JS-specific ones either; conversion to a concrete
    backend is the CORE WORKER's job or a GENERIC shIR->shIR transform;
  - where shIR lacks a node Rust needs, it is added as a DROP-IN file
    (`sh2perl/src/shir_nodes/*.node`) so build.rs generates the bindings —
    never by editing shared core files (merge-conflict discipline);
  - tier-1 validation is the executed-stdout oracle vs native rustc
    through the ESTree/JS path (`make test`).

Added (each pinned by testdata t31-t34):
- `use` items — dropped (type-checker-only names, zero runtime effect)
- `const NAME: T = e;` / `static NAME: T = e;` items — immutable globals,
  lowered to assignments that run BEFORE main; integer consts join a
  const table and are FOLDED at compile time wherever the A1 grammar
  demands a literal (range bounds `for i in 0..LIMIT`, test operands).
  Const folding is semantics-preserving compiler work, not an encoding.
- `let x: i64 = e;` type annotations (Pat::Type) — erased (the store is
  dynamically typed); deferred-init typed lets still dropped
- boolean literals as VALUES (`let b = true;`) — the A1 `Bool` expr,
  rendered by the core to a native JS boolean (prints like Rust `{}`);
  literal-bool CONDITIONS fold to always-true/false numeric tests

## v0.3 additions — user functions

- multiple `fn` items: non-main fns lower to A1 `Function` statements
  (the c-sh-go protocol), emitted BEFORE the main body in source order
  (runtime def-before-use). Params bind positionally at fn entry
  (`p_i <- getVar("i+1")`); value-returning calls dispatch `fnValue`,
  statement-position (void) calls dispatch `fnCall`; explicit
  `return e;` lowers to the native A1 `Return`.
- tail expressions: a semi-less final expression of a value-returning
  fn returns its value (`fn twice(n: i64) -> i64 { n * 2 }`). Control-
  flow tails of value-returning fns REFUSE (if/match-as-value is a later
  phase — refuse > silently dropping the value).
- no-main sources are legal (library-style definition-only files): empty
  program body.
- inert attributes dropped on fns (`#[test]`, `#[macro_export]`, doc/
  allow/inline/deprecated — compile-time-only metadata); any other
  attribute refuses (cfg/cfg_attr select code).
- STILL refused: calls inside arithmetic (A1 arith has no call operand;
  hoisting to temporaries comes with if-as-expression),
  receivers/impl blocks, closures.

Pinned by t35_functions.rs; t14_generics.rs is the generic-fn
pass file.

## v0.4 additions — declarations & associated functions

- struct / enum / union / type-alias / trait ITEMS accepted as
  declarations (no runtime effect by themselves; every USE — struct
  literal, variant path, trait dispatch — refuses at its own site)
- inline `mod` blocks flattened into the item list (namespace nesting is
  invisible to the lowered names); file `mod x;` contributes nothing;
  `#[cfg(test)]`-gated subtrees dropped entirely (test-harness-only code
  does not exist in a normal build)
- `macro_rules!` definitions dropped (unknown invocations still refuse);
  other item-level macros refuse (lazy_static! etc. creates state)
- inherent AND trait impl methods lower as mangled `Type_method`
  Function defs; calls resolve `Type::method(...)` through the mangling.
  This guesses nothing: every RECEIVER path (&self syntax) refuses until
  the method-contract tranche lands.
- STILL refused: method receivers/field access, unknown call targets
  (mod-path calls like `math::triple`), closures

Pinned by t36_decls.rs + t20_string_len.rs. Corpus movement:
11/30 -> 17/30 files past ALL structure into expression-level gaps
(17x method-call/field-access expressions, 4x receivers, 3x unknown
call targets, 1x if-tail-value, 1x {:?}, 1x lazy_static, 1x wasm_bindgen).

## v0.5 additions — value-position booleans, methods, borrows, arrays

- comparisons / `&&` / `||` / `!` in VALUE position lower to `test`
  calls (the py-sh-go CompareE convention — the runtime returns native
  JS booleans, printing like Rust's bool `{}`). Operands are ints /
  int-vars; string comparison refuses (test grammar is numeric).
- SOUNDNESS FIX: a bare boolean VARIABLE as a condition now REFUSES
  (`$b` alone parses as a nonempty-string/file test — silently wrong).
- minimal type tracker (`Ty`: Int/Str/Bool/Arr/Unknown) seeded from
  param annotations, let annotations and literal shapes; per-function
  scope; a re-`let` re-infers. This is what keeps method lowering from
  guessing.
- string methods with PROVEN 1:1 JS equivalents on Str receivers:
  contains->includes, starts_with->startsWith, ends_with->endsWith,
  trim/trim_start/trim_end, to_lowercase/to_uppercase (A1 MethodCall,
  rendered NATIVE JS by the core). Everything else refuses.
- shared `&T` borrows erase to value snapshots (exact: no concurrent
  mutation is possible through the original while a shared borrow
  lives); `&mut` refuses; obsolete t13 pin removed.
- `vec![..]` and `[a, b]` literals -> native A1 Array literals.

Pinned by t39 (refuse), t40, t41, t42, t43 (refuse), t44. Corpus
movement: 17/30 -> 18+/30 files deeper into the expression frontier;
remaining first-gaps: struct literals x4 (needs field-access contract),
unproven methods x6 (iterators: collect/chars/iter...), receivers x4,
unknown call targets x3, if-tail-value, {:?}, lazy_static!,
wasm_bindgen, `?`, tuple.

## v0.6 additions — receiver methods & field reads

- inherent impl methods with receivers lower via the mangled
  `Type_method` def: `self` binds from the FIRST positional
  (`self <- getVar("1")`); all three receiver forms share one exact
  lowering (JS objects are references: `&mut self` writes through —
  true; `&self` can't mutate — true; by-value moves are rustc-checked).
- method dispatch: `obj.m(args)` on a Struct-typed receiver ->
  fnValue("Type_m", [obj, args...]); the Ty tracker resolves struct
  types from declarations, params and struct-literal lets.
- field reads `p.x` -> the FieldRead drop-in node (core side:
  shir_nodes/field_read.node + per-backend handlers; merged to main).
- FIELD READS IN ARITHMETIC hoist their pure reads into fresh
  temporaries (`self.n * 2` -> `__sh2f1 <- self.n; return __sh2f1*2`) —
  exact snapshot semantics, backend-neutral.
- KNOWN GAP (core request rust-frontend-20260823-record-storage.md):
  STORING a record (`let c = Point{..}`) stringifies at the core's
  store-write path (`sh2.vars.c = String({...})`), so t45/t46 live in
  testdata-pending/ until the estree worker lands the one-line fix.
  Reader-only structs work the moment it lands; mutating methods
  (`self.n += k`, field WRITES) need a contract shape after that.

Pinned by t46_methods.rs (moved to pending with t45).

## v0.7 additions — if-as-expression

- `let x = if c {A} else {B}` / `x = if ..` bind x in EVERY branch
  (exact: rustc guarantees all paths produce the value); fn TAILS return
  per-branch (`Return` in then + deepest else); else-if chains recurse
  into nested Ifs. Branch statements lower normally first.
- branch type inference: first provable branch value's Ty.
- match-as-value / enum variants / write! remain refused (they need the
  enum-representation + Display tranches — see the ast_words/ir.rs
  probes in ROADMAP).

Pinned by t48_if_value.rs. Frontier after v0.7: iterator machinery x9,
match-on-enums x5 (needs enum repr + write!), record .clone() x5,
`?` x2, singletons (write!, lazy_static, wasm_bindgen, generic impl,
{:?}, Token::lexer iterators, as_bytes).

## v0.8 additions — unit enums & match

- UNIT-variant enum values lower to qualified tag strings
  (`Color::Red` -> `"Color::Red"`); the Ty tracker gains `Enum(name)`.
- `match` with unit-variant arms (incl. or-patterns `A | B` and `_`
  fall-through) lowers to nested Ifs over string-equality tests on a
  hoisted scrutinee (`__sh2mN <- <scrutinee>`); statement / let /
  assign / fn-tail positions all supported. Guards and payload
  (tuple/struct) patterns refuse — payloads need record storage.
- equality tests dispatch numeric `-eq`/`-ne` vs string `=`/`!=` by
  PROVEN operand type (string literals, unit variants, Str/Enum-typed
  vars); unknown types stay numeric (no behavior change).
- KNOWN LIMITATION documented: A1 function params bind into the SHARED
  global store, so a param name that collides with a caller's variable
  clobbers it (shell semantics; per-function locals are a core-side
  lift analysis). t49 avoids the collision and comments it.

Pinned by t49_enum_match.rs.

## v0.9 additions — clone & AtomicBool statics

- `x.clone()` on ANY receiver -> the CloneDeep drop-in node (core:
  shir_nodes/clone_deep.node; JS structuredClone). Sound by the Clone
  bound itself: clone never aliases, so a deep copy is exact for every
  store value.
- `static NAME: AtomicBool = AtomicBool::new(v)` — typed statics persist
  across per-function scopes; `new` ctor -> the initial value;
  `.load(Ordering::..)` -> plain variable read; `.store(v, ..)` ->
  assignment (single-threaded runtime: exact).
- bool operands in equality tests stringify exactly ("true"/"false")
  under `=`/`!=`; PROVEN-bool bare variables lower as conditions
  (`$b = "true"`); unproven variables still refuse.
- If-condition method calls hoist to temps (If evaluates once — exact);
  While conditions do NOT hoist (per-iteration semantics) and keep
  refusing calls.
- MILESTONE: 4/30 full-file passes (debug.rs joined via AtomicBool).

## v0.10 additions — array storage & Vec::is_empty

- vec![..] / [a, b] assignments STORE via the setArray builtin — a
  NATIVE JS array in the variable (a plain Assign stringifies to
  "10,20,30"; t42/t44 were unobservably wrong before this).
- Vec::is_empty() folds to length==0 in conditions via the hoisted
  param("len", name) read; str::is_empty() is the EXACT equality
  `$s = ""` (no encoding questions).
- DISCOVERED CORE BUG (filed rust-frontend-20260824-param-len-arrays.md):
  the core folds param("len", arr) to String(getVar(name)).length, and
  getVar returns the SCALAR view of an array var => ${#arr} prints the
  first element's length on the JS tier (pure-bash repro included).
  Vec::len() therefore still REFUSES.
- contains(&x) also refuses: no exact builtin read for array membership.

Pinned by t51_len_isempty.rs.

## v0.11 additions — file-mod expansion (gated)

- `mod x;` FILE declarations now resolve against sibling sources and
  splice their items recursively — so cross-module calls into a file's
  OWN submodule tree resolve (`transforms.rs` -> `builtin.rs`).
- GATED SPLICE: a module is included only when it lowers cleanly ON ITS
  OWN (self-check via this binary). A module that refuses contributes
  nothing sound — the entry's calls into it refuse loudly instead.
  Whole-crate merging was tried and REVERTED: it made every file inherit
  the crate's deepest gap (0/30).
- Known limitation: cross-crate calls into NON-lowerable modules
  (`crate::transforms::builtin::fallback_builtin_to_exec` from the four
  backend files) still refuse until those modules pass individually.

## v0.11 additions (cont.) — Vec/array for-loops

- `for x in v` / `v.iter()` / `v.iter_mut()` lower to an index
  while-loop with arrayIndex element reads; the bound is ALWAYS a
  variable (the while-condition grammar reads bare numbers as
  positionals — $3!). Known literal lengths assign the constant;
  unknown ones use the ${#v} param read (miscounts for arrays until
  the param-len core request lands).
- Ty::Arr now carries the ELEMENT type (Vec<T> annotations, vec!
  literal first-element inference, slice types) and the KNOWN length
  of literal-built arrays; loop vars inherit it so `x.method(..)`
  dispatches on T.
- scalar deref reads (`*n`) erase to the value itself.

Pinned by t52_for_vec.rs.

## v0.12 additions — iterator-chain desugar (.iter().map(F).collect())

- `let D = SRC.iter().map(F).collect();` (assignment position too)
  desugars to accumulator + hoisted ${#SRC} bound + index while-loop +
  per-element setArrayAppend — all existing A1 shapes. F is either an
  INLINE CLOSURE (param bound to the element read, body evaluated in
  place — captures read from the shared store, exact for our subset)
  or a registered fn name (per-element fnValue dispatch).
- Result typing: closure body Ty / fn return Ty propagate to D.
- KNOWN GATE GAP: the executed-stdout oracle still fails for these
  programs because EVERY array read-back goes through getVar's scalar
  view (the param-len core request). t53 lives in testdata-pending/
  with instrumentation proving all appends fire correctly; it promotes
  automatically once that request lands.
- Source length must be PROVEN from a literal-built array (the
  param fallback miscounts); otherwise refuses.

## v0.13 additions — multi-step iterator pipelines

- chains generalize: SRC.iter()[.map(F)]*[.filter(P)]*[.take(N)]*.
  collect() desugars to the accumulator loop; each element flows
  through the steps in order:
  - map: closure inline or registered-fn fnValue dispatch, result
    rebinds a per-iteration holder temp
  - filter: predicate must be PROVEN bool (JS "" is falsy but Rust
    values never are — truthiness guessing would diverge); skips via
    Continue on a hoisted bool temp
  - take(N): literal N caps the known bound
- comparisons/logic now infer Ty::Bool (filter predicates and
  value-position booleans type-resolve)

Pinned by t54_iter_chain.rs.

## v0.14 additions — lib-tree gated splice + verdict cache + lifetime erasure

- expansion now ALSO walks lib.rs's module TREE with the same gated
  splice (clean-alone modules only) — cross-crate calls into CLEAN
  modules resolve; calls into dirty ones refuse at the site. The
  earlier 0/30 disaster cannot recur: dirty modules never join.
- clean-lowering verdicts are disk-cached (mtime-keyed, /tmp) and
  child checks run in SINGLE-FILE mode (RUST_FRONTEND_NO_EXPAND=1),
  breaking the check-recursion cycle; census runs in ~20s.
- LIFETIME generics erase unconditionally (`fn f<'a>(x: &'a T)` IS
  `fn f(x: &T)` at runtime); type/const generics + where clauses still
  refuse.
- const-array membership: `.contains(&x)` on a literal const slice
  (`const BUILTINS: &[&str] = &[..]`) lowers to an exact OR-equality
  chain over the known contents in the test grammar.

Pinned indirectly via transforms/builtin.rs lowering cleanly
(69-entry builtins table). Remaining blockers there: slice patterns
against core IrExpr::* variants (meta-level).

## v0.15 additions — tuples & fn-items as values

- tuple literals `(a, b)` store as native arrays via setArray;
  `t.N` reads on tracked array vars lower to the exact arrayIndex
  builtin (getVar's scalar view would misread). `.N` on untracked
  receivers refuses.
- fn items used as VALUES (`transforms::g`, or a bare registered `g`
  not shadowed by a variable) lower to their REGISTERED name string;
  indirect calls through tracked Fn-typed vars resolve to that name at
  compile time and dispatch fnValue/fnCall. Sound: the only operation
  on a fn value is an indirect call, which dispatches by name.
- Ty gains Tuple(arity) and Fn(name); inference covers annotations,
  tuple-literal shapes, and non-shadowed fn paths.

Pinned by t55_tuples_fnvals.rs.

## v0.16 additions — .enumerate() / .rev() / tuple-destructuring params

- chain steps generalize further: `.enumerate()` pairs (position,
  element) with the position being THE LOOP INDEX (never materialized
  as a nested array); `.rev()` flips visitation (position =
  bound-1-idx); both compose with map/filter/take in any order.
- closure params destructure TUPLES: `.enumerate().map(|(i, x)| ...)`
  binds i <- position, x <- arrayIndex(src, position) directly.
- filter/params ADOPT the holder's proven type (`|b| *b` derefs
  through; comparisons infer Bool).
- KNOWN GATE GAP (same param-len request): accumulated-array read-backs
  still go through getVar's scalar view, so t56 waits in
  testdata-pending/ with t53.

## v0.17 additions — Option<T> layer

- Ty::Opt(elem): Option<T> annotations/fields map to the store's
  None≡"" convention (None IS "" — exact whenever no code distinguishes
  Some("") from None; the c-sh-go null→"" idiom, and what getVar's
  unset→"" already does).
- Option method family on proven-Opt receivers: as_deref(),
  unwrap_or_default(), unwrap_or("") / unwrap_or_else(empty) — all
  collapse to the plain variable read. unwrap_or(non-empty) refuses
  (branching not representable in value position).
- Some(v)/None constructors: Some(v) IS v; None IS "". Bare and
  qualified forms both accepted.
- Method-call RESULT types now infer (as_deref keeps Opt-ness,
  unwrap_or takes the default's type) so chains compose.
- infer_ty: comparisons/logic -> Bool (from v0.13), deref passthrough.

Pinned by t57_option.rs (self-contained struct + params + locals).

## v0.18 additions — .skip(K) windows

- `.skip(K)` joins the pipeline steps: the hoisted element read offsets
  by K (`arrayIndex(src, pos + K)`); with `.take(N)` the window is
  exactly K..K+N. Composes with map/filter/enumerate/rev.
- Instrumented verification: appends carry exact values; all remaining
  oracle divergences for array-collecting chains trace to ONE core
  issue — getVar's scalar view of array vars under the ${#acc} fold
  (param-len request, evidence extended). t58 in testdata-pending/.

## v0.19 additions — `?` propagation & registered-fn return types

- `let x = expr?;` — Option propagation under None≡"": an EMPTY value
  returns "" from the enclosing fn (Exit); otherwise x binds the
  unwrapped value. Exact when callers treat "" as None (same
  convention). Requires the enclosing fn to return Option (rustc
  enforces).
- Registered fns now carry their DECLARED RETURN TYPES (cx.fn_rets):
  call results type-resolve (`echo(1).unwrap_or("")` chains work;
  `.collect()` result typing was already via closure/fn inference).
- Pinned by t60_try_option.rs.

Refused loudly (testdata/*_refuse.rs — the emit MUST fail, t13–t23):
borrows `&x`, user functions, `match`
payload patterns, `vec!`, `dbg!`, floats, `{:?}`/named/width format
specs, indexing, dynamic range bounds, any other item/macro/
statement. (`eprintln!`/`eprint!` were pins here until they landed —
t18 is now a positive test; `loop` graduated in v0.43 and t22 now pins
the LABEL that still has no representation.)

## v0.20 additions — `if let`, `matches!`, `push`, and the dogfooding scoreboard

**The dogfooding measurement.** `harness/rust-dogfood.sh` runs this
frontend over every `.rs` under `sh2perl/src/` (the v0.2 goal: "parse ALL
the Rust in sh2perl's src/") and reports the lowered/refused split plus a
first-blocker histogram, taken from a content-hashed snapshot of the tree
so a concurrent editor cannot make the score jump mid-run.
Baseline: **14/208 (6.7%)** files lower end-to-end, 194 refused.

**The finding that matters more than the number.** An instrumented probe
(catch_unwind at the per-function funnel) shows **~8460 blocked
functions across ~24 blocker classes, long-tailed** — match patterns
1821, nested item declarations 795, unknown call 754, non-identifier
`let` 704, method on receiver 682, method on string 529, for-iterator
374, match guard 322. Each refused FILE carries 10–49 of them.
**Consequence: no single fix moves the whole-file count.** A fix is
judged by the blocker CLASS it removes and the frontier it exposes, not
by files gained. Measured over this change: `condition expression` fell
13→5 in the first-blocker histogram and the `if-let` sites behind it
became reachable, while the whole-file count stayed 14/208 and the
function count stayed 693/9153. `--min` on the scoreboard is therefore a
REGRESSION tripwire; **the histogram is the progress metric.**

Added (each pinned by testdata t62/t63, each verified stdout-exact
against native `rustc` by `harness/frontend-stdout.sh`):

- **`if let`** — `if let Some(x) = e { .. } else { .. }` binds x and runs
  then iff the scrutinee is not the None marker; `if let None = e` (which
  syn parses as a BINDING ident — in pattern position `None` is the
  absent variant, not a fresh binding) tests the marker directly; `_`
  likewise. Works in statement, condition, `else if`, AND
  value-returning-tail position (`if_value_node` gained an `out` slot so
  the binding hoists where both branches can see it). The scrutinee
  hoists to a temp so it evaluates ONCE.
- **`matches!(v, PAT)`** in BOTH value and condition position, lowered
  through the SAME `arm_cond`/`unit_variant_pat` conversion the match
  lowering uses (so the two can never disagree). The subject must be a
  plain variable — the test grammar reads `$var`, and re-evaluating a
  call subject would run it twice (not exact) — with its own refusal
  message. Or-patterns parse via `parse_multi_with_leading_vert`.
- **`arr.push(v)` / `s.push_str(&p)`** in statement position —
  `setArrayAppend(arr, [v])` and `s = concat(s, p)` (a new `str_concat`
  helper emitting the A1 `Interpolate` shape). Both require a plain
  variable receiver; `push` additionally requires a proven array.
- **`Some(v)` / bare `None` typing** (`infer_ty`) — carried over from the
  in-flight tree state; without it the option methods collapse only for
  literals. `t61_let_opt.rs` depends on it.

**Two exactness bugs this surfaced, both fixed:**

- A bare `None` was lowering to `getVar("None")` — reading an unrelated
  variable by accident. It is the absent marker and now emits the empty
  string on the constructor path AND the bare-path route.
- The `if let` condition was being written UNQUOTED (`$v = ""`). An
  unquoted empty expansion vanishes under word-splitting, so the runtime
  saw `[ = "" ]` and the branch never fired. The quoted form
  (`"$v" = ""`) is what bash emits, for exactly this reason. Caught by
  the executed-stdout oracle, NOT by inspection — the oracle, not the
  emit, is the source of truth.

Refused loudly (new pin t65): `if let Some(<non-name>)`
(a payload that is neither a plain name nor a tuple pattern), and
`matches!` on a compound subject. (`if let Some((a, b))` is NOT
refused: the Some layer is transparent for a tuple payload —
t64_iflet_tuple pins it.)

## v0.21 additions — match `_`/binding arms, eprintln!/eprint!

- **`_ => …` and plain binding arms (`other => …`) in `match`.** The
  refusal message has always promised them ("…, and `_`") but `arm_cond`
  only coded unit variants, so 20+ files were blocked on their FINAL
  `_ => false` arm. The reverse-arm fold now gives these arms no test
  condition: their body (with the binding copied from the hoisted
  scrutinee — the same store convention the if-let binder uses)
  REPLACES the accumulated else, with no `If` wrapper. Last-position `_`
  leaves an empty else; a mid-position `_` discards the arms rustc
  itself marks unreachable — exactly rustc's semantics. Scoreboard:
  `match pattern` **30 → 11** (the rest are payload patterns — the
  record-storage family).

  Two bugs in my own fold, both caught by byte-compare, both worth the
  record: the fold's contract returns EXACTLY ONE statement
  (`else_.remove(0)`), so a binding arm's statement-list body was
  truncated to its first statement — the `bind` survived and the body
  silently vanished (fn tails returned `undefined`, masked as
  `ReferenceError` in a swallowed scope). Multi-statement terminals now
  wrap in an always-true `If`. And the first wrapper was INVERTED —
  `if (true) {} else { content }` never runs the content; it belongs in
  `then`.

- **`eprintln!` / `eprint!`** — identical printf formatting, wrapped in
  the `Redirect { fd:1, mode:"w", target:"&2" }` byte shape the sh parser
  emits for `echo x >&2`, so the output lands on fd 2. Probe-verified
  byte-identical STREAM SPLIT against native rustc (stdout and stderr
  captured separately, including `eprint!`'s missing trailing newline).
  The corpus gates compare stdout only on both sides, so an eprintln
  leaking into stdout would DIFF loudly. Scoreboard: `macro invocation`
  **6 → 0** (gone from the first-blocker histogram).

- `t18_eprintln_refuse.rs` → **`t18_eprintln.rs`** (positive test): the
  pin leaves the list the way a fix lands — refusal pins assert a gap,
  and this gap is closed. Gate: 46/56, 0 FAIL; fleet
  `frontend-js-gate.sh rust`: 46/56, exit 0.

- **Bool leaves the test grammar cannot hold now HOIST to temporaries**
  (`hoist_cond_calls_ctx(e, cx, out, bool_ctx, calls_ok)`):

  - **`Field` and `Call` arms** (the previous catch-all fell through to
    `test_string`'s `other => refuse("condition expression")`). In
    bare-bool position (`bool_ctx`) rustc has ALREADY proven the leaf is
    a bool, so the temp registers `Ty::Bool` without a registry lookup —
    which matters because the struct registry only covers the entry
    file's declarations. Field reads are pure (same exactness argument
    as the existing `Index` arm); a call is hoisted only when
    `calls_ok` — **false inside `&&`/`||`**, where Rust's short-circuit
    can skip the right operand and evaluating it anyway would be a guess
    about its side effects (REFUSE > GUESS; the one file this leaves
    behind, `affix_strip_fold.rs`, is blocked further by its cross-file
    callee `crate::transforms::target()` anyway).
  - **Value-position bools** (`let b = !x.is_empty();`, bool fn tails
    with `||`/`&&`) route through `hoist_for_value` into a new `cx.hoist`
    slot; `lower_block` splices those assigns immediately BEFORE the
    statement being lowered (same evaluation, same loop iteration), and
    the program-level drain prepends any initializer hoists before the
    globals. The drain-around pattern keeps a nested `value_expr` from
    double-borrowing the RefCell.
  - **The `is_empty` arm hoists a non-path receiver** (`node.slot`)
    first, so its `== ""`/`arrayLen == 0` rewrite sees a path; the
    RECEIVER keeps its registry type (bool_ctx does not apply to it —
    Str vs Arr decides the rewrite, and an unknown struct still refuses
    loudly rather than guessing).
  - **if-VALUE conditions** now hoist too (they also evaluate once) —
    previously only the statement form did.

  Scoreboard: `condition expression` **9 → 1** (the short-circuit/cross-
  file case above). Frontier shift: `is_empty on unproven receiver`
  0 → 3 and `method \`X\` on option receiver` 0 → 1 became visible —
  those files now die at their NEXT gap (structs declared outside the
  spliced tree; `is_none`). Pinned by **t66_cond_hoist.rs** (call leaf,
  field leaf both polarities, value-position `!`, loop intact):
  gate 47/57, 0 FAIL; fleet 47/57, exit 0.

## v0.22 additions — Option/Result idiom methods, env::var, tail flush

The `method \`X\` on receiver` class (23 files) is dominated by the
Option/Result idiom family; this cycle took the exact subset of it:

- **`is_none` / `is_some` / `is_ok` / `is_err` on a PROVEN Option
  receiver** — under None≡"" the option IS its value, so the presence
  test is the empty test (`$v = ""` / `$v != ""`), the same convention
  `unwrap_or("")` already accepts. `is_ok`/`is_err` are the env::var
  Result side (the ONLY Result modeled; `Option` has no `is_ok` in
  rustc, so an Opt receiver with `is_ok` can only be an env::var
  chain). A NON-path receiver (`self.fold`, `env::var(…)` result)
  hoists its value read to a temp first (cx.hoist).
- **`std::env::var("K")` / `var_os("K")` with a LITERAL key** lowers to
  the store read `getVar(K)` typed `Opt(Str)` — getVar falls back to
  `process.env`, and the native oracle runs with the SAME process
  environment, so presence tests agree whether the key is set. Exactness
  boundary (see `env_var_key`): a set-but-EMPTY var reads None where
  Rust says Ok("") (the standing `Some("")≡None` caveat), and a
  same-named store variable would shadow — neither occurs at any
  reachable site; a non-literal key still refuses (REFUSE > GUESS).
  Unlocks `env::var(…).is_ok()` / `.unwrap_or_default()` chains
  (`perl_generator_fixed`, `echo_return`, `str_chop_cursor`,
  `text_ops_planner` advanced past their first blockers).
- **Impl-method return types now resolve at the CALL SITE**: the impl's
  mangled target (`Type_method`) is already registered in `fn_rets`,
  but `infer_ty`'s method arm returned `Unknown` for every method not in
  the small builtin family — so `if a.is_blank()` refused "boolean
  variable as a condition (type not proven)" even though the fn body
  lowered. The arm now consults `fn_rets[Type_method]` when the receiver
  is a proven struct, and types `is_none/is_some/is_ok/is_err` as Bool.
- **`!x` no longer routes to the arith tail path**: `arith_contains_field`
  recursed through `UnOp::Not`, sending `!self.int` (fn tail) into
  `hoisted_arith`, which has no Not form ("unary operator in
  arithmetic"). The Not spine lowers via the test grammar — it is
  boolean, never arithmetic.

**Two ordering bugs in my own hoist machinery, both caught by
byte-compare probes (one by an empty-output "pass"):

1. **`function_def` has its own stmt loop**, not `lower_block` — so its
   `cx.hoist` flush NEVER ran: a `self.fold.is_none()` fn tail dropped
   its receiver temp and tested an unset var (it "passed" only because
   None happens to be `""`, and the probe's other operand happened to
   match). The tail loop now flushes per statement with the same
   splice-before contract.
2. **Walker-arm ordering**: `hoist_cond_calls`' arms call `value_expr`,
   which can itself push hoists to `cx.hoist` (the is_ok non-path
   receiver). The arm's own temp assign went to `out` while the value's
   temp sat in `cx.hoist` until a LATER flush — in an `if`, that flush
   was the THEN-branch's `lower_block`, so the first condition test ran
   against an unset temp (probe: native `home-set`, transpiled
   `home-missing`). Each arm now `flush_hoist`s between computing its
   value and pushing its assign.

Probes (byte-identical vs rustc): env presence in both polarities,
var_os, unwrap_or_default, `!self.int` tails, `self.fold.is_none()`
tails, struct-literal receivers. Pinned by **t67_env_var.rs** (env-robust:
both sides read the same process env, so the branch agrees whether HOME
is set). Gate: 48/58, 0 FAIL; fleet `frontend-js-gate.sh rust`: 48/58,
exit 0. Scoreboard: `method \`X\` on receiver` **23 → 20**,
`method \`X\` on option receiver` **→ 0 (class gone)**; frontier shift
per file: `for-loop pattern` (typeset_attrs), `format specifier`
(perl_generator_fixed), `compound subject` (str_chop_cursor, now 2),
`method \`any\`` (text_ops_planner), `call to unknown function` (68).

## v0.23 additions — while-cond hoisting (the body restructure)

**`condition operand` 4 → 0.** While conds previously refused every
leaf the test grammar can't hold — the four `while i < stmts.len()` /
`while i + 1 < stmts.len()` transform files first-blockered on it —
while IF conds had hoisted since v0.21. The reason while didn't: a hoist
computed ONCE before the loop goes stale (Rust re-evaluates the whole
cond every iteration — `while i < stmts.len()` reads a GROWING stmts).

`while_stmt` now hoists the cond, and WITH hoists restructures:

```
while true { <hoists>; if cond {} else { break }; <body> }
```

Every entry re-runs the hoists, and the final failing check breaks after
exactly the cond evaluations Rust makes — so even an impure call cond
keeps its exact call count (probe-pinned: `while tick(n)` prints
t0..t4 on both sides). The If shape (`then: []`, `else: [..]`) is the
same one the iterator lowering's continue uses; `Break` is a valid A1
stmt (shir_json_in `IrStmt::Break`; the core estree renders
BreakStatement). A cond needing NO hoist keeps the original
`While { cond }` byte-for-byte — every pre-existing while test passes
through the unchanged path.

Also landed: **arith-composite comparison operands** (`i + 1 < n`) —
`operand()` only reads `$var`/literals, so a comparison side that is a
bare or paren-wrapped arithmetic Binary hoists WHOLE to a temp
(`hoist_operand_temp`, typed Int) in BOTH if and while conds. Calls
under `&&`/`||` still never hoist (short-circuit would evaluate a call
Rust can skip — `affix_strip_fold` keeps its deliberate refusal).

Probe-pinned by **t68_while_hoist.rs**: growing-`v.len()` loop (a
once-hoist would hang), `j + 1 < v.len()` arith operand, call-cond call
count, and an unchanged plain cond. Gate: 49/59, 0 FAIL; fleet
`frontend-js-gate.sh rust`: 49/59, exit 0. Scoreboard: `condition
operand` **4 → 0**; frontier shift per file: `match guard` 1 → 3
(counted_arith/counted_while), `\`&mut\` borrow` 8 → 9
(redundant_store), `non-identifier binding` 21 → 22 (merge_init),
`nested item declarations` 3 → 4.

## v0.24 additions — array value reads & array-safe for-source moves

**Four fixes from the m1/f1/u1 probe family — three of them silent
WRONG-EMIT bugs (the old gate could not see them; only executed-stdout
probes caught them):**

1. **A proven array read in value position is `arrayItems(name)`,
   never `getVar(name)`.** `setArray` writes the runtime's ARRAYS
   store; `getVar` is the scalar view of the VARS store, so an
   array-backed name resolves to `""` — `parts.join("-")` died with
   ".join is not a function", `set.contains(…)` with
   ".includes is not a function" (m1). `value_expr`'s Path arm now
   checks the tracked type and emits the arrayItems call (a native
   array COPY — exact: Rust's borrow rules make a shared value read
   observable only via its elements). Also fixes fn RETURN of arrays
   (`return out` → the caller's setVar routes the native array).
2. **An array-valued for-source rides setArray, never a scalar
   assign.** The core renders a store-read rhs as
   `sh2.vars.t = String(...)` — a TEXT copy: a struct-field
   `p.stmts` source stringified to `"5,6"` and every arrayIndex then
   read characters. `for_stmt`'s non-path source hoist now emits
   `setArray(tmp, [v])` whose `Array.isArray(e)` splice adopts the
   native array exactly (the same pre-split path field-splitting
   uses). Literal and path sources unchanged (they were already
   setArray / direct).
3. **`Vec::new()` types its local as Arr with UNPROVEN length.**
   `infer_ty` returned Unknown (the Call arm only knew single-segment
   paths and fn_rets), so the first `push` refused "unproven
   receiver" (f1). Length stays `None`, never `Some(0)`: pushes grow
   the vec, so loop bounds must read arrayLen, not a frozen literal.
4. **int `.to_string()`** — lowers to `str_concat(v, "")`, an
   Interpolate whose `${}` stringifies (decimal, exact), and infers
   Str. NOT a native `.toString()` method: the MethodCall render does
   not parenthesize its object, and `i * 2 .toString()` binds the
   member to the literal.

**Verification:** probes byte-identical vs rustc — m1 (join/contains
on vec! locals), f1 (all three for-source shapes: inline literal,
fn-call, struct field — each printing every element so a dropped
source diffs), u1 (fn-local `use`). Pinned as
`t69_array_value.rs` / `t70_for_source.rs`. `make test` **51/61,
0 FAIL** (all 49 prior tests intact); fleet gate
`./frontend-js-gate.sh rust` **51/61 pass (83%), exit 0**.
Scoreboard 14/231 (pass count not the metric): these blockers sit
BELOW first-blocker position, and 3 of 4 emitted wrong output rather
than refusing — the histogram structurally cannot show them; the
executed-stdout oracle is the instrument that did.

## v0.25 additions — std::process::exit (+ the harness's nonzero-exit wipe)

**`call to unknown function` 68 → 62.** Sampling the class showed it
is mostly cross-file calls (`crate::shir::…`, `super::all_nodes::…` —
unresolvable in the FE's single-file model, correctly refusing) and
static constructors (`Mutex::new`/`AtomicUsize::new` — the record/concurrency
wall), but one uniform exact shape: **`std::process::exit(N)`** in six
`bin/*_backend.rs` files.

The core ALREADY renders `exec("exit", [code])` natively as
`process.exit(Number(code))` (shir.rs's exit-builtin arm — the same
path the corpus's `exit N` tests use), which is exactly Rust's
`process::exit`: immediate termination, no destructors on either side,
one evaluation of the argument, and a REAL code reaching the gate (a
deliberate 0 would read as an exit-code mismatch). The statement-call
arm now resolves `call_target` first (a registered `fn exit` wins),
then matches the three spellings — `std::process::exit`,
`process::exit` after `use std::process;`, and the bare `exit` after
`use std::process::exit;` (uses drop at lower time; the bare name
resolves only when no registered fn owns it) — and lowers one-arg
calls to `exec("exit", [arg])`. Value position still refuses
(divergent expressions are not a value).

**Harness bug found by the new pin:** `frontend-stdout.sh`'s rust
`run_native` retry loop was `rustc … && ./main && break` + `out=""` —
any native binary exiting NONZERO fell through `&& break` to the
clear, wiping its captured stdout. Every hypothetical testdata whose
rust side exits nonzero would DIFF with an EMPTY native side while the
transpiled side was correct (t71 hit exactly this: native empty,
transpiled `start/before`). The phases are now split: a failed
COMPILE retries (the 2026-08-12 starved-cold-start path it was written
for); a successful compile's run output — whatever the exit code — IS
the oracle, with only an empty+nonzero run (possibly starved) retrying.
Rust-only branch; no other lang shares the loop.

**Verification:** three probes (one spelling each) byte-identical
stdout AND matching exit codes (native/transpiled 2/2, 4/4, 7/7),
each printing before the exit so the run can never pass vacuously.
Pinned as `t71_process_exit.rs` (all three spellings lower; the taken
exit ends the program). `make test` **52/62, 0 FAIL**; fleet gate
`./frontend-js-gate.sh rust` **52/62 pass (83%), exit 0**.
Scoreboard: `call to unknown function` **68 → 62**, frontier shift
`method on receiver` **21 → 27** — the six files now die on
`io::stdin().read_to_string(&mut).expect(…)` chains (stdin wall).
Pass count flat at 14/231 per the histogram-is-the-metric rule.

## v0.26 additions — whole-file reads (sentinel capture) & expect/unwrap

**The `method on receiver` frontier's uniform shape: the six
`bin/*_backend.rs` files all died on
`let bytes = std::fs::read(&args[1]).expect("read input file");`**
(one chain, three walls: unknown fn, untyped receiver, missing
option method).

1. **`std::fs::read` / `read_to_string` → the whole-file capture,
   byte-exact via a SENTINEL.** The A1 is go-sh's proven `os.ReadFile`
   shape — `capture(() => exec cat)` — plus the pair the go model
   doesn't need: the runtime's capture applies bash's
   trailing-newline strip (`.replace(/\n+$/, "")`) and Rust's fs::read
   does NOT (a source file always ends in `\n`). So the body runs
   `cat f; printf X` — the buffer ends in X, nothing to strip — and
   `slice(0, -1)` removes the sentinel: byte-exact for NUL-free text
   (NULs are stripped by capture — binary files are outside the
   strings-are-bytes model, as go-sh documents). Failure edge: a
   missing file lets cat fail, `;` still runs the sentinel → `""` →
   the panic guard — exactly Rust's Err → panic. An EXISTING empty
   file also reads `""` — the option layer's Some("")≡None caveat.
2. **Result-as-Opt typing**: `fs::read` infers `Opt(Str)` (the
   env::var Result precedent), so `?`, `.ok()`, `.is_ok()` and the
   new methods below work through the option layer; the Call arm's
   `std_ctor_value` lowers it (2- or 3-segment `fs::read` paths).
3. **`.expect(msg)` / `.unwrap()` on Opt receivers** — the panic as a
   hoisted empty-test If: message `printf` >&2 (the same Redirect byte
   shape `eprintln!` lowers to; `%s` + the message as ARG so `%` in
   text can't misparse) then `exec("exit", [101])` — native
   `process.exit(Number(101))` via the v0.25 arm, Rust's panic code.
   Post-guard the payload is PROVEN non-empty, so expect/unwrap infer
   the Opt's INNER type. Stderr text is best-effort (Rust's panic
   format adds file:line and the io::Error Debug); stdout and the
   exit code are exact, and both corpus gates capture stdout only.
4. **`String::from_utf8_lossy(&b)` → identity** (the store string IS
   the decoded text) and infers Str.

**Verification:** probes byte-identical stdout AND matching exit
codes — r1 (read /etc/passwd + contains/starts_with/is_empty,
0/0), r2 (missing file → panic after a pre-panic print, **101/101**),
r3 (unwrap + read_to_string, 0/0). Pinned as `t72_fs_read.rs` (both
spellings, the guard path last so the gate exercises it). `make
test` **53/63, 0 FAIL**; fleet gate **53/63 pass (84%), exit 0**.
All six bin files advanced: c/java/perl/sh now first-block at
`Parser::new(&content).parse()` (line 22–27), python at
`into_owned`, scan at line 74 (`{out}` named format). Scoreboard:
`method on receiver` 27 → 25 (the six stayed in the class on their
NEXT method wall — first-blocker histograms undercount deep fixes);
pass count 14/231.

## v0.27 additions — named format captures (`{ident}`) & loop-var typing

**The named-format class: 4089 sites tree-wide** (`println!("parse
error: {e}")` — Rust 2021 implicit captures), previously refused by
`translate_format` with "only positional {} is supported". Two files
first-blockered on it; every advancing file hits it at its first
error-path print.

`translate_format` now returns the placeholder SEQUENCE
(`Ph::Pos(dbg)` / `Ph::Named(id, dbg)`) alongside the printf string —
`{}`, `{:?}`, `{ident}` and `{ident:?}` all become `%s`, and
`lower_print_macro` builds the values in APPEARANCE order: Pos pulls
the next positional arg (the count check now counts Pos only),
Named reads the tracked scope binding via `value_expr`. The same
`{:?}`-proof rule applies to both paths (Int or unproven pass;
strings refuse — Debug adds quotes). A Named ident must be in
`cx.vars`/`cx.statics` (REFUSE > GUESS — Rust's bare `{ident}` can't
carry a field path, so nothing legitimate is lost); width/precision/
fill specs (`{prog:#?}`) still refuse with a class-stable message.

**The tracked check immediately earned its keep**: probing `{i}` in
a for-range body showed **range loop variables were never registered
in `cx.vars`** — positional `{}` read them fine (no tracking check),
but every type proof saw Unknown and any named capture refused.
`for_stmt`'s range arm now registers the variable as proven `Int`
BEFORE the body lowers (the A1 Range end must be an int, so the type
is exact). if-let payload bindings were already registered (pinned
for the future); match PAYLOAD patterns still refuse — `arm_cond`
handles only unit variants — so `scan_backend`'s `{out}` refusal is
the honest marker of an UNBOUND binding: its real next wall is the
`match pattern` class (line 71), 3 lines above the print.

**Verification:** probes byte-identical — n1 (named/mixed/repeated
placeholder counts, positional+named interleaving, `{:?}` and
`{n:?}` debug ints, fn-call tail value), n2 (if-let payload `{v}` +
range loop `{i}`/`{acc}`), codes 0/0 both. Refusal pins asserted by
probe: `{prog:#?}`, untracked `{ghost}`, positional-count mismatch.
Testdata `t73_named_fmt.rs` + `t74_loopvar_fmt.rs`. `make test`
**55/65, 0 FAIL**; fleet gate **55/65 pass (84%), exit 0**.
Scoreboard unchanged (62/25/23/12/11 — no first-blocker left the
tree except scan's class relabel); pass count 14/231 — another
deep-fix where the histogram can't see the 4089 sites unblocked.

## v0.28 additions — interior-mutability statics (atomics & locks/cells)

Three related changes, all following rules the frontend already had.

**1. Interior-mutability constructors and accessors.** Two new receiver
types extend the model `Ty::AtomicBool` already documented — a
single-threaded runtime makes the cell its value:

- `Ty::AtomicInt` — `AtomicUsize` / `AtomicI*` / `AtomicU*`. `load`
  reads the variable; `store(v, Ordering)` assigns it; `fetch_add(d,
  Ordering)` answers the PREVIOUS value, so it hoists a read-then-add
  pair into `cx.hoist` (read old → `x = x + d` → value is the old
  temp). Exact because nothing can interleave between the two stores,
  and `Ordering` has no runtime effect — it is never evaluated.
- `Ty::Lock(inner)` — `Mutex<T>` / `RwLock<T>` / `Cell<T>` /
  `RefCell<T>`, carrying the wrapped type. `.lock()` / `.read()` /
  `.write()` / `.borrow()` / `.borrow_mut()` are the receiver itself
  (no second thread to interleave with), `.unwrap()` / `.expect(m)` on
  that guard is likewise the receiver — **unconditional**, unlike the
  Option arm's panic guard: a poisoned guard is unreachable here,
  because the panic path exits the process before any code could
  observe the cell again. `.get()` copies the wrapped value out and
  `cell.set(v)` is a plain assignment (statement position, next to the
  existing atomic `store`).

Wiring: `ty_from_type` recognises the ANNOTATIONS (`static M:
Mutex<i64>` → `Lock(Int)`), `std_ctor_value` lowers the CONSTRUCTORS
(`Mutex::new(v)` → `v`, same as the existing `AtomicBool::new`), and
`infer_ty`'s `Expr::Call` arm types the constructor form so a LOCAL
`let c = Cell::new(5)` dispatches exactly like the static does — without
it the receiver types Unknown and the first `.set()` refuses at its
site. `store`/`set` arity is checked (`store` 2, `set` 1).

REFUSE boundary pinned by t76: `try_lock()` answers `Option<Guard>`, so
its result BRANCHES and a poisoned `Err` carries a different action —
erasure is exact only for the INFALLIBLE acquisitions. `RwLock`'s
upgrade paths, `compare_exchange`, `fetch_add` on a non-proven atomic,
and `*guard = v` (a deref assignment target) all still refuse.

**2. impl headers erase lifetime-only generic args.** `type_ident` now
accepts `impl<'a> Ctx<'a>` / `impl Fold<'_>`, matching the lifetime
erasure `function_def` has always applied to `fn` signatures ("borrow-
checker metadata with zero runtime meaning"). Only the impl HEADER
differed, which is why `impl<'a> ExprRenderCtx<'a>` refused while its
methods would have lowered fine. Type/const arguments and parenthesized
(`Fn(A) -> B`) paths still refuse — they select a monomorphization.
First-blockers on `impl of generic/qualified type`: **8 → 1** (the
remaining one is `impl Clone for Box<dyn ExtNode>`, a TYPE argument).

**3. Refusals now NAME the callee.** `call to unknown function` carries
the path (`call to unknown function \`crate::ir::ir_expr_to_perl\``).
The class-stable prefix is unchanged — the scoreboard normalises the
backtick to `X` — but the frontier is finally actionable: the 61 sites
break down as ~40 cross-module calls into DIRTY modules (the gated
splice's whole point), ~20 `Mutex::new` / `AtomicUsize::new` static
initializers (this version's first blocker), and 3 payload-variant
constructors.

**Effect.** shir.rs's first blocker moved **line 25 → line 16588** (the
`static LIFTED_NUMERIC: Mutex<…>` at its head now lowers); ir.rs clears
its ENTIRE const/static pre-pass and reaches the item walk, where
`thread_local!` at line 1819 is the next wall. Histogram: unknown
function **61 → 48**, impl-of-generic **8 → 1**, and `assignment target`
3 → 11 as eight files advance into deref/compound-assignment walls.
LOWERED stays **14/232** — a deep frontier move with no file completing,
the same "histogram can't see the depth" pattern as v0.26/v0.27.

Pins: t75_cell_atomic.rs (MATCH, rustc == JS: `10 11 true 5 8 45 17` —
static atomics, fetch_add's old-value contract inside a loop, guard
deref-read, `Cell` get/set) and t76_try_lock_refuse.rs (refusal pin).
Gate: **56/67, 0 FAIL**; fleet gate **56/67 pass (83%), exit 0**.

Next walls this opened: `thread_local!` (item-level macro, ir.rs),
`const X: i128 = 1 << 53` (binary operator in arithmetic, shir.rs:16588),
and `*guard = v` deref assignment (the `assignment target` class, now
the frontier's third-largest wall at 11 files).

## v0.29 additions — writes THROUGH a lock guard (`*M.lock()… = v`)

The deref-assignment wall v0.28 left open, closed from the same side: a
write through a guard lands on the CELL, because the guard **is** the
wrapped value. Two shapes dominate the tree — eight files were blocked
on the identical two-liner

```rust
pub fn clear_verdicts() { *VERDICTS.lock().unwrap() = None; }
```

- **Target resolution** (`guard_cell_target`): only an ACQUISITION chain
counts — `M.lock()` / `.read()` / `.write()` / `.borrow()` /
  `.borrow_mut()` over a plain path whose type is `Ty::Lock(..)`,
  optionally unwrapped. Exact single-threaded: the deref aliases the
  cell, so there is no intermediate another thread could observe.
- **A guard bound to a LOCAL is a COPY**, not an alias — `let g =
  M.lock().unwrap(); *g = 3;` writes the local in our model and the cell
  in Rust. A bare path is not an acquisition chain, so it still refuses
  (pinned by t78). Guessing the alias would corrupt the cell.
- **The cell keeps its `Lock` type.** Every `cx.vars.insert` in
  `plain_assign` is skipped on a guard write (`via_guard`): re-typing the
  cell as the RHS type would break every later `.lock()` on it — the
  type table must say `Lock`, not `Opt`/`Int`, for the next acquisition
  to resolve.
- **Compound writes** (`*COUNT.lock().unwrap() += n`) resolve the same
  way, and the bool/int bitwise rule reads the INNER type — `Lock(inner)`
  unwraps before the `|=`/`&=` check.

**Effect.** `assignment target (only plain variables are supported)`
**11 → 3** — all eight guard-write files advanced to their next walls
(`unwrap_or` ×4, `and_then` ×2, an unknown fn, a compound-subject
`matches!`); the three left are FIELD writes (`self.bounds = b;`), a
different class needing an A1 field-write node. Histogram otherwise:
`method \`X\` on receiver` 28 → 34 as those files land there. LOWERED
stays **14/232** — a third consecutive deep-fix cycle where the
histogram sees the relabel, not the depth.

Pins: t77_guard_write.rs (MATCH, rustc == JS: `15 15 go` — cell write,
compound write through a guard inside a called fn, guard deref-reads,
a `String` cell) and t78_guard_local_refuse.rs (refusal pin). Gate:
**57/69, 0 FAIL**; fleet gate **57/69 pass (82%), exit 0**.

Next walls this opened: value-position branching for
`unwrap_or(<non-empty default>)` (four of the eight files hit it next —
"branching not representable in value position" needs a hoisted
temp + If), `as_ref`/`map` typing on Option receivers, and the three
field-write sites awaiting an A1 field-write node.

## v0.30 additions — state-declaring item macros & `const { … }` blocks

The `item-level macro invocation (creates state / selects code)` wall,
split in two: macros that DECLARE STATE now splice, macros that SELECT
code still refuse.

- **`thread_local! { static X: T = e; … }` and
  `lazy_static! { static ref X: T = e; … }` splice their contents as
  ordinary `static` items** (recursively, through inline `mod` blocks —
  `flatten_items` only walks what it is given, so the splice runs on
  `roots` before the flatten). Both initialization timings collapse to
  the same thing on this runtime: one thread, no concurrent first use,
  and a pure constructor (`Mutex::new`/`RefCell::new` cannot have
  observable eager side effects). The spliced static then flows through
  the existing pre-pass — annotation → `Ty`, initializer → value.
- **`lazy_static!` writes `static ref NAME`**, which is ITS marker and
  not Rust syntax, so a plain `syn::Item` parse fails. The transform
  drops exactly one token — an `Ident("ref")` directly after a top-level
  `Ident("static")` — and parses the rest. Nothing inside a nested
  group is touched. An unparseable body returns None and the standing
  refusal keeps it: contents are never silently dropped.
- **`include!` stays refused** (the four remaining sites:
  `render_ext*`, `pipeline_native`). It selects a build artifact, and
  picking a generation of `target/debug/build/*/out/*.gen.rs` would be
  a guess about which is current.
- **`const { EXPR }` erases to `EXPR`** in both `value_expr` and
  `infer_ty` — rustc admits only pure, const-evaluable code there, so
  the runtime value equals the compile-time one. ONLY the
  single-expression form: a block carrying statements would have to run
  them from value position, and dropping them is a guess (refusal pin
  t80).

**Effect.** `item-level macro invocation` **12 → 4** — all eight
state-macro files advanced to their next walls: three `lazy_static!`
backends onto `Default::default()` (a newly reachable class), four
`thread_local!` users onto `.with(closure)` (the thread-local access
shape), and ir.rs all the way to `generic function (type/const
parameters)` at line 96 — its const/static pre-pass AND its whole item
walk now clear. Histogram otherwise: `call to unknown function` 48 → 52,
`method \`X\` on receiver` 34 → 37, `method \`X\` on array receiver`
4 → 5. LOWERED stays **14/232** — the fourth consecutive deep-fix cycle.

Pins: t79_threadlocal_const.rs (MATCH, rustc == JS: `5 1` — the A1
proves the splice: `MARK = "7"` is the spliced thread-local with its
const block erased, then `v = 2 + 3`) and
t80_const_block_refuse.rs (refusal pin). `lazy_static!` cannot be
pinned in testdata — it needs its own crate, which the standalone
rustc oracle does not link; the rule is exercised by the fish/sh/zsh
backends on the scoreboard instead. Gate: **58/71, 0 FAIL**; fleet gate
**58/71 pass (81%), exit 0**.

Next walls this opened: `Default::default()` for a DECLARED type (the
three lazy_static backends — the annotation is the only place that can
say what "default" means), `.with(closure)` on a thread-local cell (the
four thread_local users), and the four `include!` sites.

## v0.31 additions — `Default::default()` resolved by its annotation

The `Default::default()` wall v0.30 named, closed from exactly the side
it was opened from: the DECLARED TYPE is the only thing that can say
what "default" means, so that is where the value comes from.

- **Statics** (`static X: T = Default::default();`) resolve in the
  pre-pass — the annotation is right there in `ty_from_type`'s
  result, before any value lowering runs.
- **`let x: T = Default::default();`** resolves too, using the
  annotation `lower_local` otherwise erases ("the store is dynamically
  typed"). The annotation is read ONLY for this construct — it is
  consulted at the `is_default_call` arm, so no other binding's typing
  changes and `Ty::Lock`'s cell type survives the v0.29 guard writes.
- **The value is exactly Rust's std `Default` under the store model:**
  `0` / `""` / `false` / the empty collection (an unset store var
  already reads `""`, an empty array is `[]`), and a cell's default is
  the default of what it holds (`Mutex::default()` is
  `Mutex::new(T::default())` — hence `default_value` recursing through
  `Ty::Lock`).
- **A STRUCT refuses** (`Default::default()` for an unprovable declared
  type): `#[derive(Default)]` would give every field its default, but a
  hand-written `impl Default` may initialize anything, and nothing here
  distinguishes the two. Tuples refuse for the same reason — `Ty::Tuple`
  carries an arity, not the element types. Bare `Default::default()`
  with NO annotation refuses as an unknown function (there is no type to
  ask).

Only the `Default::default()` call SHAPE matches (two segments, no args,
no qself) — `HashMap::default()` / `Mutex::default()` stay refused until
their type-side rule exists, rather than a name table guessing which
`T::default` is the std one.

**Effect.** `call to unknown function` **52 → 49**: **zero** files now
first-block on `Default::default`, and the three lazy_static backends
(fish/sh/zsh) advanced to `nested item declarations` — the nested `fn
expr_names(…)` helpers inside their function bodies. That class went
**2 → 5**; `impl of generic/qualified type` and `item-level macro` are
unchanged at 1 and 4. LOWERED stays **14/232** — the fifth consecutive
deep-fix cycle.

Pins: t81_default.rs (MATCH, rustc == JS: `0 false 0 4` — Vec/bool/
usize defaults, a `Mutex` cell default then written through its guard)
and t82_default_struct_refuse.rs (refusal pin, class-stable message).
Gate: **59/73, 0 FAIL**; fleet gate **59/73 pass (80%), exit 0**.

Next walls this opened: nested `fn` items (5 files — the three
backends plus `pipeline_native/capabilities/cmp.rs` and
`render_ext/handlers/for_each_line.rs`), `.with(closure)` on a
thread-local cell (3), and the four `include!` sites.

## v0.32 additions — wildcard loop patterns & dynamic range bounds

Two walls in the `for` lowering, both removed outright.

**1. `for _ in …` is not a destructuring pattern.** `_` is a DISCARDED
binding: the loop still runs, the value is simply never readable, so it
lands in a throwaway temp nothing can name. The refusal message has
always described only what it could not do ("destructuring not
supported") — and `_` was never that. Two files (`counted_for.rs`,
`gpu_op.rs`) sat behind it on the `for _ in 0..indent { out.push_str(…)
}` indent-helper shape every renderer writes.

**2. Dynamic range bounds restructure instead of refusing.** The A1
Range node's `end` must be an int LITERAL (the deserializer requires
it), so a non-literal bound now emits the same `While` the ARRAY path
already uses:

- `bound_var` hoists the bound once: an Int-tracked path reads itself,
  anything else (`ctx.indent`, `width(4)`, arithmetic) hoists its value
  into a temp registered `Ty::Int`. **Rust evaluates a range's bounds
  exactly ONCE, before the loop** — so one hoist before the loop is
  exact, including an impure bound (`for i in 0..f()` runs `f` once).
  The bound is proven an integer by Rust itself: `a..b` desugars to
  `Range<T>` and the body's `i + 1` / comparisons only type-check for
  integer `T`. That is the same proof the literal arm relies on when it
  insists the A1 end is an int — not a new guess.
- The literal pair still takes the ORIGINAL `For`/`Range` arm, so every
  `for i in 0..N` the gates pass emits byte-identical output.
- `try_int_literal` replaces `int_literal` (deleted with its three
  refusal messages — the `range bound (…)` class is now **0**): a bound
  that is not a compile-time integer is no longer a refusal, it is a
  restructure.

**Two bugs found by the oracle while writing this, both recorded
because they are the shape's actual failure modes:**

1. **The initial copy must be an `Arith` read, not a store-read.** A
   scalar assign hands the loop variable the bound's STRING view, and
   the increment then concatenates (`"0" + 1` → `"01"`).
2. **The copy must go OUTSIDE the loop.** Rust evaluates the bounds
   once; re-reading a plain-variable start bound inside the body
   (`for i in start..8`) resets the counter to `start` every pass and
   never terminates — a SYNCHRONOUS infinite loop, so not even the
   runtime watchdog fires (the shell `timeout` is what caught it).

**Effect.** `for-loop pattern` **11 → 9** (the two `_` files advanced
to `push target`), `range bound (…)` **1 → 0**, and the two refusal
messages `int_literal` owned went with it. The 9 left are genuine
tuple/struct destructuring (`for (n, l) in …`, `for (_, v) in
env.iter_mut()`, `for TryExcept { … } in`). LOWERED stays **14/232** —
the sixth consecutive deep-fix cycle.

Pin: t83_for_dynamic_bounds.rs (MATCH, rustc == JS: `456` — a wildcard
loop over a variable bound, over a call bound, an inclusive dynamic
start, a `0..items` single-iteration case, and a literal `0..=3` proving
the original Range shape is untouched). Gate: **60/74, 0 FAIL**; fleet
gate **60/74 pass (81%), exit 0**.

Next walls this opened: `push target (a plain variable receiver is
required)` on `ctx.out.push_str(...)` (the two advanced handler files),
and tuple/struct loop destructuring (9).

## v0.33 additions — tuple loop destructuring (the Pat::Paren bug)

**The class was one syn quirk wide.** `(n, l)` parses as
**`Pat::Paren` wrapping `Pat::Tuple`** — not `Pat::Tuple` — so the
tuple arm in `for_stmt` never matched, `tuple_pat` was computed and
never used (dead code the compiler warned about), and EVERY
destructuring loop in the corpus refused at the pattern with a message
that described the wrong thing: `for (n, l) in pairs` and
`for (_, v) in env.iter_mut()` are not unsupported destructuring — the
match simply never saw them. `for_stmt` now unwraps `Pat::Paren` once
at the top and every later arm sees the real pattern.

With the pattern visible, the per-field destructure runs:

- the element lands in a holder temp (unchanged single-element shape),
  then **one `arrayIndex` per field** right after it — `n = holder[0]`,
  `l = holder[1]`; a `_` FIELD skips its slot (`for (_, v) in …` reads
  only index 1 — Rust's semantics: the slot exists, nothing names it).
- per-field types come off the array's element type when it is a
  proven `Ty::Tuple`, else `Unknown` — the same rule
  `tuple_destructure_stmt` uses (never borrow a neighbour slot's type).
- a field that is not a plain name or `_` (ref/mut/subpat, a nested
  tuple, a struct field) still refuses loudly.

**The representation was the real work: a tuple cannot ride a nested
array.** `setArray` splices native-array elements (bash field
splitting — `if (Array.isArray(e)) out.push(...e)`), so
`setArray(pairs, [["a",1],["b",2]])` FLATTENS to four scalar elements
and every `pairs[i]` reads a tuple field. The lowering therefore keeps
each tuple in its **own setArray temp** (`array_lit_element` hoists the
tuple literal, all three array-literal sites use it) and puts the temp
NAME — a scalar string — in the outer array. The field read is two
hops: `arrayIndex(getVar(holder), i)` — getVar resolves the holder's
value (the tuple temp's name), arrayIndex then reads that name in the
arrays store. The same name-indirection the go-sh obj/list model flows.

**Three guards the core needed for the indirection to survive** (all
conservative over-marking — they can only KEEP stores alive; each site
already carried that precedent: "over-marking only shrinks the
elimination set"):

1. `transforms/dead_store_elim.rs` — a `setArray`/`setArrayAppend`
   Str ELEMENT now counts as a read of that name (the fnCall rule,
   same argument). Without it the temp's only store was CONST+unread
   and dropped.
2. `shir_passes/optimize.rs` (the `optimize_stmts` DCE) — the same
   element rule in `collect_expr_read_names`.
3. `estree.rs lower_native_arrays` — an element string equal to a
   top-level array NAME marks `store_read`, so the native
   setArray→`let` fold stays OFF for the temp. This is the documented
   `mx=(10 20 30)` corruption verbatim: the fold would fire (no
   literal-name read ever appears — reads go through the holder), the
   dead-decl drop would then delete the unread `let`, and every field
   read would return `""`.

**Three bugs the oracle caught while writing this** (the shape's real
failure modes, all probe-reproduced):

1. **A scalar holder must carry the temp NAME, not the tuple.** The
   first cut assigned the element through `setArray(holder, [elem])` —
   which spread the tuple's CONTENTS into the holder (flat), so field
   reads indexed the tuple itself. Reverted: with name-indirection the
   holder is a plain scalar in both worlds.
2. **The field read must resolve the holder through `getVar`.** It was
   emitted with the holder's NAME as a literal — `arrayIndex("holder",
   0)` looks up the holder's own name in the arrays store (never
   written there) and reads nothing. `arrayIndex(getVar(holder), i)`
   reads the tuple's slots.
3. **Dead code is a symptom, not noise.** `tuple_pat` unused from the
   day it was written was the fingerprint of bug #0 (the Paren quirk);
   the warning had been visible for cycles.

**Effect.** `for-loop pattern` **9 → 2** — both remaining are the same
honest residue: `for TryExcept { match_expr, body, .. } in` (a struct
pattern — field-by-field reads off a struct representation this
frontend does not have; refuse stays correct). The files that advanced
now first-block on `for-loop iterator (ranges and Vec/array iteration
only)` (11) — the next wall, along with `push target`. LOWERED
**14/233** (seventh consecutive deep-fix cycle). Pin:
`t84_tuple_destructure.rs` — MATCH vs rustc (the literal-array
`for (n, l)`, the wildcard-field `for (_, v) in env.iter_mut()` with
`|=` over `*v`, the `.iter()` spelling, and a tuple let-destructure).
Gate: **61/75, 0 FAIL**; fleet gate **rust 61/75 pass (81%)**; core
gates `./fail` **563/563** and `fail-estree` **PERL 563/563 + ESTREE
563/563** with the core guards in.

Boundary: a tuple array arriving from a CALL (`for (n, l) in
analyze_var_lifetimes(prog)`) lowers through the same path and is exact
only if the callee emits the same temp-name convention — no callee does
yet, so those files keep failing at their callees first (the
representation is never reached with wrong semantics in a passing
program). Fields containing newlines would break a join-based encoding,
which is why this lowering does NOT join: names, not separators.

## v0.34 additions — for-loop iterator sources (the chain window)

The `for-loop iterator (ranges and Vec/array iteration only)` class
(11 files, all of `sh2perl/src`) was one refusal arm: only a bare
`iter()/iter_mut()` receiver or a `Ty::Arr`-proven expression passed;
every other IntoIterator source fell to the Range arm and refused.
Three shapes now lower to the SAME index loop:

1. **Reference wrappers** — `for st in &prog.stmts` / `&mut …`:
   `&` erases into the store (JS has no value semantics; the elements
   are identical), so the arm strips `Expr::Reference` and iterates the
   inner expression.
2. **A bare path** — `for st in stages`, `for c in clauses`: rustc
   accepts `for x in e` only for IntoIterator types, so ITERABILITY is
   proven by Rust itself (the t83 range-bound argument). The exactness
   obligation is narrower and is recorded below: the runtime VALUE must
   be an array this frontend built.
3. **`SRC.iter().skip(K).take(N)`** — `walk_iter_chain` is the walker
   factored OUT of `parse_collect_chain` (which now wraps it around its
   `collect` head), so both the `.collect()` form and the FOR form
   share one step parser (iter/iter_mut/into_iter, map, filter, skip,
   take, enumerate, rev). FOR position accepts **iter/skip/take only**;
   map/filter/enumerate/rev refuse (the collect form owns
   per-iteration binding). skip/take fold into an index WINDOW:
   start = Σskip, end capped by take.

**Two rules the window encode, both probe-caught:**

- **A bare `Num` is not a valid A1 Assign expr.** The idx init and the
  cap hoist first emitted `{"type":"Num","value":1}` directly as the
  assign's rhs; the deserializer rejected it (`unknown expr type
  "Num"`) and the whole program failed to convert — every rhs must be
  word-shaped (`arith_value` wraps the Arith AST, the t83 shape).
- **The cap rides a hoisted variable, joined with `-a`.** The
  while-condition test grammar reads a BARE number as a positional
  (`$3!`), so `take(N)`'s end is `__sh2c = start+N` assigned before the
  loop and `cond = "$i -lt $len -a $i -lt $cap"`. A cap over an
  UNPROVEN length refuses: `arrayLen` alone cannot `min` in the test
  grammar without more machinery than any corpus source needs.
- The skip init goes BEFORE the loop (the t83 rule — a per-iteration
  reset is a synchronous infinite loop), and when start is 0 nothing is
  emitted: every already-passing loop keeps byte-identical output.

**The boundary this cycle found — param/struct arrays cannot cross the
call boundary (the p3 probe).** `fn scan(items: Vec<i32>)` with
`for x in items` LOWERS and runs **empty** against rustc's `7 8`: a
param binds positionally from `getVar("i+1")`, which is a scalar
string, so a Vec param's runtime value is never an array — `arrayLen`
reads 0 and the loop silently iterates nothing. This is NOT new (the
`ty_from_type` Arr arm has always accepted annotated Vec params — the
annotation proves the TYPE, not the runtime representation), and it
applies equally to fields of struct params (`&prog.stmts` iterates
`objGet`-nothing at runtime). It cannot bite today: every class file
whose source is a param field or pattern binding STILL REFUSES deeper
(borrow, match, cast, nested items — verified: 0 of 11 files reached
rc=0), and no testdata pins an unproven source. Making them executable
needs the go-sh protocol — struct/slice values crossing calls as
`obj#`/`list#` ids — and until then the rule stands: **an unproven
source is accepted for iteration shape, and exact only for arrays the
frontend itself built.**

**Effect.** `for-loop iterator` **11 → 4**. The 7 that advanced:
`bin/sh2glsl.rs` → `method unwrap`, `glsl_backend.rs` → `cast`,
`scopes.rs` → `if-let pattern`, `metric.rs` → `&mut borrow`,
`strip.rs` / `isolate_accumulate.rs` → `match pattern`,
`transform.rs` → `nested item declarations` (the histogram's side
walls each +1–2). The 4 left are honest primitive walls, not arm
bugs: `cuda_backend.rs`/`vulkan_backend.rs` (`s.chars()` — needs a
byte/UTF-16-exact char iteration; the String::len() precedent refuses
exactly this units mismatch), `python_backend.rs` (`body.lines()` —
needs a split primitive with `lines()`' \r\n semantics),
`brace_fold.rs` (an `ExtNode::children_mut(..)` CALL source — the
callee must lower first). LOWERED **14/233** (eighth consecutive
deep-fix cycle). Pin: `t85_iter_window.rs` — MATCH vs rustc (skip,
skip+take, `&v` reference, by-value path). Gate: **62/76, 0 FAIL**;
fleet **rust 62/76 (81%)**; corpus `./fail` **563/563** and
`fail-estree` **563/563 + 563/563** (both run with
`OTRANSPILERL_SKIP_BUILD=1` against the current binary while a
concurrent core edit was mid-flight).

## v0.35 additions — `Option::map` / `unwrap_or` (the method-class head)

The survey found `method X on receiver` at **42 files** — second only
to `call to unknown function` (50) — headed by `unwrap_or` ×7, with
`map` and `as_deref` behind it. Option already had a proven convention
(t57–t62 pins, None ≡ `""`), so this was a **table gap, not a wall**:
three methods and the infer cases to chain them.

Mechanism (Opt-proven receivers only — the arm is gated on
`matches!(recv_ty, Ty::Opt(_))`, so an unproven receiver keeps
refusing rather than being guessed):

- **`map(C)`** — the receiver evaluates ONCE (a direct path reads by
  name; anything else hoists to a `__sh2o` temp), a fresh `__sh2m`
  tmp starts `""` (None), then an If `${r} != ""` branch binds the
  param from the payload, drains the closure's OWN hoists into the
  branch (body hoists are CONDITIONAL — `f` must not run when the
  option is absent), and overwrites the tmp. The None → `""` result
  is written FIRST so the Some branch can overwrite it in place —
  that ordering is what keeps branching legal inside an expression.
  The param registers with the PAYLOAD type while the body lowers
  (`as_ref` chains keep it proven), then **unbinds**: without that,
  a stale closure param refused the NEXT closure for a collision that
  no longer exists (the q1 probe: `a.map(…)` then
  `env::var(…).map(…)` in one fn).
- **`unwrap_or(D)`** — `unwrap_or("")` stays the identity read (the
  convention's absent marker). A NON-empty default lowers to three
  hoisted statements preserving Rust's EAGER contract: receiver first
  (direct path or `__sh2o`), `tmp = D` unconditionally, then If
  `${r} != ""` overwrite `tmp = r`; the value reads back as
  `getVar(tmp)` — the same hoisted-branch-in-value mechanism
  `is_none` and the panic guard already use.
- **`as_deref` / `as_ref` / `unwrap_or_default`** → identity
  (the reference erases in the store); **`unwrap_or_else`** with a
  non-empty default stays REFUSED (a lazy default inlined eagerly
  would run side effects Rust never runs).
- Infer side: `map` → `Opt(closure-body type)` — this is what proves
  `env::var(k).map(|v| …).unwrap_or(false)` as `Opt(Bool)` so the
  unwrap_or arm can fire; `unwrap_or` → the default's type.
- Standing caveat: `Some("") ≡ None` under the store convention — a
  default that would DISTINGUISH them needs a tagged representation,
  not the store (the option layer's documented boundary).

**Effect.** `method on receiver` **42 → 35**: 7 files exited the class
into their next walls. 3 of the 35 still block on these very methods —
`mir.rs` / `mir_new.rs` (unproven receivers, REFUSE > GUESS working as
intended) and `test_lowering.rs` (iterator `map`, a different receiver
class). `call to unknown function` is unchanged at 50 (the top class).
LOWERED **14/233** — ninth consecutive deep-fix cycle. The advanced
files' destinations are not individually attributed (no pre-edit
per-file snapshot was kept — the line-order heuristic over-generated,
counting supported `.iter().map().collect()` chains as sites).

Pin: `t86_or_map.rs` — MATCH vs rustc (`10|42|7`: Some transform,
None default, zero receiver, negative default). An `env::var().map(…)`
ambiguity during the cycle (HOME folding to `""` with the var set)
traced to a CONCURRENT CLI rebuild mid-probe, not this lowering — the
current binary matches rustc in BOTH directions (set → `/setvalue`,
unset → `fallback`).

Gate: **63/77, 0 FAIL** (14 SKIP); fleet **rust 63/77 (81%), exit 0**;
corpus `./fail` **563/563** and `fail-estree` **563/563 + 563/563**
(both with `OTRANSPILERL_SKIP_BUILD=1` — the concurrent `debashl`
edits still break the self-build).

Next walls this opened: `unwrap` (the corpus's Option endgame —
`unwrap` on a non-proven Some needs a panic branch in value position),
the remaining 35 method-receiver files' other methods, and the
unchanged head class `call to unknown function` (50) — the fn-call
surface (`cx.fn_rets` registration from `fn` signatures).

## v0.36 additions — cross-file linking (the head class), refusal isolation, `Box::new`

`call to unknown function` (50, still the top class) was a MODEL gap,
not a table gap: a single-file run refuses any callee whose body lives
outside the entry's mod tree even when that callee lowers cleanly on
its own. `link_crate` now extracts exactly the reachable items on
demand:

- **Resolution order** — registered fns first (the entry's own defs),
  then `use` tables, then `crate::`/`super::`/`self::` module
  resolution (`a/b.rs` or `a/b/mod.rs`; `Type::method` retries the
  module path one segment shorter), same-file items before crate-wide,
  and finally the crate-wide impl index for receiver-free associated
  fns (`Capabilities::default` shape). Every candidate is re-checked
  against the target file's OWN definitions, so a resolver guess can
  only refuse, never guess.
- **Rename-at-extraction** — an extracted `fn name` is re-identified
  to a collision-free qname (`shir__native_store_read_with_env`…), the
  call site rewrites to match, and resolution/verification iterate to
  a fixpoint (each rename can unlock the next resolution; `fresh_qname`
  keeps two same-stem `mod.rs` files from sharing a name).
- **Decls join with their impl blocks** — extracting a struct/enum also
  splices its `impl` blocks (same file first, crate-wide impl index
  second), because receiver calls dispatch through `Type_method`,
  which only registers when the impl is in the flat list. Linked
  decls also register into `cx.structs`/`cx.enums` — an extracted
  decl that never reaches the type tables would refuse every field
  read on it (P1 found exactly that during verification).
- **Per-item verification** — every extracted fn lowers once under
  isolation; a refusal drops THAT item only and the fixpoint re-runs
  (drops cascade down callee chains), while a non-refusal panic is
  surfaced as a bug instead of being dropped for. The entry then
  refuses honestly at its own call site — the verdict the single-file
  model always promised (`call to unknown function
  \`super::all_nodes::word_count\``, not a silent exit).

Two panic-payload bugs made this machinery look broken for its whole
first session — both are why the survey stalled at a silent `exit(1)`
with empty stderr:

1. `panic!("{REFUSE_MARK}")` packages `fmt::Arguments`, NOT `&str`
   (a formatted `panic!` builds Arguments eagerly), so
   `downcast_ref::<&str>()` never matched and every refusal read as a
   bug-panic. Refusals now `panic_any(REFUSE_MARK)` with a plain
   `&str` payload.
2. `is_refuse_payload(&p)` on a `Box<dyn Any + Send>` coerced by
   UNSIZING THE BOX ITSELF — `&Box<dyn Any> → &(dyn Any)` is legal
   (`Box<dyn Any>: Any`) and unsize beats deref — so the helper
   downcast the Box VALUE and returned false while an inline
   `p.downcast_ref` in the SAME arm printed the payload correctly.
   The call now passes `&*p`.

Both localise under `RUST_FRONTEND_LINK_TRACE` (stage markers +
`stage_t` elapsed readings + payload-value printing in the BUG-PANIC
and top-level-catch diagnostics — the trace that first named
`link_crate` as the 32.6 s sink).

Also in this window: **value-position `format!`** (the placeholder
machinery of `translate_format` reused as an interpolation value-node —
`{:?}` on proven ints exact, strings/bare `#?` refused), **`as_mut` as
the identity read** on Opt receivers (the guard-model rule `as_ref`
already had), and **`Box::new(v)` → identity** in `std_ctor_value` —
the same single-threaded transparency the `Atomic*/Mutex/Cell` arms
use (nothing observes the value between wrap and unwrap, Box moves
what it holds on assignment, and A1 models no destructor timing on
either side). The linker already skips `Box::new` at resolution, so
the arm IS its destination.

Perf (the survey could not otherwise finish):

- The crate-wide impl index pre-filters on DECLARATION-SHAPED text
  (`fn {method}`; `impl ` + type name) instead of `contains(ty)`:
  ty=`env`/`String` admitted ~all of `sh2perl/src`, a 197-file,
  16 MB syn sweep (~32 s) per invocation. Measured on
  `bin/python_backend.rs`: 45.8 s → 6.7 s, parses 197 → 9.
- The clean-lowering verdict cache is keyed by the FILE'S CONTENT
  (FNV-1a of its bytes; one file per key, atomic rename, directory
  versioned by the binary's mtime) instead of path+mtime: snapshot
  runs (fresh mktemp dirs) were always cold, and a path key binds a
  verdict to a location rather than the bytes it judged. A direct
  `RUST_FRONTEND_NO_EXPAND=1` run records its OWN verdict — the exact
  flags `lowers_clean` spawns — so a warm loop can pre-seed it.
- `harness/rust-dogfood.sh` runs the survey **PAR=8** (per-file rc+stderr
  replayed in order, so verdicts are byte-identical to serial), keeps a
  CONTENT-ADDRESSED snapshot (identical sources reuse one directory so
  the cache keys hold across runs), and streams per-file progress to
  stderr. Rationale: every file's verdict needs its own crate link
  sweep (~20–90 s), which serialised to a projected ~7 h.

Probes: `handlers/*.rs` now reach their HONEST verdict — the
dyn-dispatch family (`&dyn ChildExprRenderer`) refuses at its entry
call site (`super::all_nodes::array_len`, `super::all_nodes::split`,
`ir_expr_to_perl`) instead of a silent drop. `shir_passes/mod.rs`
still exceeds 150 s: its module tree spawns per-module checks, each a
cold full sweep on first contact (content-cached after).

Pin: `t87_box_new.rs` — MATCH vs rustc (`42|hello|x|9`: boxed int via
`*b` inside arithmetic, boxed string, struct-field `Box`, doubly-boxed
via `**n`). Method calls THROUGH the box (`s.len()`) still refuse —
receiver-method provenance, not the box.

Survey (the merged scoreboard, all 235 files, zero unresolved
timeouts): **LOWERED 14/235 (6.0%)** — parity with v0.35's 14/233 on
a two-file-larger tree. Passes: `ast.rs`, `ast_annotations.rs`,
`debug.rs`, `lib.rs`, `parser/errors.rs`, `parser/mod.rs`,
`parser/test_integration.rs`, `pipeline_native/capabilities/mod.rs`,
`render_ext/handlers/mod.rs`, `render_ext_estree/handlers/mod.rs`,
`render_ext_expr/handlers/cgo_call.rs`, `shir_passes/pattern/contains.rs`,
`transforms/sub.rs`, `variable_analysis.rs` — four of them hub/`mod`
files that first complete only once the clean-verdict cache is warm.
First-blocker histogram (class-stable): `call to unknown function`
**52** (head, was 50), `method \`X\` on receiver` 30 (was 42 at the
pre-v0.35 survey), `non-identifier binding` 20, `match pattern` 18,
`\`X\` borrow` 11, `method \`X\` on array receiver` 9, `if-let
pattern` 7, `nested item declarations` 6, `expression kind` 5. The
historical per-file pass list was never recorded (v0.35 says so
itself), so composition shifts against 14/233 cannot be attributed
retroactively — future cycles can be: the harness now streams a
per-file `--list` and the merged verdicts were kept at
`/tmp/dogfood.final.tsv` for this run.

Measurement hard-won notes (all reproducible): 53 files first read
TIMEOUT (>180 s) because every top-level entry re-checks the same
~235-module tree in THE SAME ORDER with no cross-process coordination
— 8 concurrent entries duplicate every child check (only 48 unique
verdicts after a full run). A unique-file pre-warm
(`RUST_FRONTEND_NO_EXPAND=1` over every file, PAR=8) fills the
content-keyed cache ONCE, after which the hubs complete in ~31 s
(`ast.rs` rc=0). A second artifact: 6 heavy entries starting
simultaneously each hit the 300 s cap while the same runs serially
finished in 31 s — hub-class files must be retried serially before a
TIMEOUT is a verdict.

Gate: **64/78, 0 FAIL** (14 SKIP) at pin time; t84 now matches rustc.

Next walls this opened: the dyn-dispatch family's real answer (a
concrete child-renderer argument instead of the trait object is a core
contract question), `method \`len\`` / `into_owned` on strings (the
heads behind `handlers/*`), and the per-entry crate sweep cost itself
(the index filters cut it 6×; a persistent cross-run parse cache is
the next step).

## v0.37 additions — enum payloads crossing a call, and the literal-match pin

t88_enum_payload (new) pins construction, the three pattern spellings,
`let … else` and nested `Some`/`None` over payload variants. Its first
executed-stdout diff isolated two bugs that kept a payload VALUE from
surviving a `&arg` (0 → 50, undefined → 107 / 7, 1 → 6):

- **the wrapper's inner read was `getVar`, the SCALAR view.** A payload
  crosses a call as `{v: …}` (the positional channel flattens arrays —
  bash `$@`), and the inner value came from `value_expr`, which for a
  name is `getVar` — bash's scalar-context rule returns ELEMENT 0, so
  `pick(&a)` carried `["Ctx::Pipe"]` for `Pipe(5)` and every field read
  came back "" (`v * 10` → 0; the `Exec` arms fell through to
  `undefined`; `tail` bound v="" → 1). A payload NAME now reads
  `arrayItems(name)` (`borrow_name` unwraps `&`, `array_items_call` is
  the value_expr Array node factored out); an inline ctor or `Color::Red`
  still lowers through `value_expr`, and the wrapper shape is unchanged.
- **a UNIT variant of a payload-CARRYING enum stored only its tag
  string**, so that arrayItems read returned `[]` and the callee matched
  no arm at all. `payload_ctor` now returns `[tag]` for that one case:
  `let` AND re-assignment (`plain_assign` grew the same setArray branch
  `lower_local` already had), so EVERY value of a payload-carrying enum
  lives in the arrays store and one read serves both shapes. A
  unit-ONLY enum keeps the plain tag string — nothing ever needs its
  fields.

Both are exact rather than approximate: a snapshot read of a shared
borrow is observable only through elements, and the store copy has
Rust's own move semantics for these types.

`t16_match_refuse` → `t16_match_lit`: literal arm patterns lower now
(`literal_test` in `one_payload_case`), so the pin's refusal stopped
happening — renamed to an acceptance test the stdout oracle covers. A
pin asserting a refusal that cannot occur fails the gate forever.

**Core (shared, single-owner — the v0.36 filing, now FIXED):**
`core-requests/rust-20261029-011959.md` (moved to `core-requests/done/`)
had two halves, both landed in `sh2perl`: dead-store-elim treats a plain
identifier string literal as a READ (the name can arrive as DATA —
`setArray("pair", ["t1"])` — and the runtime then resolves
`arrayIndex(getVar("x"), 0)` under it), excluding only a call's own
first argument so the write's own name cannot keep itself alive; and
estree's native-array fold vetoes a seed whose literal count exceeds its
call-name-argument count (`name_data`), keeping the data in the store
instead of a lexical `let` that no store read ever consults. New pins:
`array_name_as_data_keeps_store`, `name_as_data_keeps_store`.

Baseline note: `cargo test --lib estree::` shows 24 failures on this box
that reproduce identically with BOTH of this cycle's edits neutralized
(89 passed / 24 failed either way) — other in-flight core work in the
tree, not this cycle.

Gate: **66/79, 0 FAIL** (13 SKIP) — t84 and t88 green, t16 now an OK.
`fail-estree` after the core change: **ESTREE 563/563, PERL 563/563**.

## v0.38 additions — the slice pattern (`let [ … ] = x else`, `if let [ … ]`)

t89_slice_pattern (new) pins the pattern that opens dozens of the
corpus's own files (`let [a, b] = ws.as_slice() else { … }`): nine
`let … else` cases, three `if let`s and both `while let` forms, every
one checked against rustc through the executed-stdout oracle — the
matching cases AND the ones that fall through to the else branch.
t88_enum_payload grew four `if let` cases (payload arm, unit arm, and
both statement-position spellings) covering the second half of the
same change.

The lowering (`plan_slice_pattern`, shared by both forms):

- **the subject must be PROVEN an array** and hoists ONCE through
  `setArray` as an adopted copy — a plain assign would String() a native
  array to `"a,b,c"` and every index would read a single CHARACTER (the
  same rule the tuple and payload lets already use). `.as_slice()` is
  the idiom these files open on and it lowers as the receiver: a shared
  borrow is a snapshot, so the view IS the array (`value_expr` +
  `infer_ty` grew an `as_slice` case, gated on a proven `Ty::Arr` — an
  unproven receiver still falls through to the method table and
  refuses).
- **the length test is the match**: `${len} -eq N` for a fixed arity,
  `${len} -ge N-1` once a `..` relaxes it. The rest contributes no
  position of its own, and an element on its FAR side indexes from the
  end (`len - k` as a bare `Arith` Bin — `arith_bin` already returns the
  wrapped form, so `array_index_ast` would otherwise nest it twice).
- **each position binds with `arrayIndex`; a nested pattern recurses
  into the same machinery a match arm uses** — the element adopts into
  its own temp, slot 0 reads the tag, and the declared slots bind
  (`plan_payload_pat` with `payload=true`). A scalar element that
  reaches this path wraps to a one-element array whose tag test simply
  fails, i.e. the else branch — exactly where Rust would go too.
- **every pattern-derived test is parenthesized before joining**: an
  or-pattern cond is `A -o B` and `-a` binds tighter than `-o`, so an
  unparenthesized join would attach the length test to only the first
  alternative.
- `if let [ … ] = arr` reuses the plan: the hoists land before the If
  and the bindings enter the then-branch (the non-slice forms keep the
  option-layer temp assign + `iflet_cond`).
- `while let PAT = expr { … }` restructures the way the hoisted-cond
  while already does — `while true { <subject assign>; if <test> {
  <binds + body> } else { break } }` — because Rust re-runs the
  scrutinee every iteration, so the subject assign belongs INSIDE the
  loop. Both the slice pattern (bindings in the then-branch) and the
  option layer (the temp assign + `iflet_cond`, binds before the If — a
  name only reads where the body runs) go through it; 41 source files
  carry a `while let`.

- `if let` / `while let` over an ENUM (or a literal) share
  `iflet_pattern_test`: a payload subject adopts through setArray and
  reads slot 0 as its tag — the match arm's own rule — while the
  OPTION layer keeps its temp assign exactly as t62 pins it (the
  `option_like` split decides; `Some((a, b))` is transparent for a
  tuple payload and plans the inner tuple pattern like the bare tuple
  pattern, pinned by t64_iflet_tuple). Two copies of this dispatch
  existed and only one was reachable: `if_value_node` (the if-as-value
  tail path) had its own `if let` lowering that knew only `Some`/`None`,
  so `if let Ctx::Pipe(v) = c { v * 2 } else { -5 }` refused at line 4
  while the statement form lowered. Both now call the same helper, and
  the bindings enter the THEN branch (a name must not exist when the
  pattern failed).
- **`payload_subject` reads a LOCAL payload value with `arrayItems`.**
  It unwrapped the `{ v: … }` wrapper for a payload PARAM and otherwise
  fell back to `value_expr` — a SCALAR store read — but a local's ctor
  stores through `setArray`, i.e. in the arrays store, so the read came
  back "", the tag test compared "" against `"Ctx::Pipe"`, and every
  payload arm went to else (measured: `stmt-iflet ` where rustc printed
  `stmt-iflet 5`). `Ty::Enum(owner) && enum_carries_payload(owner)` now
  returns the same `arrayItems` node value_expr already gives a proven
  array.

Refusals (REFUSE > GUESS): an unproven subject ("right-hand side must
be a proven array"), a BOUND rest (`rest @ ..` — a sub-slice value has
no store construct), and two rests in one pattern.

Not covered here, and measured rather than assumed: an array PARAMETER
still binds positionally as a scalar (`fnValue` flattens arrays through
the `$@`-shaped channel), and an array literal whose elements are
themselves payload arrays cannot be built — the emitter renders an A1
`Array` as `[].concat(…)` and the runtime's `setArray` splices a native
array element, so the nesting flattens. Both are separate classes; the
slice lowering is what gets a file to its next honest blocker.

Gate: **67/80, 0 FAIL** (13 SKIP).

Dogfood scoreboard (`harness/rust-dogfood.sh --list`, 235 files of
`sh2perl/src`), measured with this cycle's binary:

- **9 of 235 lower cleanly** — 5 in the standard 120 s run, plus 4
  more that the 120 s cap had been reporting as TIMEOUT
  (`parser/mod.rs`, `render_ext/handlers/mod.rs`,
  `variable_analysis.rs`, `pipeline_native/capabilities/mod.rs`; the
  first two pass under the cap too when the box is quiet, so the
  headline number moves between 5 and 9 with load alone).
- **23 files still produce no verdict at 600 s.** That is not a
  refusal: the cost is in the expand+link fixpoint, measured on
  `ast_words_clean.rs` — with link ON it emits not one `[stage]` line
  in 100 s, while `RUST_FRONTEND_NO_LINK=1` answers in under 45 s
  (`expression kind \`if\` (line 46)`) and `RUST_FRONTEND_NO_EXPAND=1`
  answers equally fast. Either flag alone unblocks it; together the
  closure explodes. Every one of the 23 is a big file (ir.rs, shir.rs,
  estree.rs, the backends, the `mod.rs` files) — the transpiler's own
  core, so the frontier for the hardest files is currently
  un-measurable.
- First-blocker histogram over the 203 files that DID answer:
  `call to unknown function` **48**, `method X on receiver` **33**,
  `X borrow` **11**, `method X on array receiver` **10**, `binary
  operator in arithmetic` **9**, compound-subject condition **8**.
  The 7-file `if-let pattern (only Some(x) / None)` class that led the
  previous histogram is gone — those files now stop one class deeper.

## v0.39 additions — bool `|` / `&` (Rust's NON-short-circuiting or/and)

t90_bool_bitops (new, 12 cases) pins the operator pair that opens
`expr(path) | expr(content)` — the transform-fold idiom behind a
handful of `sh2perl/src` files — in every position it appears:
condition, value, and `|=`/`&=` on a bool, plus the int spellings that
must NOT change. All 12 are checked against rustc through the
executed-stdout oracle.

The rule is the same one every other bool/int ambiguity here uses: **the
operand TYPES decide, never the operator.** `bool_bitop` requires both
sides to infer `Ty::Bool` (recursing through nested bitops), because
the two spellings are observably different programs in this runtime —
JS `a | b` on booleans stores `1`/`0` and prints `"1"` where Rust's
`{}` prints `"true"`, and truncates to int32. So:

- `infer_ty` answers `Bool` for `BitOr`/`BitAnd` over two bools and
  `Int` otherwise (the type the value and condition paths both read).
- In CONDITION position a bool bitop lowers through the test grammar
  exactly like `&&`/`||` (`-o` / `-a` over proven-bool operands), and
  in VALUE position through `test_call` — the native JS boolean that
  prints like Rust's `{}` for bool. `-o`/`-a` do not short-circuit
  either, which is exactly what Rust does here.
- **`hoist_cond_calls_ctx` now distinguishes the two pairs.** `&&`/`||`
  set `child_calls = false` (Rust may skip the right operand, so
  evaluating a call it would not run would be guessing about side
  effects — those positions still refuse). A bool `|`/`&` sets
  `child_bool = true` but keeps `child_calls` ON: both sides always
  run, so `if probe(true) | probe(false)` hoists both calls. t90's call
  leaves are the proof — the printed `probe called` lines are the
  oracle's evidence that nothing short-circuited.
- compound assign was already gated on the same type test
  (`bitwise && matches!(ty, Some(Ty::Bool))` → the `-o`/`-a` test call;
  an unproven target refuses loudly rather than storing `1`), and int
  `|`/`&` keep the arithmetic path (`n1 = 6 | 3` → 7, `n2 = 12 & 10`
  → 8 in the same file).

Rustc's own precedence is part of the test: `|` binds TIGHTER than
`==` (and looser than `&`), so `x == 1 | x == 2` is a chained
comparison and does not compile — the mixed case is spelled `(x == 1) |
(x == 2)`, which pins the parenthesized test-string join too.

Gate (together with the v0.40 work below): **69/82, 0 FAIL** (13
SKIP), t90 + t91 green.

## v0.40 additions — runtime int bitwise/shift in arithmetic position

t91_bitwise_arith (new, 11 statements) opens the class the v0.39
change could not touch: `n << 3`, `12 & n`, `n ^ 5`, `n >> 1` where the
operands are RUNTIME values (constants already folded through
`bitop_fold`, which stays — i128 math needs no width guess). The
frontend used to refuse every one of these as "binary operator in
arithmetic" rather than hand the emitter a JS int32 operation.

**What made it safe is a probe, not a decision.** The A1
`ArithAst::Bin.op` field is a raw `&str` (the deserializer keeps it as
written), and its vocabulary is the JS/bash SYMBOL — feeding the core's
own shell path (`x=$(( n << 3 ))` → `--shir`) emits `"<<"`, `"|"`,
`"&"`, `"^"`, `">>"`, and `arith_to_estree` passes the op straight into
the JS `BinaryExpression.operator`. The enum spelling is a different
node's vocabulary: `"ShiftL"` in an Arith op parses cleanly and then
renders as `n ShiftL 3` — a `SyntaxError` in the runner (measured).
So `bitop_sym` emits exactly those five symbols, and the `BinOpKind`
names are never used here.

Domain, stated because it is not proven: JS's bitwise ops coerce to
ToInt32, which is bit-exact for Rust's default **i32** and for **u32
masks** (ToInt32 yields the same bits) — the same boundary the store's
width-less int model already has for `+`/`*` float64 arithmetic. A
source relying on i64-wide bitwise results is outside what this
frontend can prove, and the shift-count behaviour (JS masks the count
to 5 bits, Rust panics in debug past the width) is pinned only for
counts < 32 in the oracle test.

The four positions t91 pins: value operands, a nested tree with Rust's
own precedence (`(n << 1) + 2`), a **comparison operand** — the bitop
side hoists whole to a temp because `arith_composite` already counts
any non-comparison binary as one, so `if (n | 4) > 10` never reaches
`operand()` — and the compound forms `<<=` / `|=` on a proven int.

Gate: **69/82, 0 FAIL** (13 SKIP).

## v0.41 additions — or-pattern bindings at DIFFERENT slots

t92_or_pattern_slots (new, 11 cases) opens the histogram's 10-file
`or-pattern binding (the variants store it in different slots)` class —
every one of them in `transforms/*.rs` and `shir_passes/`, the crate's
own statement walkers. The shape:

```rust
IrStmt::Block(body)
| IrStmt::Function { body: b, .. }
| IrStmt::Subshell(body)
| IrStmt::Background(body) => { … }
```

rustc requires every `|` branch to bind the SAME names, but each
branch reads them from ITS OWN slots — `Block`'s payload field 0 versus
`Function`'s third named field — so the old single set of binding
assigns could not serve two branches and refused rather than pick one.

The fix keeps the refusal's honesty and moves it one level down: the
CONDITION still tests the alternatives as one `-o` chain (one hoisted,
adopted copy of the subject, one tag read — nothing is evaluated
twice), and inside that guard the binds are wrapped in a per-
alternative re-test of the SAME subject, right-folded into nested `If`s
with the last alternative as the `else`. First match wins, which is
Rust's own or-pattern rule, and each branch assigns its own slot map
(`plan_payload_pat` now records each alternative's `(name, slot, ty)`
instead of merging into one list). The refusal is kept for the shapes
the chain cannot express: a folded `1 -eq 1` (a `_` branch, where the
alternatives no longer line up one test each) and the single-branch
case — binding from the wrong branch would be a guess.

A non-payload subject is exempt from the whole question: those binds
go through `getVar(temp)`, so the slot never reaches the assign.

Measured: `ternary_desugar.rs`, `grep_o.rs` and `strip.rs` — the class
first three — now stop one class deeper (`method \`any\` on receiver`,
`expression kind \`if\``, `call to unknown function \`std::mem::take\``)
instead of at line 64.

Gate: **70/83, 0 FAIL** (13 SKIP), t92 green.

## v0.42 additions — the panic family & `.collect()` in VALUE position

**Panic-family macros (`panic!` / `unreachable!` / `todo!` /
`unimplemented!`)** — 37 sites tree-wide (census: 20 panic, 17
unreachable), previously refused as ``macro `X!` in value position``.
The shir.rs arm `other => unreachable!("…")` is the single site behind
the histogram's biggest class: `expr_to_estree` dropped there,
`expr_to_estree_pub` cascaded a round later, and all ~20
`render_ext_estree/handlers/*.rs` files then first-blockered on
``call to unknown function `crate::shir::expr_to_estree_pub` ``.

Each macro lowers to the SAME arm `.unwrap()`'s panic guard already
uses (v0.25): the message >&2 through the `eprintln!` Redirect byte
shape, then `exec("exit", [101])` = native `process.exit(Number(101))`,
Rust's panic code (probe-verified 101/101 by t72). Three positions, one
rule: STATEMENT (`panic!(…);` via `lower_expr_stmt`), the whole
statement (`unreachable!()` with no semicolon via `Stmt::Macro`), and
VALUE — where Rust's `!` never yields, so the exit call IS the value
node and the message hoists ahead of the statement that needs it.

The message prints ONLY when `print_node` (factored out of
`lower_print_macro`, so print!/println!/eprintln! and the panic message
can never disagree) renders it exactly. A width spec, a `{:?}` on an
unproven value, a non-literal head — those REFUSE, and a refusal is a
panic, so the attempt runs under `catch_unwind` with `VERIFY_SILENCE`
set and swallows ONLY a `REFUSE_MARK` payload (a bug-panic still
`resume_unwind`s). What remains is the exit alone: stdout and the exit
code — everything the gates compare — are exact either way, and
printing nothing beats printing bytes rustc would not.

**`.collect()` in VALUE position.** `parse_collect_chain` was consulted
ONLY by the `let` / assign statement forms, so the shir.rs idiom
`arguments: args.iter().map(expr_to_estree).collect()` fell through to
the method table and refused ``method `collect` on receiver``.
`value_expr` now builds the same accumulator loop into a fresh temp and
hoists it, in two shapes: as the expression itself (returns the temp's
`arrayItems` read) and as a RECEIVER (`…collect().len()`), where the
chain hoists first and dispatch re-runs against the TEMP — the
plain-variable-only handlers need a name, exactly the hoist
`hoist_for_value` applies to field/method leaves.

Two supporting rules, both pinned by t95:

- `infer_ty` types a supported chain as `Arr(elem, None)` (last map's
  value type, else the source element type). Without it the temp was
  Unknown and `.len()` refused even though the value lowered.
- the result rides **`arrayItems`**, the native-array read `let b = a`
  lowers through. `getVar`'s scalar view returns element 0 — with it
  the t95 for-loop printed ONE of the three elements, because the
  for-loop's own array copy emits `setArray(tmp, [getVar(arr)])`.

Still refused (unchanged, and NOT introduced here): a `Vec` PARAMETER
as the chain source (no proven length — "iterator source length
unproven"), and an ARRAY passed as a function argument (the callee's
`v[0]` reads nothing — measured on the plain `let` form first, so it is
a pre-existing store gap rather than a collect lowering bug).

Probes: `t93_panic_value` (reached value-position panic with a rendered
message), `t94_panic_dropped_msg` (refused format -> message dropped,
exit alone; both non-value spellings), `t95_collect_value` (receiver,
for-loop source, reference-typed filter). Gate: **73/86, 0 FAIL**
(13 SKIP).

## v0.43 additions — `loop` / `break` / `continue` (the diverging tail)

Two positions, both previously refused (`loop values not supported` /
`statement form`):

**1. Statement position.** `loop { … }` lowers to the constant-true
`While` the `while let` form already emits (`test("1 -eq 1")`), so
`break` / `continue` become the core's own statement nodes and keep the
renderer's existing rule for them: native `break`/`continue` where the
loop is a native `for`/`while`, `sh2.break()`/`sh2.continue()` inside a
loop-helper body arrow — a native one there would only leave the
callback, and the loop would spin on (the same reason a `return` in that
position is a signal).

**2. A diverging loop as a value-returning fn's TAIL** — the `bc.rs`
`cmp_level` shape:

```rust
fn cmp_level(...) -> Result<V, E> {
    loop {
        …
        return Ok(v);   // every value path returns from INSIDE
    }
}
```

rustc accepts it only because the loop's type is `!`: the statement
itself needs no value, so the tail rule only has to accept the BLOCK and
let every path `return`. Before v0.43 this refused at `loop`, and
`Eval_cmp_level` was the first blocker on **nine**
`render_ext_estree/handlers/*.rs` files — the crate's own handlers, the
dogfood corpus's largest single wall at the time.

**The value had to cross the RETURN boundary.** A lifted define is
hoisted to a native `function`, and a `return` inside its runtime loop
body arrives at that boundary as a thrown RETURN signal. The boundary
swallowed it and fell off the end — value channel `undefined` — so
`pick(x)` in value position printed `undefined` while the SAME function
returned correctly with no loop around its `return`. The core's
`wrap_return_signal_catch` (shir.rs) now returns
`sh2.returnSignalValue(e)`, and the runtime keeps the ORIGINAL `return e`
argument on the Signal as `raw` (`Number("abc")` is NaN, so the numeric
status alone cannot carry a string back). Shell call sites are
unaffected: they read `sh2.lastExit` through their status sequence, never
the define's JS return value.

**Still refused (pinned):** `break <value>` (t97 — the result would have
to ride a temp and be read back out after the loop) and LABELS:
`'outer: loop` / `break 'outer` / `continue 'outer`, where the core's
Break/Continue cannot name their target and an unlabeled guess would
exit the WRONG loop. **t22 graduated:** `t22_loop_refuse.rs` asserted
`loop { println!("spin") }` MUST fail, which became false the moment
statement `loop` lowered — the slot now pins labels as
`t22_labeled_loop_refuse.rs`.Probes: **t96_loop_tail** (statement `loop` with `continue` skipping one
summed iteration + `break`, and the diverging tail — byte-exact against
native rustc), **t97_loop_value_refuse**, **t22_labeled_loop_refuse**.
Gate: **74/88, 0 FAIL** (14 SKIP).

## v0.44 additions — `.collect()` over an unproven length, the array parameter, and the linker's blind spot at `map(F)`

Three changes, one measured outcome: the `collect` class fell from
**13 files to 2** in the method-on-receiver frontier.

**1. An unproven length is no longer a refusal — the bound is
`arrayLen(src)`.** `collect_chain_stmt` required a compile-time length
and refused everything else (`iterator source length unproven`), because
the fallback it had was `param("len")`, which folds to
`String(getVar(name)).length` — the SCALAR view of element 0, not the
element count (core-requests/done/rust-frontend-20260824-param-len-
arrays.md: on bash `${#a}` for `a=(10 20 30)` is **2**, the length of
`"10"`). A proven `Ty::Arr(..)` source now hoists
`arrayLen(src)` → `${#src[@]}` once before the loop. `Skip` and `Rev`
still require a literal bound — the start offset and the `bound - 1 -
idx` position are literals — so those keep the refusal (REFUSE >
GUESS); `Take(n)` was already exact without one.

**2. The array PARAMETER now binds as an array — for a one-parameter
signature.** The caller's array is FLATTENED into the positional
channel (`fnValue` splices a nested JS array exactly as bash splices
`"${a[@]}"`), so the standing `param i <- getVar("i+1")` binding took
ELEMENT 0 as a scalar. Measured before the fix: for `fn build(xs:
&[String])` fed `&["alpha","beta"]`, `arrayLen(xs)` answered **5**
(`len("alpha")`) and `arrayIndex(xs, 0)` returned `""`. A single-array
signature is rebuilt exactly by `setArray(xs, [listVar("@")])` — the
whole `$@`, which `setArray` splices as a native array. A MULTI-
parameter signature still cannot be re-split (the flatten is total), so
those keep the scalar binding FRONTEND.md already documents; widening
that needs a contract change, not a frontend guess.

**3. `LinkWalk` now resolves a function reference passed as a `map`
argument.** It overrode `visit_expr_call_mut` (so `f(x)` linked),
`visit_type_path_mut` and `visit_expr_struct_mut` — but nothing for
method-call ARGUMENTS, so `args.iter().map(expr_to_estree).collect()`
never resolved its callee: the chain parser requires the name in
`cx.fns`, gets `None`, and the file refuses with the WRONG class
(`method \`collect\` on receiver`) instead of linking. Only `map` is
walked — Rust puts a callable there by its own rules and
`walk_iter_chain` accepts nothing else; value-taking methods
(`push(x)`, `contains(&x)`) stay untouched, because LinkWalk has no
scope information and a local named like a crate fn must never be
rewritten. With the arm in place the trace shows the link firing
(`[link+] fn sh2_call from estree.rs -> estree__sh2_call`) and **11 of
the 13 files leave `collect` behind in one step.**

The frontier those files moved to is the honest next one:
`call to unknown function \`sh2_call\`` on **12** files — a linked fn
whose own body refuses gets dropped by the verify fixpoint, and its
callers then refuse with the class-stable message (the `linked_orig`
map prints the ORIGINAL name, so the histogram names `sh2_call`, not
`estree__sh2_call`).

Probes: **t98_collect_slice** — `.collect()` over a `&[String]`
parameter in BOTH positions (the accumulator `let`, printed so the
oracle sees the CONTENT, and the chain directly as a struct-field
expression), byte-exact against native rustc.
Gate: **75/89, 0 FAIL** (14 SKIP).
Dogfood: over the 43 files whose first blocker was
`method \`X\` on receiver`, the method histogram went `collect` 13 → 2
(`insert` 5, `parse` 4, `any` 3, …) with all three changes in. The
full 235-file run measured in the same session — after the
`arrayLen` bound and the array-parameter binding, but BEFORE the
linker arm — read **7 clean / 228 refused / 47 no-verdict-at-300 s**;
the 11 handler files it still counted under `collect` are exactly the
ones the linker arm then moved.


## v0.45 additions — dependency-only types, and the callee inside a macro token stream

Two blind spots, both on the linker side rather than in any lowering
rule, and one measured outcome: **LOWERED 7 → 14 of 235 (3.0% →
6.0%)**.

**1. A type that lives in a DEPENDENCY is declared, not extracted.**
`serde_json::Value` is this transpiler's own node type (estree.rs's
`Expr::Literal { value: serde_json::Value::String(..) }` plus ~168
`Value::from(..)` sites) and no crate link can extract its declaration,
because it is not in a file of this crate: every construction refused
`call to unknown function \`serde_json::Value::String\``, and the verify
fixpoint then DROPPED the callee and took its callers with it. That is
exactly how `estree__str_lit` disappeared — its own body lowers clean
(verified by probe), but it constructs a `Value`, so the fn carrying
the `str_lit` first blocker on **22** refused files vanished. The
frontend can now register a dependency enum through
`seed_dependency_enums` + `register_enum_decl` (the registration code
hoisted out of the crate loop so both paths are one): the six-variant
declaration is stated in the source exactly like the dependency shapes
already hardcoded (`Box::new`, `std::process::exit`, `Cell::replace`,
`RwLock::read`, `Arc::new`) — declared, never guessed from usage — and
is seeded AFTER the crate's own items, so an in-crate `Value` still
wins. Variant construction now lowers; `Value::from(..)` is a TRAIT
impl, not a variant, and still refuses honestly.

**2. A callee inside `vec![ … ]` was invisible to LinkWalk.** syn's
visitor stops at `TokenStream`, but lowering parses those very tokens
(`vec!` is the same `Punctuated<Expr>` parse), so
`vec![str_lit(v), …]` kept its bare name while the linker had
registered `estree__str_lit`. Instrumented: **all 137 rewritten
`str_lit` sites in shir.rs came from ordinary call syntax** — every
site inside a macro argument was unwritten, and the refusal prints the
ORIGINAL name through `linked_orig`, so the histogram blamed `str_lit`
for a callee that its own probe passed clean. Rather than teach the
walk to re-serialize macro tokens (the crate has no `quote`, and a
round trip would have to reproduce multi-segment paths token by token),
`call_target` now falls back to a UNIQUE `__name` suffix: `fresh_qname`
keys extraction by (file, item), so exactly one linked name ending in
`__<n>` IS this callee; two or more stay ambiguous and refuse exactly
as before. Three guards keep it from rebinding anything: it runs only
in a function position (Rust's own rule), only after the Fn-typed
VARIABLE check, and never for a name already bound as a local or
static — a closure shadowing a crate fn still refuses.

Probe: **t99_value_str** — a struct-variant construction of a payload
enum plus `.to_string()` on a `&str` binding (the whole body of
`estree::str_lit`), byte-exact against native rustc. It declares its
own local `Value` so rustc can compile without the serde_json crate;
the registration path is the same one the seed takes.
Gate: **76/90, 0 FAIL** (14 SKIP).
Dogfood (`harness/rust-dogfood.sh`, FE=release, TMO=120, src hash
`0fe96d2f3686d2a0`, 235 files): **14 LOWERED / 221 refused, no
timeouts**, with `call to unknown function` as first blocker on **18**
files. The v0.44 entry's 7-clean figure was taken at TMO=300 on a
different snapshot — the live tree is edited by fleet workers, so the
two runs are not strictly comparable and neither number is blended
with the other. Remaining unknown-function files are `Value::from` and
friends (a trait impl, not a variant) and helpers whose own bodies
still refuse.


## v0.46 additions — `as_ref` is the view, and the `@`-alias over a tag or-pattern

Two lowerings that are really one story: clearing `as_ref` moved the
first blocker on **57 of 235** files, and every one of them landed on
the SAME next wall — `payload field pattern`, which went **2 → 59** in
the run immediately after. Clearing that wall put those files on the
next one (`method \`X\` on receiver`, 31 → 88). No file reached zero
refusals, so LOWERED is unchanged at **14/235**; what moved is the
frontier, and it moved twice.

**1. `x.as_ref()` lowers as `<identity>` — it is the shared-borrow
view.** Every receiver the std/serde surface offers (`Option`,
`Result`, `Box`, `Cell`, `Mutex`, `Rc`, anything `AsRef<T>`) returns a
BORROW, and the frontend's standing rule is that a shared borrow
cannot mutate through the original — the rule that already lowers
`&x` to `value_expr(x)`. So the view IS the value: `Some(x).as_ref()`
is `Some(&x)`, which erases to `Some(x)`. The arm therefore ignores
`recv_ty`, and that is the whole point: the refusal printed the EMPTY
`Ty::Unknown` label (`on receiver`) because the receiver was unproven,
not because anything about the conversion was uncertain — no receiver
type can turn a borrow into a conversion. Verified against the corpus:
**802 `.as_ref()` call sites, 0 crate-defined `fn as_ref`, 0 turbofish**
(`.as_ref::<T>()`), so the target type is never even named. It was the
first blocker on **57** files — ten times the next method (`contains`,
6) — and is now a no-op.

**2. `field: name @ (Unit | Unit | …)` — the @-alias over an or-pattern
of unit variants.** All 59 files that inherited the wall refused at the
byte-identical place: `shir.rs:67709`, `expr_to_estree`'s
`IrExpr::BinOp { op: op @ (BinOpKind::Eq | … | BinOpKind::Ge), lhs, rhs }`.
Two facts make the lowering exact rather than a guess: a unit
variant's value **is** its tag string (the same value
`one_payload_case`'s `Pat::Path` arm tests), so the binding reads the
slot it already is — no conversion, no second layer out of one slot —
and each alternative is that same tag test, OR'd as `( t = "Eq" -o … )`
to match `parts.join(" -a")`'s AND of the rest. Anything richer still
refuses: a binding INSIDE an alternative, or a payload variant, needs
a layer the store cannot read.

**3. The companion gap the probe found: `op: Op::Concat` — a plain
unit variant as a field's whole test.** `field_pattern` had no arm for
`syn::Pat::Path` at all (only the `None` spelling) and refused a shape
`one_payload_case` already handles at the top level and the payload
model represents exactly. Writing t101 is what surfaced it — the probe
refused on its SECOND arm, not the one under test.

Probes: **t100_as_ref** (match through the view, a string receiver,
and a discarded statement-position view) and **t101_alias_pattern**
(the shir.rs arm verbatim: alias binding read back by an inner `match`,
plus the diverging `_ => unreachable!("… {op:?}")` arm that follows it
in the real source) — both byte-exact against native rustc.
Gate: **78/92, 0 FAIL** (14 SKIP).
Dogfood (`TMO=300`, src hash `9662a76c73366ade`, 235 files):
**14 LOWERED / 221 refused / 0 timeouts**, and each of the 14 files
that passed at v0.45 was re-run individually and still passes — no
regression. The TMO is part of the measurement: at `TMO=120` the same
binary reads 8 LOWERED with **40 timeouts**, because a file that now
gets deeper into `expr_to_estree` takes longer before its verdict than
one that refused at line 67709 — deeper progress looks like slowness,
so the 300 s run is the comparable one.

Next wall: `method \`X\` on receiver` on 88 files (the tree-wide
method census says `unwrap_or` 511, `contains` 1135, `any` 488, `insert`
410 sites), and 9 of the 14 unknown-function callees still drop in
verify on a receiver method of their own.


## v0.47 additions — `let x = match … { … }` registers the binding's type

One result dropped on the floor, one line of fix, and the wall 59 of
235 files were queued behind moves again: `shir.rs:67730` → `67750`.

`lower_local`'s Match arm called `match_value_node` and returned
WITHOUT inserting into `cx.vars`, while the `Expr::If` arm directly
below it has always done `cx.vars.insert(name, branch_ty(..))`. The
typing itself was never broken: `infer_ty`'s Match arm already reads
the FIRST arm with a provable type (rustc guarantees all arms have
one) — the result was simply discarded. So
`let js_op = match op { Op::Eq => "==", … }` gave a binding whose VALUE
had been proven one line earlier and whose TYPE still read Unknown,
and the next line, `js_op.to_string()`, refused
`method \`to_string\` on receiver` at shir.rs:67730 — inside
`expr_to_estree`, the one callee every one of those 59 files funnels
through. Fix order matters too: the type is inferred BEFORE the write,
the same rule the note a few lines down states (infer_ty reads vars).

Probe **t102_let_match_ty** is discriminating by construction:
`s.to_string()` maps to `<identity>` ONLY on a proven `Ty::Str`
receiver and an unknown receiver refuses outright, so native rustc and
the lowered JS can never disagree — the probe either lowers or does
not. Verified by flipping the fix off: with the `cx.vars.insert`
removed it refuses at its own `s.to_string()` line (34); with it, it
lowers and matches rustc byte-for-byte.
Gate: **79/93, 0 FAIL** (14 SKIP).
Dogfood (`TMO=300`, src hash `eb14f4551be0cfae`, 235 files): **12
LOWERED / 213 refused / 10 TIMEOUT** — and each of the 14 files that
passed at v0.46 was re-run individually at the same 300 s budget and
all 14 still pass, so there is no regression: the 10 timeouts are
8-way contention (a file that now lowers deeper runs longer before its
verdict), not verdicts. `method \`X\` on receiver` stays the top
first-blocker class at 87.

Next wall, diagnosed rather than guessed: `shir.rs:67750`,
`*AND_OR_DEPTH.lock().unwrap() > 0`. The mechanism is complete on
paper — `ty_from_type` maps `Mutex|RwLock|Cell|RefCell` to `Ty::Lock`,
and `infer_ty` already has both `"lock" … if rty is Lock => rty` and
`"expect" | "unwrap"` through `Ty::Lock(inner) => inner` — so the
receiver must be reaching them as Unknown. It is:
`static AND_OR_DEPTH: Mutex<usize>` lives in **shir.rs**, and the
linker extracts `fn` items plus struct/enum/type declarations, never a
`static`; the statics pre-pass runs over `flat` only, so when shir.rs
is the LINKED file the item never joins `flat`, is never registered in
`cx.statics`, and is never emitted as a global either (which the
initializer `Mutex::new(0)` would need to be, for the read to be
correct and not merely typable). The fix is to pull a referenced
static/const out of an extracted fn's ORIGIN file the same way decl
deps are pulled today — that is the shape of the next cycle.


## v0.48 additions — the static is pulled, `Value::from` erases, and the short-circuit becomes statements

Three lowerings, each one the wall the previous one exposed, and the
frontier moved twice. Same callee throughout: **`shir.rs`'s
`expr_to_estree`**, the one every `render_ext_estree/handlers/*` file
funnels through, walked 67730 → 67750 → 67766 → 67638 → **67517**.

### 1. The linker pulls a referenced `static`/`const` (v0.47's diagnosis, landed)

`LinkTarget::Static` + a third `ItemKind` in `resolve`, so a VALUE item
resolves with the same order as everything else (the ORIGIN file first,
then the use table / globs) with a different item searched. The walker
gains `visit_expr_path_mut`: a bare single-segment value path — the one
shape none of the other arms sees, `*AND_OR_DEPTH.lock().unwrap()` holds
no call, type path or literal to hang on — pulls the item and rewrites
**nothing**: the emitted name IS the written name, so a local of the
same name still shadows it exactly as in Rust. What says so is
`LinkWalk::bindings`, every `Pat::Ident` in the item (let/params/`match`
arms/`for` heads/closures/nested fns) collected by a `syn::visit` pass;
LinkWalk has no scope model beyond it, and a hit skips the pull.

Dedupe is `root_statics`: a static already in ROOTS joins `flat` on its
own, so a second copy would push the same global twice — and a linked
file redeclaring a root's name then refuses at its site rather than
reading the entry's value (REFUSE > GUESS).

**The near-miss worth recording:** the first version put
`visit_expr_path_mut` in an *inherent* `impl LinkWalk` instead of the
`VisitMut` trait impl. It compiled clean, ran clean, and was never
called — zero `[link+] static` lines and a run indistinguishable from
the baseline. Counting the trace lines is what caught it; a passing
gate would not have (`make test` never exercises the linker). Wall:
**67750 → 67766**, and one entry now pulls 76 of shir.rs's statics.

### 2. `serde_json::Value::from(x)` is x — 178 sites, 7 files

The JSON value IS x, so the conversion erases like `String::from`
already does: serde_json's `From` impls map a proven **scalar** onto
exactly its own JSON form (Number ← int, Bool ← bool, String ← str) and
the emitted node carries that same serde_json value. A type whose JSON
shape is not its store shape has no identity — a struct's fields
rename/order through `Serialize`, Option's `Some`/`None` maps to null
where None≡"" reads "" — so the gate is
`matches!(infer_ty(..), Int | AtomicInt | Bool | Str)` and anything else
refuses at the call site. The **`serde_json` prefix is required**: with
`segments[nsegs.wrapping_sub(3)]` unchecked, any in-crate type owning a
`Value::from` would be hijacked by this arm before `call_target` ever saw
`Value_from`. Probe **t103_value_from** pins it (int branch, the 128
literal sites), with a control proving the gate discriminates: the same
program under `mymod::Value::from` still refuses
`call to unknown function \`mymod::Value::from\``. Wall: **67766 → 67638**.

### 3. Short-circuit as statements — the `condition expression` wall, 53 files

`if !f(a) || g(b) || h(c)` has always refused: the test grammar cannot
hold a call, and hoisting one is wrong because Rust SKIPS the right
operand once the left decides — an eager temp runs a call Rust never
runs (the `calls_ok` doc's standing REFUSE > GUESS). Measured as the
**#1 first blocker at 53 files**, every one of them the same line in the
same callee.

It lowers as statements instead, so the skip is preserved by
construction — no purity analysis of the callee needed, the guard IS
the skip:

```
    t = <A>; if (!t) { t = <B> }        (A || B)
    t = <A>; if ( t) { t = <B> }        (A && B)
```

`bool_value` recurses through nested operators, and each level's
statements land in the branch that guards them, so `h(c)` runs only
after both earlier operands were false, in Rust's order. The LEFT's
statements go to `out` (it always evaluates); the RIGHT's go into the
branch body. Leaves are `value_expr` unchanged — a call stays inline, a
comparison becomes the runtime's `test(..)`.

Why the temp is safe to read: it is read ONCE, by the test grammar's
`$t = "true"`, which **stringifies** — a native JS boolean and a
`"true"/"false"` store string both read exactly like Rust's bool, so no
representation has to be guessed. (That is the same read `is_none`/`
unwrap_or` already rely on.)

Gated on `contains_call` in either operand: every other leaf already
hoists, so **no condition that lowers today changes shape** — the gate
is what makes this a pure addition.

### Measurements

- Gate: **80/94 match, 0 FAIL, 14 SKIP** — t101/t102/t103 all pass both
  the shIR deserializer and the executed-stdout oracle.
- dogfood `cab07993a3a1fbdc` (after §1+§2): **12 PASS / 223, 10 timeout**.
- dogfood `ab517695ec9ec7e4` (after §3): **14 PASS / 221, 2 timeout** —
  **`ast.rs` and `ast_annotations.rs` newly lower, zero losses** against
  the previous run (the 12 passes still pass).
- Histogram: `condition expression` **53 → 0**;
  `method \`X\` on option receiver` **2 → 55** (the same files, one wall
  deeper); `method \`X\` on receiver` **87 → 30** since v0.47's static
  pull; `expression kind \`X\`as\`X\`` **3 → 23**;
  `call to unknown function` **18 → 12**.
- No debug scaffolding (0 matches for the tp/no-fix markers).

### Next wall — all 55 files, one line

`shir.rs:67517`:

```rust
expr_has_await(&it) || expr_has_await(&el) || cd.as_ref().is_some_and(expr_has_await);
```

The `||` chain now lowers (§3); what refuses is the method itself:
`method \`is_some_and\` on option receiver`. The dispatch already has
`is_none | is_some | is_ok | is_err` beside it, and `unwrap_or_else`
already documents the shape needed here — a LAZY argument, "inlining it
needs the branch-in-value shape". `is_some_and` is exactly that: `f`
runs only when `Some`, so it must sit behind the same guard the
short-circuit restructure emits (`t = false; if (recv != "") { t =
f(recv) }`), hoisted through `cx.hoist` like `is_none`'s temp already
is, with the argument a registered fn name (`fn_item_value`) or an
inline closure. That is the next cycle.


## v0.49 additions — `is_some_and`, and `if` / block in VALUE position

Three more steps down the same callee: `shir.rs`'s `expr_to_estree`
walked **67517 → 67610 → 67484 → 67494**, each wall one line wide.

### 1. `o.is_some_and(f)` — the lazy argument, as statements

`unwrap_or_else` already documents the shape this needs — a lazy
argument, "inlining it needs the branch-in-value shape" — and this arm
IS that shape: seed the result with `false`, guard the CALL behind the
receiver's non-empty test (`$r != ""`), and drain the branch's own
hoists INTO the branch. Both argument forms lower: an inline closure
(the `map` param rules, verbatim) and a bare **fn item**
(`cd.as_ref().is_some_and(expr_has_await)` — the line all 55
`render_ext_estree` files were queued behind), bound through a fresh
payload-typed temp so the call's payload wrapping sees the right type.
`infer_ty` gains `is_some_and` → `Ty::Bool` beside `is_none|is_some`.

Exactness: None → false and `f` never runs; Some(v) → `f(v)`. Under
None≡"" a `Some("")` is indistinguishable from None — the option
layer's standing caveat, the same one `is_none`/`map`/`unwrap_or`
already accept.

Probe **t104_is_some_and** covers both argument forms plus the laziness
itself (`calls` must stay 0 on None). It failed twice before passing,
and both failures were the PROBE, which is worth recording:

- `s.len() > 3` in the helper refused `method \`len\` on string
  receiver` — deliberately: `str::len()` counts BYTES and JS
  `.length` counts UTF-16 units (REFUSE > GUESS). The predicate is not
  what the probe tests, so it became `s == "abcd"`.
- rustc rejected `cd.as_ref().is_some_and(is_abcd)` — `as_ref()` on an
  `Option<String>` yields `Option<&String>`, not `Option<&str>`
  (E0631). Switched to `as_deref()`, which the frontend lowers as the
  same identity.

The lowered output was correct on the run where the gate said DIFF —
the empty side of that diff was **rustc** failing to compile, not the
JS.

### 2. `if` in value position

`value_expr` had no `Expr::If` arm: only the `let x = if …` and
`x = if …` forms were wired to `if_value_node`, so a bare `if` inside
an expression refused `expression kind \`if\`` (shir.rs:67610,
`if has_await { await_expr(iife) } else { iife }`). The arm builds the
SAME node the let form emits — an If STATEMENT whose branches bind a
fresh temp — pushed through `cx.hoist` (value_expr has no `out`), and
the value reads the temp back. `false` for `in_fn` mirrors
`lower_local` and line 2108 (fn bodies are lowered with `in_fn =
false`), so a `return` inside these branches refuses exactly as it
does in the let form.

While wiring it: `push_branch` (inside `if_value_node`) did NOT do the
hoist splice `lower_block` does, so a value-hoist generated while
lowering a branch statement sat in `cx.hoist` until something OUTSIDE
the branch drained it — running when Rust evaluates the other arm. It
now splices per statement, the same four lines `lower_block` uses. The
`let`-if path had this latent hole too; it is closed for both.

### 3. A block in value position

The match arms that made it past §2 refused `expression kind \`block\``
(shir.rs:67484 — `IrExpr::Lambda { .. } => { let mut stmts = …;
stmts.extend(..); arrow_body_async(..) }`, which is how most of
`expr_to_estree`'s arms are written). The arm runs the block's
statements IN ORDER where the value is needed (cx.hoist is spliced
before the enclosing statement), then reads the tail's value.

Ordering is the whole game, so it is spelled out: adopt pending hoists
first (siblings already evaluated), append the block's statements
after them, splice each statement's own hoists before it, and only then
lower the tail — with `cx.hoist` empty again so nothing can jump the
queue.

### Measurements

- Gate: **81/95 match, 0 FAIL, 14 SKIP** (t104 both stages).
- dogfood `151cdb3d93beca21` (`TMO=300`, PAR=8): **11 in-run PASS,
  13 TIMEOUT** — and every one of the 13 was re-run individually:
  **3 pass (1–17 s), 10 refuse (2–88 s)**, so the true count is **14
  PASS / 221 refused — no regression against dog52's 14**. The timeout
  bucket grew 2 → 13 because files now lower DEEPER before their
  verdict (2–88 s each instead of refusing in <1 s) and 8-way
  contention pushes them over 300 s; it is contention, not verdicts.
- Histogram: `method \`X\` on option receiver` **55 → 0** (cleared);
  `method \`X\` on array receiver` **9 → 61** — the same files, one
  wall deeper; `on receiver` 30 → 29; `\`X\`as\`X\`` 23;
  `call to unknown function` 12.

### Next wall — `extend`, 351 sites in 48 files

Every former-`is_some_and` file now stops at the same line again,
`shir.rs:67494`: `stmts.extend(body.iter().cloned());` —
`method \`extend\` on array receiver`, the class that is now the #1
first blocker at 61 files. The census over `sh2perl/src`:

- `.extend(x)` — a plain array, 80+ sites
- `.extend(x.iter().map(f))` / `.extend(x.iter())` / `.extend(x.iter()
  .cloned())` — iterator chains, 60+34+… sites
- `.extend(vec![…])` / `.extend(Some(x))` — a constructed source

Shape first, exactness after: appending N elements is a statement
(`for i in 0..arrayLen(src) { setArrayAppend(recv, arrayIndex(src, i)) }`
— every node already exists), but `.cloned()` raises the question the
`map(F)` chain does not: Rust CLONES each element so the two vecs do
not alias, while the store would share it, which is observable if an
element is ever mutated. Scalars are exact; payload-carrying elements
are the judgement call — and that is what the next cycle has to settle
before the arm is written.


## v0.50 additions — `extend`, and the array store it forced open

The `extend` class was the #1 first blocker (61 files), but writing its
arm turned out to be the *smallest* part: every element-shaped bug in
this frontend was really one question — **when is a store value a NATIVE
ARRAY?** — and the answer was enforced in three places that all said
"stringify". They are fixed together here, because `extend` on payloads
is unimplementable while they are wrong.

### 0. The measurement that stopped the obvious implementation

The planned append was `for i in 0..arrayLen(src) { setArrayAppend(recv,
arrayIndex(src, i)) }` — "every node already exists" (v0.49's note). So
it was measured first:

```rust
let mut v: Vec<E> = Vec::new();
v.push(E::A(1, 2)); v.push(E::B);
println!("len {}", v.len());        // rustc: len 2
``` 

lowered printed **`len 4`**. Both append builtins flatten a native-array
element — `setArrayAppend` splices it (the bash `arr+=(…)` field-split
convention: `if (Array.isArray(e)) arr.push(...e)`), `assign(…, "+=")`
String()s every element first (`"E::A,1,2"`) — so a payload `[tag, f0,
f1]` lands as its THREE fields. The append had to be `setVar` + a
`Splice`, the one store whose array branch keeps `typeof x === "object"`
elements raw:

```js
sh2.setVar("v", [...sh2.arrayItems("v"), ["E::A","1","2"]])
```

`IrExpr::Splice` is first-class (89 sites across every backend, pass and
transform; the ESTree renderer emits `SpreadElement`), so the shape
needed no core change. Exactness: nothing this frontend lowers mutates a
stored element in place — the only writes are this append and
`setArray`, which REPLACES the array — so sharing a payload array is the
move Rust performs, never an observable alias.

### 1. `Vec::new()` was storing into the SCALAR store

Even with the right append, `len` still read 4: the *first* statement was
wrong. `let mut v: Vec<i32> = Vec::new();` lowered to
`Assign { v, Array [] }`, and the core renders a plain Assign of an Array
rhs as **`sh2.vars.v = String([])`** — `arrays` never written. Every
`arrayLen`/`arrayIndex` then fell back to the scalar view
(`String([['E::A','1','2']]).length` = 4; `v[0]` = `""`).

`set_array_stmt`'s own doc already says the rule ("a plain Assign would
stringify") — the literal and payload-ctor arms followed it, `Vec::new()`
and `Default::default()` never did. Both now route through `setArray`,
and the generic `let x = expr` fallthrough adopts ANY array-typed value
the same way.

### 2. `infer_ty` now proves the ELEMENT type

Raw-vs-stringified is a *type* decision, and `Vec::new()` proves nothing
about `E` — so `match &v[0]` could not tell a payload from a scalar and
took the String()ing path. Two proofs were missing:

- `infer_ty` had no `Expr::Index` arm: `v[i]` typed as `Unknown`.
- the `let …: Vec<E>` ANNOTATION was erased before it could refine the
  initializer (`refine_arr_ann`).

Rust has already checked both, so these are proofs, not guesses. A
non-array base still types `Unknown`, so every existing refusal is
unchanged.

### 3. The raw element read

With the proof in hand the read splits: a scalar keeps `arrayIndex`
(bash `${a[i]}` — the store already String()s scalars on write, so it is
byte-equal), an array-backed element reads
**`arrayItems(name).at(key)`** — `.at(i)` returns the element uncoerced
and is byte-equal for i ≥ 0 (the A1 key is canonical 0-based); out of
range is Rust's `panic!`, which is not representable here either way.

A `?? ""` guard was tried first and is NOT expressible: `DefinedOr` is a
Perl-backend-only IR expression and the ESTree renderer's catch-all
panics on it (`Perl-only IR expression reached the ESTree renderer`).

### 4. One holder rule for the whole collect chain

The chain loop read/wrote its element holder three times (the element
assign, the Map/Filter param binding, the Map result), each with its own
assumption. They are now `holder_read` / `holder_store`: array-backed ⇒
`arrayItems` / `setArray` (ADOPT — a plain Assign would stringify again),
scalar ⇒ `getVar` / `Assign`. The loop's final append is the same read,
and `Step::Cloned`/`Copied` join the chain vocabulary as identity — which
is exact under the invariant above (`body.iter().cloned()`, the line
`shir.rs:67494` has always stopped at).

### 5. `extend` itself

Statement position, after the push/push_str arm:

- receiver: a plain variable holding a PROVEN array;
- source: a chain (`walk_iter_chain`) materializes through the existing
  collect machinery into a temp, then splices; anything else must be a
  PROVEN array, whose `value_expr` read is `arrayItems` — the native
  array the Splice spreads; otherwise refuse loudly;
- one statement: `setVar(recv, [...arrayItems(recv), ...src])`.

All four corpus source forms are covered: plain path (65 sites),
iterator chain (`.iter()`/`.cloned()`/`.map()`, 100+), `vec![…]`
literal, and a call returning a Vec (112 sites).

### Measurements

- Gate: **82/96 match, 0 FAIL, 14 SKIP** — the previous 81/95 unchanged,
  plus **t105_extend_payload** covering all of it (store, append, raw
  read, and extend over path/literal/chain/call).
- dogfood `4bcfcc45ea28f3db` (**208** files — the fleet rewrites
  `sh2perl/src` continuously, 27 fewer than last cycle), `TMO=300`,
  PAR=8: **7 in-run PASS, 156 refused, 45 TIMEOUT**. All 45 were then
  re-run individually: **6 PASS, 37 refuse, 2 still timed out** — and a
  later uncontended recheck of those two finished in **0.00 s**
  (`render_ext_estree/handlers/mod.rs` PASS, `render_ext_expr/handlers/
  mod.rs` refuse), i.e. they were blocked on a lock, not slow.
  **True count: 14 PASS / 208 (6.7%), 194 refused, 0 unresolved** — the
  same absolute 14 as dog53, on a 27-file-smaller tree (5.96% → 6.7%).
- The 14: `ast.rs`, `ast_annotations.rs`, `debug.rs`, `lib.rs`,
  `parser/{errors,mod,test_integration}.rs`,
  `pipeline_native/capabilities/mod.rs`, `render_ext/handlers/mod.rs`,
  `render_ext_estree/handlers/mod.rs`,
  `render_ext_expr/handlers/cgo_call.rs`,
  `shir_passes/pattern/contains.rs`, `transforms/sub.rs`,
  `variable_analysis.rs`.
- Histogram — **the `extend` wall is gone**: `method \`X\` on array
  receiver` **61 → 7**, and no `extend` line appears anywhere (it is no
  longer any file's FIRST blocker). The 61 files moved one wall deeper,
  which is why several later classes rose: `call to unknown function
  \`X\`` 12 → **28** (now the #1 class), `\`X\` on a compound subject in
  value/condition position` 6 → **17**, `method \`X\` on receiver` 29 →
  24, ``\`X\`as\`X``` 23 → 13, `\`X\` borrow` 15 → 13, `match guard` 8 → 6.

### Next wall — `call to unknown function`, 28 files

The frontier is now a LINKING question rather than a lowering one:
`call to unknown function \`X\`` is the #1 first blocker, and the
files behind it are the ones `extend` used to stop. `link_crate` already
resolves calls on demand across the entry file's `mod` tree, so the
interesting cases are the ones it still cannot reach — a callee in a
file that does not lower cleanly as a WHOLE (whole-file gating on
`lowers_clean`), or a path the resolver does not yet walk. Second:
`\`X\` on a compound subject in value/condition position` (17), the test
grammar's `$var`-only rule.


## v0.51 — the scoreboard could not see its own blockers, and four walls behind it

### 0. The measurement was misattributing first blockers

Both gates read the FIRST `unsupported Rust:` line as the file's
verdict. It was not: `panic_message()` — the isolated probe every
`panic!`/`unreachable!` body runs under — ended with an unconditional
`VERIFY_SILENCE.store(false)`, and it runs INSIDE the linked-item verify
loop (shir.rs alone has 17 `unreachable!` + 20 `panic!` sites). The first
such probe switched the verify's silence OFF, permanently, so every
later probe refusal printed — a LINKED CALLEE's message, in another
file's line numbering, ahead of the entry's own verdict.

Two whole classes were artifacts of that:

- ``expression kind `cast (`as`)` `` — **20 files, 17 of them at
  shir.rs:15719**, the `const INT_DOMAIN: (i128, i128) = (i64::MIN as
  i128, …)` of a LINKED shir.rs. Not one of those 17 files had anything
  to do with a cast. True count after the fix: **2**, each at the file's
  own line (`list_profile/bounds.rs:35`).
- `` `matches!` on a compound subject`` — 17 → **6**: 11 of the 17 were
  shir.rs:51800, the same pollution.

Fixed by save/restore (`swap(true)` … `store(prev)`). While there: every
`drop <qname>` line in the link trace now carries its REASON
(`LAST_REFUSE` stashes the message that silence was swallowing) — 319
probes used to print 319 identical drops, so the wall behind a cascade
had to be found by hand-reproducing each callee. It now reads
`drop shir__expr_to_estree: method \`map_or\` on option receiver`, and a
file's refusal chain is one grep.

### 1. One linked const could still kill a run

Attribution fixed, the const/static pre-pass still ran BEFORE verify,
unsilenced and unisolated: `value_expr` on a linked const's initializer
panicked straight out of `main_inner`, so `INT_DOMAIN`'s cast ended 17
entry files. The linked-fn policy (isolate → drop the item → the USE
refuses at its own site) had never been applied to consts/statics.

`isolate_refuse` now wraps both initializer arms, and a refusal drops
everything that would have made the item readable: the `globals` entry,
`ints`, `const_arrays`, and — for a `static` — its `statics` TYPE
too (a type without a value would make a later `get_var` read `""` and
be believed).

The read side needed the twin guard: a bare path falls through to the
store for ANY name (`getVar`, `${name}` in a condition, an arith Var), so
a dropped item would answer `""` for a value the program never
assigned. `cx.dropped_items` is checked at all four read sites
(`refuse_dropped`) and the refusal names the item. Pinned by
`t106_const_drop.rs` (unused → the file still lowers and runs) and
`t107_const_drop_refuse.rs` (used → refuses).

### 2. The linker could not see inside `vec![…]`

`crate::shir::expr_to_estree_pub(&node.value)` is written INSIDE a
`vec![…]` in every `render_ext_estree/handlers/*.rs`, and syn's visitor
stops at `TokenStream` — LinkWalk never saw the site, the callee was
never extracted, `linked_only` had 0 hits, and 10 files refused
`call to unknown function` at the only call they make.

`visit_expr_macro_mut` / `visit_stmt_macro_mut` now parse the macro's
tokens as a comma-separated expression list and walk a COPY. What that
buys is EXTRACTION — the registration the real site matches through
`linked_only`'s unique-suffix rule, since lowering parses the original
tokens itself and never sees this copy. Anything that does not parse as
an expression is skipped. Measured on
`render_ext_estree/handlers/clone_deep.rs`: **10 extracted items → 460**,
and the callee chain finally reaches verify instead of not existing.

### 3. `matches!` — three walls stacked on one line

shir.rs:51800, `if matches!(name.as_str(), "local" | "declare" | …)`,
was three refusals in sequence:

1. **compound subject** — the subject now HOISTS
   (`hoist_cond_calls_ctx(…, bool_ctx=false, calls_ok=false)`): evaluated
   once into a temp, the test reads `$tmp`, nothing re-evaluated — the
   exactness the refusal protected. `calls_ok=false` because this helper
   cannot see an enclosing `&&`/`||`: a bare CALL subject still refuses
   exactly as before (REFUSE > GUESS untouched).
2. **`String::as_str()`** — the `&str` view, erased by the same rule as
   `&x` and `as_ref()`: a shared borrow cannot mutate through the
   original, and the borrow cannot outlive the expression, so no stale
   copy is observable.
3. **string-literal patterns** — `arm_cond` now emits `$tmp = "lit"`
   (rustc only accepts a `"…"` pattern against a string subject, so it is
   byte equality), refusing text that could not survive the test
   grammar's UNESCAPED double quotes (`"`, `\`, `$`, backtick). An INT
   literal pattern still refuses: `-eq` needs a proven Int subject this
   helper cannot check.

Plus the typing that made (1) reachable for a local:
**`String::from(x)` → `Ty::Str` in `infer_ty`**. The `let …: String`
annotation never covered it — only the INITIALIZER's type is
registered, so `let w: String = String::from(s); w.contains(..)`
now lowers, while the same call on a `&String` parameter worked.

### 4. `.is_empty()` on a proven array, in VALUE position

The condition path already proved it (`arrayLen` IS the element count);
value position refused. The count now hoists into a temp — required, not
decorative: the test grammar reads `$var` and `${#v[@]}` is not one —
and `test_call` answers as the native bool Rust's `{}` prints. This was
`shir__expr_to_estree`'s drop reason, i.e. the wall in front of those 10
handler files.

### Measurements

- **Gate: 84/99 match, 0 FAIL, 15 SKIP** (v0.50: 82/96) — three new
  pins: t106/t107 (isolation + read guard) and t108 (all four lowerings
  of §3–4, both the condition and the value path, byte-matched against
  rustc).
- dogfood on the SAME tree (src `4bcfcc45ea28f3db`, 208 files), release
  FE, `TMO=300`, PAR=8: **14 PASS / 208**, and the pass SET is
  byte-identical to the previous cycle's — no regression. The count does
  not move by design: every cleared wall exposes the next one. **8 files
  changed first blocker, and all 8 came out of the two cleared classes.**
- Classes: `matches! on a compound subject` **6 → 0**,
  `matches! pattern` **2 → 0**, `cast` **20 → 2** (attribution; the
  remaining 2 are genuine). The walls behind them rose: `method X on
  array receiver` 8 → 10 (`first`, `get`, `keys`), `match guard` 6 → 7,
  `` `X` argument form: unexpected token`` 2 → 6, `no method X on struct
  X` 4 → 5.
- Unchanged and honest: `call to unknown function` **50**,
  `method X on receiver` 32, `X borrow` 15.

### Next wall

- `` `X` argument form: unexpected token`` — 4 of the 6 are one line of
  source each: `matches!(args.first(), Some(IrExpr::Str(s, _)) if s ==
  "rm")`. The parser stops at the GUARD's `if`. Clearing them needs the
  guard (`pat_cond -a guard_cond`, refused when the guard can call) AND
  the payload pattern with its binding TOGETHER — neither alone changes
  the file's verdict.
- `shir__expr_to_estree` now stops at `method map_or on option receiver`;
  behind it sit the 10 render_ext_estree handler files.
- The 18 `super::all_nodes::X` files are NOT a linking gap:
  `ExprRenderCtx_child` drops on `f.render_child(e)` — a `&mut dyn
  ChildExprRenderer` with THREE impls (sh/java/python), so the receiver's
  type is genuinely not statically known. That is the adequacy verdict
  doing its job: refuse, don't guess.


## v0.52 — one line, three walls: the guard, the payload pattern, `.first()`

The whole wall in front of the `pipeline_native/capabilities/*` files
is ONE line each — v0.51's "Next wall" already said so:

```rust
matches!(args.first(), Some(IrExpr::Str(s, _)) if s == "rm")
```

and that clearing it needs the guard AND the payload pattern with its
binding TOGETHER, because neither alone changes the file's verdict.
`.first()` turned out to be the third wall. All three landed; the pin
is `t109`, six branches byte-matched against rustc (hit and miss,
payload and scalar element, present and empty array, condition and
value position).

### 1. The guard's `if`

`Pat::parse_multi_with_leading_vert` continues only on `|`, so it
stopped before the guard, `syn::parse2` died as
`` `matches!` argument form: unexpected token ``, and the parser never
reached the pattern at all. `MatchesArgs` now peeks `Token![if]` and
takes the guard expression.

Parsing it was the small half. Rust runs a guard ONLY when the pattern
matched, so a guard with a side effect must not run for a subject the
pattern rejected — the lowering seeds `false`, assigns the bindings and
evaluates the guard in ONE `If`, and the condition reads the seeded
temp. Those statements ride `cx.hoist` (spliced before the statement
being lowered): the branch-in-value shape `is_some_and` / `unwrap_or`
already emit, so this reuses it rather than inventing a second one.

### 2. The payload pattern with its binding

`Some(IrExpr::Str(s, _))` is a pattern OVER the payload, not a binding
of it. Under `Some(v) ≡ v` the store holds `v` directly, so the adopted
copy answers the inner pattern's own tests unchanged — tag at slot 0,
`fields` after — and the presence test above is the option layer over
that very same value (it folds away whenever the tag test already names
a variant: a `None` subject adopts `[]`, whose tag reads `''` and fails
both). One `Option` level only: a second `Some(..)` layer still refuses
(`t110`), because the store carries one option level.

### 3. `.first()` on a PROVEN array

`Option<&T>` under `None ≡ ""`.

- A SCALAR element is `arrayIndex(name, 0)`, whose out-of-range `''`
  IS `None`.
- An ARRAY-backed element cannot use it: `arrayIndex` String()s a
  payload to `tag,rm`, and `.at(0)` answers `undefined` out of range.
  The slots instead adopt into a temp seeded EMPTY behind the range
  test, so the fallback is the same value either side of the test.
- An UNPROVEN element type refuses — guessing scalar-vs-payload writes
  `tag,rm` where the tag belongs.

### 4. What the pin flushed out: the array store was splicing

Once the guard actually read the payload, two store bugs surfaced. Both
were silent wrong answers, both measured against rustc:

**(a) an array-LITERAL element was spliced.** `setArray`'s field-split
does `if (Array.isArray(e)) out.push(...e)` (the bash `a=("$x" "$y")`
convention), so a payload element `[tag, f0]` lands as TWO entries:

```
let v = [E::A(1), E::B];  v.len()
rustc: 2     lowered: 3   ([].concat(["E::A","1"], "E::B"))
```

which is why t109's guard read slot 1 of a FLAT array and never saw
`"rm"`. `wrap_array_elem` wraps any literal element carrying a native
array (value node is an Array, or its proven type is `Arr` / `Enum` /
`Tuple`) in a one-slot array; the core's `[].concat` fold lands on the
same value — `[].concat([[p1]],[[p2]])` is `[[p1],[p2]]`, and a scalar
wraps back to itself, so the rule needs no scalar/array split. NEVER at
an ADOPT site: `setArray(t, [x])` there deliberately splices `x` so `t`
becomes a copy of the value.

**(b) the SLICE was flattened at the call boundary.** `fnValue` does
`flat.push(...a.map(fnArg))`, so a nested JS array splits into its items
and `fnArg` String()s each one:

```
fn not_rm(args: &[Ir]) … ;  not_rm(&a)
arrived as ["Ir::Str,rm,1", "Ir::Num,2"]
```

`[...args].at(0)` then spread a STRING into single characters and the
tag test answered on `"I"` — **t109 printed `true` where rustc printed
`false`**. So the whole slice crosses wrapped exactly like a single
payload: `{ v: <array> }` is a non-array OBJECT, which `fnArg` passes
untouched, and the callee's array-param binding reads `.v` back
(`setArray(xs, [FieldRead($1,"v")])` → `[].concat(xs.v)`, a native
copy — so `xs.len()` / `xs[i]` / `.first()` keep working on a real local
array). A SCALAR-element slice is untouched: its elements survive
`fnArg` as-is and `listVar("@")` still rebuilds it.

Both ends decide from the DECLARED PARAM TYPE (`cx.fn_params`), not from
the argument's own inference — rustc's arg-type == param-type guarantee
keeps the two equal, and an argument's inference is Unknown exactly for
`let empty: [Ir; 0] = []` / `Vec::new()`, which is where guessing left
one side wrapped and the other not.

### 5. A payload slice in a MULTI-parameter signature refuses

`t111`, and the class is already **8 files** in the tree. The flatten is
total — nothing records where one argument ended and the next began —
so a signature the callee cannot re-split would hand it comma-joined
strings where payloads belong. REFUSE > GUESS, and the pin asserts the
emit FAILS.

### Measurements

- **Gate: 85/102 match, 0 FAIL, 17 SKIP** (v0.51: 84/99) — two new
  pins: `t109` (positive, six branches) and `t111` (refusal). Re-run
  after the last edit: green.
- dogfood, **release** FE, `TMO=300`, `PAR=8`, src `c168fea45e1b8f0b`
  (235 files): **13 PASS / 235 (5.5%)**, 222 refused, **0 TIMEOUT and
  0 unparsed** — every file produced a real diagnostic.
- **A broken file in the TREE masquerades as a frontend class.** Two
  earlier runs this cycle measured a tree whose `src/ir.rs` was mid-edit
  by a fleet worker: `rustfmt` failed those exact snapshot bytes with
  `` unexpected closing delimiter: `}` `` at ir.rs:1942, so the FE
  printed `parse error … cannot parse string into token stream` — the
  whole `19 (no diagnostic — build/crash)` bucket. Consequence,
  measured: `match pattern` read **43**, almost all of it `let PAT else`
  sites whose enum was never registered. With `ir.rs` parseable the
  class fell to **4**, and `pipeline_native/capabilities/rm.rs` moved
  from `match pattern (line 14)` to `call to unknown function
  crate::ir::exec_word_args (line 23)` — the wall behind the wall.
  Read the bucket before believing the histogram.
- A **debug**-FE control run of a different tree (src `cb0cd68ce2dc19d2`)
  scored 8/235 with **69 timeouts** at the same 300 s budget: the pass
  count is a floor, and `FE=` must name `target/release/rust-frontend`.
- Frontier (first blockers): `call to unknown function` **57**,
  `method \`X\` on receiver` **36**, `` `X` borrow `` **18**,
  `method \`X\` on array receiver` **10**, `payload-element slice
  parameter in a multi-parameter signature` **8**, `assignment target`
  8, `match guard` 7, `for-loop iterator` 7, `match pattern` 4.

### Next wall

- **The multi-param slice (8 files) — and it may be the single-param
  rebuild with a different slot.** The refusal's premise is the
  UNWRAPPED argument, but the caller already wraps here: `wrap` reads
  `cx.fn_params[name][i]`, so position `i+1` holds ONE object and the
  callee's index is statically known. `setArray(xs,
  [FieldRead(getVar(i+1), "v")])` would then be exact. Test it — if it
  holds, `t111` flips from a refusal pin to a positive one, which is the
  only honest way to drop a refusal.
- `call to unknown function` **57** is the unchanged wall behind the
  `render_ext_expr/handlers/*` and `transforms/*` files.
- `match guard` 7 and `match pattern` 4 are now the small residue of
  what t109 cleared for `matches!`: the slice-pattern arm
  (`matches!(else_.as_slice(), [IrStmt::If { .. }] if …)`) still refuses,
  so the pattern class is no longer the headline it was.


## v0.53 — the multi-param payload slice: the refusal was over-conservative

v0.52's "Next wall" hypothesised that the 8-file class could rebuild;
it can, and the refusal is gone. The class read:

```rust
fn two(flag: i32, args: &[Ir]) …   // payload-element slice, SPLIT signature
```

The refusal's premise was that `fnValue` flattens the array before the
parameters are split, so nothing records where one argument ended and
the next began — true of an UNWRAPPED argument. But the caller's `wrap`
reads the very same declared-type table this loop reads
(`cx.fn_params`), so for a payload-element slice it emits
`{ v: <array> }` — an OBJECT `fnArg` passes untouched and the flatten
never touches it. Position `i+1` therefore holds ONE value and the
callee's slot is statically known:

```rust
setArray(xs, [FieldRead(getVar(i+1), "v")])   // i = 1 → $2
```

which is exactly the single-parameter rebuild with a different index.
`setArray` IS this parameter's binding — no plain `xs = $i+1` may
precede it (the core routes a FieldRead over that read through the
store's String() path and freezes the payload as `"tag,item"`), the
same reason the single-parameter case emits only that one statement. A
SCALAR-element slice is never wrapped, so it keeps its ordinary
positional binding: the branch keys on `enum_carries_payload` alone.

### The probe that separated the two classes

The first draft of the pin used `flag + xs.len() as i32` and refused —
but not on this class. Four probes isolated it:

| probe | result |
|---|---|
| `println!("{}: {}", label, xs.len())` (2-param, slice 2nd) | **emits** |
| `let n = v.len(); … n + 1` | emits |
| `flag + xs.len()` / `flag + 1 as i32` / `xs.len() as i32 + flag` | `expression in arithmetic` |
| `let n = v.len() as i32` | `expression kind \`cast (as)\`` |

So **a call or a cast inside an arithmetic spine is a separate, older
class** (both already on the histogram) and had nothing to do with the
slice. The pin was rewritten around constructs that do lower — the
test exists to prove the slice rebuild, not to smuggle in a second gap.

### v0.57 — `chars()`/`lines()` for-loop sources, and the module-scoped loop counter

The class v0.56 named as the next frontend-only win, lowered this
cycle. In FOR position a string source now hoists its receiver ONCE
into a native array behind a runtime call, then rides the ordinary
array index-loop — the temp registers as a proven `[Str]`, so the loop
binding types as a string and every read is `arrayIndex`:

```rust
for c in s.chars()  ->  setArray(__sh2strN, [sh2.strChars(s)])   // then the usual index while
for l in t.lines()   ->  setArray(__sh2strN, [sh2.strLines(t)])
```

The receiver must be a **proven string** — the method name alone does
not type it (refusal pin t115: an int receiver fails the emit, never
guesses). No core change was needed: v0.56 measured that the ESTree
renderer passes any callee through as `sh2.<name>(...)` and that
`builtins.json` is only the spawn-allowlist, so the two methods were
added to the harness runtime directly, each implementing Rust's own
rule against rustc's oracle:

- `strChars(s)` — Unicode scalar values: `[…s]`, so `😀` is ONE element
  where `split("")` would yield two UTF-16 surrogate halves; `""` → 0.
- `strLines(s)` — split on `\n`, strip `\r` only as part of a `\r\n`
  terminator, a final newline yields NO trailing empty line, and an
  unterminated final `\r` is CONTENT. Probe: `"a\r\n\nb\r"` →
  `["a", "", "b\r"]` — exactly what rustc prints (verified: an empty
  input iterates zero times, `"\n"` prints one empty line).

Both return a native array adopted through `setArray`'s
`Array.isArray` splice, so no line ever passes through `expandWord` —
a line containing `$(` stays literal text.

**The bug the pin flushed out (general, not chars/lines):** the loop
counter temp is declared at MODULE top (`let __sh2iN = 0, …`), so a
function called TWICE re-entered with the counter where the previous
call left it — t114's first `show_lines` ended at 3 and the next two
calls ran ZERO iterations (all printed nothing; the diff vs rustc was
exactly those lines). The index init was gated on `iter_start > 0`,
i.e. only the skip-window case initialized it. It is now
UNCONDITIONAL before the While — still before the loop (the t83 rule:
it cannot reset mid-iteration) but now on every entry to the block.
This fixes any array for-loop in a re-entered function, which is every
corpus file that loops in a helper called more than once.

Pin detail: an empty `println!()` refuses at syn (`macro arguments:
expected string literal`) — the pin prints `println!("{}", "")`
instead; that is a pre-existing macro-grammar limit, not this change.

Pins: `t114_chars_lines.rs` (positive — code points `é`/`😀`, the
CRLF/blank/lone-`\r` mix, both empty strings, an owned `String`
receiver and a `&str` param; byte-matched against rustc) and
`t115_str_receiver_refuse.rs` (refusal — non-string receiver).

- **Gate: 87/106 match, 1 FAIL, 18 SKIP** (v0.55: 86/104, 1 FAIL,
  17 SKIP — +1 oracle match = t114, +1 pin = t115; t84 is now a match).
- **Histogram: `for-loop iterator (ranges and Vec/array iteration
  only)` 7 → 3** — the four string-source files advanced to their next
  walls (`call to unknown function`, `method … on receiver`), the
  documented frontier property.
- **Dogfood: 13/237 (5.5%)**, refused 220, **TIMEOUT 4**, src
  `4fda523ef96d501d`, `PAR=6 TMO=600` (v0.55: 15/236 on a different
  tree hash — the corpus is rewritten between runs, so the two
  headline counts are not byte-comparable; the class rows below are
  the comparable result). The measurement lesson is recorded under
  "Dogfood-run note" — a PAR=8/TMO=300 run on the same bytes scored
  7/237 with 47 TIMEOUTs, all artifact.

### Dogfood-run note (2026-11-02, method)

A PAR=8/TMO=300 run on this box returned 7/237 with **47 TIMEOUTs** —
not a regression, a measurement artifact, diagnosed live:

- every timed-out file is among the LARGEST (shir.rs, ir.rs,
  estree.rs, all `*_backend.rs`, all `mod.rs`), and standalone runs of
  the same bytes on the same snapshot path take **225 s (wasi_api.rs)
  and 289 s (shir.rs)** SOLO — the entry's own full-crate link sweep
  parses all 237 files (~24 s of parse alone) before its link work;
- the box was running at load ~11/16 (fleet workers, codex sandboxes,
  a concurrent `cargo build --lib`), and PAR=8 concurrent sweeps push
  each past the 300 s `timeout` — which then KILLS the run before its
  content-keyed clean-verdict `cache_put`, so every later entry re-pays
  the same 250 s (the cascade that made 47 files time out);
- the process state proved it: children at 107 % CPU in `do_wait` /
  `R` — computing, never deadlocked; the FE spawns one
  `RUST_FRONTEND_NO_EXPAND=1` child per uncached module
  (`lowers_clean`), and the cache directory is versioned by the
  **binary mtime**, so every rebuild of the FE also goes cold.

`wasi_api.rs` and `shir.rs` verdicts were then warmed to completion
once (225 s / 289 s, both cached), and the scoreboard re-run at
**PAR=6/TMO=600** — which came back **13/237 (5.5%), 220 refused, 4
TIMEOUT** with the histogram above: `for-loop iterator` down to 3
(the non-string sources), and the new `` `X` receiver (a proven
string only)`` guard visible at 1.

### Gate

- **t111 flipped from a refusal pin to a positive pin**: renamed to
  `t111_multi_param_slice.rs`, four branches byte-matched against
  rustc — slice 2nd (`count: 2`), slice 1st, an EMPTY `[Ir; 0]` (the
  Unknown-inference case where one-sided wrapping would show), and a
  payload tag read off the rebuilt array. Emit ✓, ingress ✓, stdout
  match ✓.
- **85/102 match, 1 FAIL, 16 SKIP** (v0.52: 85/102, 0 FAIL, 17 SKIP) —
  the SKIP→OK move is t111; t84 is now a match, below.
- dogfood, release FE (rebuilt 12:47 — the earlier run had picked up a
  **stale** `target/release` binary dated Oct 31 and was discarded),
  `TMO=300 PAR=8`, src `aef773af02924f74` (235 files):
  **12/235 (5.1%)**, 214 refused, 9 TIMEOUT. **The
  `payload-element slice parameter in a multi-parameter signature`
  class is GONE from the histogram** (was 8) — those files now stop at
  their next blocker (`nested item declarations` 7 appeared). The 13→12
  headline is NOT comparable: the corpus hash changed between the two
  runs, and 9 files timed out where 0 did before.

### t84 — for-loop tuple destructuring (MATCH vs rustc)

`t84_tuple_destructure.rs` pins the literal-array `for (n, l)`, the
wildcard-field `for (_, v) in env.iter_mut()` with `|=` over `*v`,
the `.iter()` spelling, and a tuple let-destructure; all match rustc.
`t141_tuple_destructure_fn_subject.rs` pins the tuple destructure
of a proven variable subject
(`let p = f(); let (a, b) = p;`), which prints `1 2`.

### v0.54 — cross-file linking: the origin file tag, and bare `mod::fn`

The documented "spliced roots carry no file tag" limitation was being
read as an unsupportable `super::`, but it is a WRONG PATH, not a
missing one: every root returned by `expand_crate` was walked with
`origin = entry_path` regardless of the file it was spliced from, so
`prefix_base("super", …)` computed `super` against the ENTRY's
directory instead of the defining file's. Roots now carry their own
origin through `link_crate`.

Second gap, in `resolve()`'s `_` branch: a bare `mod::fn` /
`mod::sub::fn` call was never resolved at all — the branch handles
local items and `use` imports (and the prefix arm handles `crate::` /
`super::`), but a CHILD MODULE path fell straight through to "no
candidate". It now resolves against the ORIGIN file's own directory
(`resolve_module`), 2-seg and `mod::Type::method` 3-seg alike, guarded
by `ensure` so a wrong file is tried, not trusted. `crate::` calls were
already handled, which is why only the bare form was lost.

Probes (all on the release FE, each previously rc=1):

| probe | form | before | after |
|---|---|---|---|
| `x1` | `a::helper()` (a.rs refuses as a whole) | rc=1 | **rc=0** |
| `s1` | `super::all_nodes::helper()` through the mod tree | rc=1 | **rc=0** |
| `x2` | `crate::a::helper()` | rc=0 | rc=0 (no regression) |

The corpus makes this the right wall to have moved: `super::` occurs
**283 times across 137 of the 235** dogfood files, and a direct probe
confirms the fix fires on real source — `parser/test_integration.rs`
(contains `super::`) now lowers **rc=0**, while five sampled neighbours
stop at entirely unrelated classes (`tuple destructure`, `unary
operator in condition`, `method \`strip_suffix\` on receiver`, `no
method \`peek\` on struct \`Lexer\``) — none at `call to unknown
function`.

- **Gate: 85/102 match, 1 FAIL, 16 SKIP** (t84 is now a match).
- **Dogfood: 13/235 (5.5%)**, refused 214, TIMEOUT 8, src
  `b892b6e95a3249ad` (v0.53: 12/235 on `aef773af02924f74` — the tree
  churns between runs, so the headline is not directly comparable).
  `call to unknown function` reads **57**, unchanged from v0.53's 57:
  the first blockers in that class are other call forms, so this fix
  advances files past `super::`/`mod::` without changing WHICH class
  stops them first.

### v0.55 — `char` ≡ a one-character string (the `literal type` class, gone)

**Frontier method used this cycle:** the class histogram names the
class, not the construct, so each 5-8 file class was re-run to capture
its CONCRETE first blocker and the offending source line. That is what
found this one: all **6** `literal type (only integers, strings, bools)`
files were blocked by the same single construct —

```
naming.rs:41                       if fname.contains('_')
census.rs:94                       s.starts_with('@')
arr_load_fwd.rs:97                 s.contains('`')
fbdev_gpu.rs:86                    s.contains('$') || s.contains('`') …
fbdev_gpu_calls.rs:84              !s.contains('{') && !s.starts_with('~')
isolate_accumulate.rs:120          t.var.contains('[')
```

— a **char literal**, against a census of **3338 `lit.char`** in the
tree (and `method.contains` 1485, `starts_with` 723).

The lowering: Rust's `char` and a one-character string agree on every
use this frontend admits — display (`{}` prints the character either
way), equality, and the substring predicates — so `Lit::Char` lowers to
a 1-char `Str` and types as `Ty::Str`. Five sites needed parity, each
one an existing `Str` arm:

| site | what it unlocks |
|---|---|
| `value_expr` | `contains('_')`, `starts_with('@')`, print position |
| `infer_ty` | the `(Ty::Str, …)` method arms fire instead of `on receiver`; a `Vec<char>` proves a **Str** element type |
| `operand` (str_eq) | `c == '_'` in a CONDITION |
| `eq_op::textual` | **the correctness hinge** — without it the pair takes numeric `-eq`, a non-number parses as NaN/errors, and every comparison answers false |
| `literal_test` | `match c { 'x' => … }` — a char PATTERN |

Exactly where the equivalence BREAKS, it still refuses: `'a' as u8`
(casts refuse outright — `expression kind`), `c >= 'a'` (the test
grammar's numeric `-ge` would error), and the four characters that would
corrupt the test grammar's own quoting (`"`, `\`, `$`, `` ` ``) refuse in
both `operand` and `literal_test` — the guard the Str arm has always
had. REFUSE > GUESS holds precisely at the boundary.

Pins: `t112_char_literal.rs` (positive — predicates, condition
equality, print, `Vec<&str>` non-regression, char patterns; 11 lines
byte-matched against rustc) and `t113_char_quoting_refuse.rs`
(refusal — both guards asserted by an emit that MUST fail).

- **Gate: 86/104 match, 1 FAIL, 17 SKIP** (v0.54: 85/102, 1 FAIL,
  16 SKIP — +1 oracle match = t112, +1 pin = t113; t84 is now a match).
- **Dogfood: 15/236 (6.4%)**, refused 221, **TIMEOUT 0**, src
  `6783932d049f80f1`. **`literal type` no longer appears in the
  histogram** — the class is cleared, and the run came back with zero
  timeouts (v0.54 had 8).
- **Honest read of the headline:** the 6 unblocked files each hit their
  NEXT wall (`strip_prefix`, `expression kind \`match\``, `statement
  form`, `call to unknown function \`Ok\``/`analyze_var_ranges`) rather
  than passing, and the pass count is flat against v0.54's 15 — the
  documented frontier property: *a blocker that appears 6 times may
  unblock 0 files (they all hit a second blocker)*. The corpus also
  gained a file (235 → 236), so the two runs are not byte-comparable.
  The measurable result is the class, not the count.

### v0.56 — frontier survey: what the top wall actually is

No lowering this cycle — a measurement cycle, because the two walls
behind 18 + 10 files were both attributed to the wrong cause.

**1. The linker is ITEM-LEVEL, not whole-file gated.**
`RUST_FRONTEND_LINK_TRACE=1` (the linker's own built-in trace) proves
extraction happens on demand, exactly for the paths the histogram
blames:

```
[link+] fn affix_strip from …/handlers/all_nodes.rs -> render_ext_expr__handlers__all_nodes__affix_strip
[link+] fn expr_to_estree_pub from sh2perl/src/shir.rs -> shir__expr_to_estree_pub
[link+] decl ExprRenderCtx from sh2perl/src/render_ext_expr/mod.rs
```

All four targets exist (`shir.rs:61364`, `all_nodes.rs:1264/617/849`,
`ir.rs:7338/15084`). So `call to unknown function` on those paths does
NOT mean resolution failed — **it means the CALLEE'S BODY refused**,
caught and reported at the call site. The 61k-line `shir.rs` is not a
wall: only the extracted item has to lower.

**2. One 3-line body is the single wall behind 18 files.**
Every `super::all_nodes::*` caller funnels through `render_child` →
`ctx.child(expr)`, and `ExprRenderCtx::child`'s whole body is:

```rust
let mut b = self.child.borrow_mut();   // RefCell borrow
let f = b.as_mut()?;                   // `?` over Option
f.render_child(e)                      // method on &mut dyn ChildExprRenderer
```

The last line is **trait-object dispatch** — there is no arm for a
`dyn Trait` receiver anywhere in the method table (the struct arm
rewrites `obj.m(..)` to `Type_m`, but there is no `Type_m` for a trait
object). The decl and its impls DO link (`[link+] decl ExprRenderCtx`,
the impl arm joins them), so this is a feature gap, not a path bug.
Clearing it means modelling dynamic dispatch; it was left refused.

**3. The ESTree renderer has NO callee whitelist.** Measured, not
read: a synthetic A1 with an arbitrary `func` renders a plain member
call every time —

| func | rendered |
|---|---|
| `noSuchFunc` | `sh2.noSuchFunc(...)` |
| `jsonSet` | `sh2.jsonSet(...)` |
| `arrayStore` | `sh2.arrayStore(...)` |

…while `setVar` on an unread target is DSE'd to an empty `body` (the
control, proving the harness reads real output). The `sh2.unsupported`
path the module doc describes fires on unsupported *statements*
(`goto`), not on unknown callees. **Consequence: the runtime's
counterparts — `arrayStore`, `jsonGet`, `jsonSet`, `jsonArrSet` /
`jsonArrGet` / `jsonArrAppend`, all implemented in
`harness/sh2-namespace.mjs` — are reachable from an emitted A1 today.**
The frontend simply never emits them (0 hits for those names in
`main.rs`).

**4. …but `arrayStore` is not yet SAFE for this corpus.** The runtime
body is `arr[i] = String(v ?? '')` — correct for a scalar element, and
WRONG for the array-valued writes that actually block the class:
`stmts[i] = for_stmt` and `*expr = new` would stringify an array to
`1,2,3`. So the 8-file `assignment target` class (2 index-assign, 3
struct-field, 2 deref, 1 other) is **core/runtime-blocked, not
frontend-blocked**, until the store preserves non-scalar values.

**5. What IS frontend-only next.** `split` carries a renderer arm (1
hit), so `for c in s.chars()` / `for line in s.lines()` — **4 of the 7
files** in `for-loop iterator` — need no core change, only the
string→array hoist and the exact `lines()` rule (split on `\n`, strip a
trailing `\r`, and no final empty element when the input ends in
`\n` — plain `split` gets that wrong, which is why it is a rule and not
an alias). `chars()` must yield code POINTS (Rust) not UTF-16 units
(JS `split("")`), so `[...s]`, not `split(s, "")`.


## v0.58 — the string-method batch, int-element `contains`, and the `len()` hoist

The census's tractable classes, lowered as one batch (each rule keyed
on the PROVEN receiver/element type, never on the method name —
refuse > guess is unchanged):

1. **Integer literal suffixes.** `int_text` accepts the suffixes rustc
already checked (`u8`…`u64`/`usize`, `i8`…`i64`/`isize`):
`base10_parse` folds `0xFFu8` / `0b1010usize` / `1_000u32` down to the
decimal value, and the store is decimal-string either way, so the
suffix is a no-op the lowering erases. Every other suffix still
refuses — `i128`/`u128` exceed the i64 store exactly where an
unwidened value would silently wrap (the new refusal pin), and floats
stay with t19.
2. **`Vec::len()` on a non-path receiver** (`[7, 8].len()`, a field, a
call returning a Vec): Rust evaluates the receiver ONCE before
`.len()` runs, so the lowering hoists it once into a `setArray` temp —
through setArray, never a scalar assign (a store-read rhs would
textify the array to `"5,6"`, and `arrayLen` would then count
characters) — and reads `arrayLen` of the temp. The path arm is
unchanged.
3. **String methods as runtime calls** (`harness/sh2-namespace.mjs`
gains `strStripPrefix` / `strStripSuffix` / `strIsAsciiAlnum`,
alongside the existing `strChars`):
   - `chars` in VALUE position → `strChars` (the for-loop source path
already used it — v0.57; the value arm is new);
   - `strip_prefix` / `strip_suffix` → `Some(rest)` / `None` under the
store's option model (None ≡ `""`, the t109 convention), typed
`Opt(Str)` so `unwrap_or` dispatches on a proven Opt receiver;
   - `is_ascii_alphanumeric` → `strIsAsciiAlnum` — and note rustc has
NO `str` method: `char` IS the census shape (cuda/vulkan classify a
char in a scan loop), and char ≡ a 1-char string in the store, so one
predicate answers it exactly;
   - `into_owned` → identity (the standing shared-borrow rule: the
view IS the value — the same rule as `&x` / `as_ref` / `as_str`);
   - `replace` → `replaceAll` (Rust replaces EVERY non-overlapping
occurrence; JS `replace` with a string pattern would do only the
first — argument order matches).
4. **`contains` on a proven INT-element array** → `includes`:
SameValueZero compares numbers BY VALUE and no NaN can occur (floats
refuse at the literal, so every stored element is a
decimal-string-backed int). Tuple elements still refuse (`includes`
compares by reference — deep equality would be needed) and an
unproven element type still refuses.
5. **`infer_ty` additions** so downstream dispatch can see the proofs:
`contains` on any proven array → `Bool`, the affix strippers →
`Opt(Str)`, `replace`/`into_owned` → `Str`,
`is_ascii_alphanumeric` → `Bool`, `chars` → `Arr(Some(Str), None)`
(length unproven — that counts chars, and a Str's byte length is a
different number). Without these, `let has = v.contains(&2); if has`
refused "boolean variable as a condition (type not proven)" even
though the value itself lowered.

Pins: `t116_int_suffix.rs` (+ `t116_int_suffix_refuse.rs`, i128),
`t117_len_receiver.rs` (path and literal receivers side by side),
`t118_string_methods.rs` (replace, both strippers through `unwrap_or`,
char alnum in direct-condition and let-bound form, chars count),
`t119_contains_int.rs` (int and str elements through let-bound
predicates).

- **Gate: 91/111 match, 1 FAIL, 19 SKIP** (v0.57: 87/106, 1 FAIL,
18 SKIP — +4 OK, +1 refusal pin; t84 is now a match, re-diagnosed below).
- **Probe of the 14 census-named files** (first blocker before →
after): **LOWERS-CLEAN ×5** — `cuda_backend`, `vulkan_backend`
(was `is_ascii_alphanumeric`), `numeric_observed` (was `contains`),
`div_mod_pow2` (was `contains`), `scc` (was `keys`); **advanced
×6** — `python_backend` (`into_owned` → the `parse` line, 24),
`fbdev` (`strip_prefix` → `is_empty`, 93), `str_splice_fold`
(`chars` → `match guard`, 58), `stray_reserved_word` (`replace` →
`position`, 100), `sync_ok_loops` (`contains` → `cast`, 107),
`background_decide` (`contains` → `&mut` borrow, 76); **still
refused ×2** — `i32_provable` / `case_lowering`, both tuple- or
unproven-element `contains`, correct by design.
- **Dogfood: 7 / 237 lowered, 182 refused, 48 TIMEOUT (>600 s)**
(`src hash 1af6ae0bac94d90c`). The total is **not comparable** to the
14/208 baseline: the corpus grew to 237 files and all 48 timeouts are
its largest inputs (`shir.rs` 61k lines, `ir.rs` 17k, `estree.rs`
9.7k, `ast.rs`, `mir.rs`, every `*_backend.rs`) — a harness capacity
limit, not a refusal verdict. The per-class probe above is this
cycle's movement measure, per the box's own rule that the pass count
is not the progress metric.

### t84 re-confirmation (2026-11-02)

t84 now matches rustc. The earlier core-side fold-to-`let` issue is
fixed; the tuple seeds survive in the ESTree run.

## v0.59 — guarded match arms

A `match` with ANY guard on ANY arm used to refuse the whole
expression (`match guard`), which the census placed as the first
blocker of 9 files. The dominant shape is a payload arm tested by its
own binding — `IrStmt::Expr(IrExpr::Call { func, args }) if func ==
"pipeline" => …` in `transforms/text_ops.rs` — so the refusal was
blocking entire transformation passes, not corner cases.

**Why the existing chain cannot carry a guard.** The unguarded
lowering nests one If per arm, folded in reverse, so each arm's `else`
IS the remaining arms. A guard's false branch must continue into that
same remaining chain, and a shIR node is a tree — sharing it means
duplicating it, which is 2^k for k guarded arms (corpus files here
have 50+, so that is a hang, not a shortcut).

**Lowering: an ordered chain over a flag.**

```text
__sh2g = 0
if [ $__sh2g = 0 -a ( <arm 1 tag test> ) ]; then
    <arm 1 bindings> <guard operand temps>
    if [ <arm 1 guard> ]; then
        __sh2g = 1
        <arm 1 body>
    fi
fi
... arm 2, arm 3 ...
```

The details that make it exact, each one found by a failing pin:

- **The flag is set BEFORE the body.** A `Return` body and a statement
  body must both count as "this arm matched"; setting it after the
  body left the `Return` path unreachable-but-unset.
- **UNGUARDED arms in a guarded match set the flag too.** The first
  cut set it only in a guard's branch, so `Op::Mul(_)` matched and the
  `_` arm after it matched AGAIN (both saw the flag still 0) — the
  double-count that produced `1111` where rustc printed `8`.
- **Bindings and field-read temps sit ABOVE the guard If**, because
  the guard reads them. Nesting them inside the guard's branch (the
  first shape) left `n == 1` testing an unset var, so the guarded arm
  read as unmatched and fell to `_`.
- **`-a` binds tighter than `-o`** in the runtime's test parser (see
  `test_string`), so a `-o` tag composite is parenthesized under the
  flag test: `$__sh2g = 0 -a ( … -o … )`.
- **A guard the test grammar cannot express refuses the whole
  match**; a method-call leaf (like `s.len() > 2`) now lowers (the
  call hoists to a temp, pinned by t120_guard_len.rs).

Pins: `t120_match_guard_arms.rs` (payload guard in statement AND value
position, a later arm for the same variant, `_` catchall — its native
run prints `8 one`), `t121_guard_str_field.rs` (the corpus shape: a
bound Str field compared to a literal, twice, plus a unit-variant
arm), `t120_guard_len.rs` (the method-call guard). Each was
compiled and run under rustc before the lowering was written.

- **Gate: 93/114 match, 1 FAIL, 20 SKIP** (v0.58: 91/111, 1 FAIL, 19
  SKIP — +2 OK, +1 refusal pin; t84 is now a match).
- **Probe: the guard blocker is gone from both guard-heavy corpus
  files.** `transforms/text_ops.rs` now stops at `method 'any' on
  receiver` (line 30; its first guard sat at 140) and
  `transforms/shir_native_stmt.rs` at `&mut borrow` (line 63; it had
  71 guarded arms). Neither is a regression — they advanced.

## v0.60 — the char scan, and why the scoreboard said "TIMEOUT"

### `S.chars().any(|c| c == 'x')`

`chars()` yields one SCALAR VALUE per char, so an `any` whose whole
test is equality with a single char literal is exactly substring
containment of that character: `strContains(S, "x")`. Gated narrowly
on a no-arg `.chars()` of a proven Str, one plain closure parameter,
and a body of `param == 'lit'` in either order; a char class
(`'a' | 'b'`), a method predicate (`c.is_ascii_digit()`) and `!=`
still refuse — each needs its own exactness argument. `infer_ty` gives
`any`/`all` on an array `Bool`, without which the CONDITION form
(`if flags.chars().any(..)`, `if !….any(..)`) refused in the hoist even
though the value lowered. Pin `t122_chars_any.rs` pins a hit, a miss,
punctuation, the negated condition form, a non-ASCII scalar (`'é'` —
scalar values, not bytes) and the value position; native prints
`108 / true` and the transpiled side matches.

Honest scope: this did **not** advance the two transform files that
named `any` as their blocker. Their `any` calls sit on `split(…)` and
`iter()` receivers with METHOD predicates
(`enabled.split(',').any(|s| s.trim() == "text-ops")`,
`ternary_desugar.rs:77`), which need a predicate vocabulary the test
grammar does not have — a class still refused, not a near miss.

### The scoreboard's 48 TIMEOUTs: build, cold cache, and my own load

A first-blocker sweep of all 237 inputs (`--shir --raw`, 20 s cap) put
three factors together, and only one of them is the frontend's code:

1. **The debug binary.** The scoreboard defaulted to
   `target/debug/rust-frontend`; the release build is several times
   faster on the same input.
2. **A COLD module clean-check cache.** `lowers_clean` spawns a
   subprocess of this same binary per spliced module
   (`RUST_FRONTEND_NO_EXPAND=1`), and answers are cached by file
   CONTENT in `/tmp/rust-frontend-clean-cache-v*`. On a cold cache a
   13-line `mod`-only file pays for 8 module checks (34 s debug,
   17.5 s release); warm, the same file is 0.48 s.
3. **Contention.** The timings below were first taken while my own
   parallel sweeps were running; the box sat at loadavg 13 and the
   same commands were 20-30x slower. Re-measured on a quieter box
   (loadavg ~10), release, warm cache:

| input | lines | measured |
|---|---|---|
| `parser/mod.rs` (13 lines, 8-module closure) | 13 | 0.48 s |
| `shir.rs` (the corpus's largest) | 61k | 16.7 s |
| `ir.rs` | 17k | 7.9 s |
| `transforms/text_ops.rs` | 3,364 | 2.9 s |

**Retraction, recorded so it is not re-derived:** v0.60's first draft
claimed a superlinear EMITTER, on the evidence that `ir.rs` reached
`emission begin` at t=7.4 s and then "took ~225 s more". That was
contention, not code — the same file now finishes entirely in 7.9 s,
and a per-function emitter timer (`RUST_FRONTEND_EMIT_TIME=1`, kept in
the binary as a diagnostic) reports NO function on `ir.rs` above
200 ms. There was no quadratic to fix in the emitter.

One change WAS made and is kept, without a speedup claim: the
function-membership test was `cx.fns.iter().any(..)`, a linear scan,
and is now a `HashSet` probe (`fns` stays an ordered `Vec` for
registration order, `fns_set` mirrors it through `add_fn`/`drop_fns`).
It is the right data structure, but the scan was only ever over ~370
names, so it was never the cost.

`harness/rust-dogfood.sh` now prefers `target/release/rust-frontend`
(debug is the fallback, `FE=` still overrides). With release + a warm
cache the whole 237-file corpus is measurable — `shir.rs` at 16.7 s is
the slowest input, not a 600 s timeout.

**The first real scoreboard number:** `PAR=4 TMO=120` over all 237
inputs — **13 lowered (5.5%), 220 refused, 4 TIMEOUT**. Four timeouts,
not forty-eight: `render_ext_estree/{mod,handlers/mod}.rs` and
`render_ext_expr/{mod,handlers/mod}.rs`, which are `mod`-only files
with large closures (the module clean-check subprocess chain, factor 2
above). Frontier histogram: `call to unknown function` 60, `method on
receiver` 43, `&mut` borrow 21, `method on ARRAY receiver` 9,
`assignment target` 8, `nested item declarations` 7. v0.58's
"7 / 237" was the same corpus through the debug binary with a cold
cache; it understated the frontend and is superseded by this number.

- **Gate: 94/115 match, 1 FAIL, 20 SKIP** (v0.59: 93/114/1/20 — +1 OK
  from the new pin; t84 is now a match).

## v0.61 — the 60-file wall, read properly

A first-blocker sweep with the now-fast release binary (all 237 inputs
measured, no timeouts) replaced guesswork with names. The wall splits
into three very different things:

**1. Deep linkage, not a missing lowering.** 10 files stop at
`crate::shir::expr_to_estree_pub`, 4 at `crate::ir::exec_word_args`, 3
at `crate::transforms::builtin::fallback_builtin_to_exec`, plus 12+
files each stopping at a DIFFERENT `super::all_nodes::<fn>`. Those are
exactly the files whose own code is fine and whose CALLEE is not: the
linker extracted the item and per-item verification dropped it, so the
caller's call refuses at its own site — the boundary moved, the
judgement did not. Advancing them means lowering a specific large
function in `shir.rs`/`ir.rs`, one at a time.

**2. The method wall's real contents.** `insert` 6, `parse` 5,
`with` 3, `collect` 3, `any` 3, `ok` 2, `downcast_ref` 2,
`as_deref` 2, `and_then` 2. Of these, `parse` is `Parser::new(..).parse()`
(crate-local logic, correctly refused) and `downcast_ref` is a runtime
type id (correctly refused).

**3. One attempt, reverted.** `env::var("X").as_deref() == Ok("0")`
is the corpus's most-copied env gate (275 `.as_deref()` sites, 0 custom
declarations), so it got a lowering: `.as_deref()` as identity (the
`as_ref` shared-borrow rule) and `Ok(lit)` as its literal, gated on a
NON-EMPTY literal so the `Err ≡ ""` edge can never compare equal. It
lowered — and printed the WRONG branch. The emitted test was
`$__sh2c1 -eq $__sh2r2`, a NUMERIC comparison, where `test "" -eq 0`
is true; so an unset variable took the Ok branch on the transpiled side
while rustc took the Err branch. The `Ok` arm was reverted the same
hour and `t123_ok_compare.rs` now pins the refusal with that diagnosis
in it. `.as_deref()` remains an identity arm (it is sound — the
str-side comparison it produces stays `$x = "0"`), but it moves
nothing by itself, because Rust has no other spelling for the
comparison (`as_deref()` yields a `Result`, so `== "0"` does not
typecheck).

**Second attempt, same hour, also reverted.** The obvious fix — teach
`eq_op`'s `textual` that `as_deref()` / `as_ref()` / `to_string()` /
`trim…` and `Ok(<non-empty str lit>)` are textual — is kept (it is
correct on its own: Rust's `Eq` requires both operands to share a type,
so one string side settles the comparison) and it STILL changed nothing
here, because of ordering: by the time `eq_op` runs, the condition has
already been rewritten by the call hoister, so both operands are
`Path`s naming temps (`__sh2c1`, `__sh2r2`) whose registered type is
`Ty::Unknown` — `call_ret_ty` cannot type `Ok(..)`, which is not a
registered fn.

So the fix belongs at the HOIST sites, not in `eq_op`: a temp whose
expression is textual must register `Ty::Str` instead of falling
through to `Unknown`. Then `textual` sees a proven Str, `eq_op` keeps
`=`, and the `Ok(lit)` arm can come back unchanged (with its
non-empty-literal gate, which is the part that was right from the
start).

- **Gate: 94/116 match, 1 FAIL, 21 SKIP** (v0.60: 94/115/1/20 — the
  extra SKIP is the new refusal pin; t84 is now a match). Note for
  whoever adds the next pin: a
  refusal pin MUST carry the `_refuse` suffix — the gate reads the
  suffix to know the file is asserted to refuse, and a refusal pin
  named otherwise fails as `(frontend emit)` instead.

## v0.62 — the env gate lowers: `Ok("0")` was a TYPE, not a spelling

The third attempt on `env::var("X").as_deref() == Ok("0")` landed it,
and the two reverted attempts are what pointed at the answer (v0.61):
the blocker was never how the operands were SPELLED, it was that the
hoister rewrote both sides into temp `Path`s before `eq_op` ever saw
them, so `textual` could only read their REGISTERED type. `Ty::Unknown`
therefore meant numeric `-eq`, and `test "" -eq 0` is true — the Ok
branch on an unset variable.

Three edits, each one carrying a type through the hoist:

- **`infer_ty`'s `Call` arm: `Ok(<text>)` → `Ty::Opt(Str)`.** The `Some(v)`
  arm two lines above already did this for options; Result's Ok is the
  same payload convention (`Err ≡ ""`), so it is the same type. This is
  what makes the `Ok("0")` temp a TEXT temp rather than Unknown.
- **`eq_op`'s `textual`: an `Opt(Str)` operand is textual.** Under the
  None≡"" convention an option's store IS its text (or `""`), which is
  exactly what `x.as_deref()` (`Opt(Str)`, the identity view) and the Ok
  temp carry. `Opt(Unknown)` counts too: text is the safe reading for an
  unproven option, since a numeric `-eq` against `""` is TRUE and answers
  the opposite branch. The `as_deref`/`as_ref`/`to_string`/`trim…`
  spellings added in v0.61 stay — they are correct, just not sufficient.
- **`std_ctor_value`: the `Ok(<non-empty str lit>)` arm returns that
  literal again**, unchanged from the first attempt, because the
  non-empty gate is what makes the collapse sound at all (`Err` is `""`,
  so the Err edge can never compare equal). `t123b_ok_compare_empty_refuse.rs`
  now pins that gate: `Ok("")` still refuses.

Emitted tests, all three shapes in `t123_ok_compare.rs`:

    $__sh2c1 = $__sh2r2      (== Ok("0"))
    $__sh2c3 = $__sh2r4      (== Ok("2"))
    $__sh2c5 != $__sh2r6     (!= Ok("0"))

**Verified.** Unset key: native `unset-not-zero / unset-not-two /
unset-ne-zero` and the JS run prints the same three lines. The empty
literal still refuses (pin above). One numeric-normalization trap was
checked and is harmless: the estree backend renders the literal text
`"0"` as the JS NUMBER 0 in a lifted temp (only `"0"` — `"010"` and
`"1.50"` stay strings), and the test stringifies both sides, so
`String(0)` is `"0"` and the comparison is unchanged.

**What the gate could NOT verify, and why (core-side).** The Ok branch
needs the key to be SET in the environment, which the harness cannot do
per test — so it was checked by hand, and that exposed a real core gap:
`env::var("USER")` and `env::var("SHELL")` see the environment (they
are in `is_reserved_var`), while `env::var("PIN_X")` reads `""` even
with `PIN_X=0` exported and even when the CLI ran with it set. The estree
backend folds a never-written non-reserved `getVar("NAME")` to `""`,
dropping the `process.env` fallback that `store_var_read_no_fold` exists
to keep (shir.rs even documents "a never-written name may still be SET in
the caller's environment" for the `param` path). Filed as
`core-requests/rust-20261104-093430.md` with a two-line A1-free repro
(USER vs PIN_X). Until it is fixed, this lowering is exact for unset
keys and for reserved names; for an arbitrary key the transpiled program
systematically misses a set environment — the flag is silently off, not
misread.

- **Gate: 95/117 match, 1 FAIL, 21 SKIP** (v0.61: 94/116/1/21 — the new
  match is `t123_ok_compare.rs`, which moved out of the SKIP set, and the
  new refusal pin `t123b` took its place there; t84 is now a match.

## v0.63 — the `thread_local!` state idiom: `CELL.with(|p| …)`

The fresh first-blocker histogram (237 files, release frontend) put
`call to unknown function` at 62, `method … on receiver` at 41 and
`&mut borrow` at 21 — but the frontier that is one EDIT away from moving
is smaller: every file that keeps mutable state in a `thread_local!`
stopped at the accessor.

    MODE.with(|m| m.replace(mode))
    NAMES.with(|a| a.borrow_mut().push(s.to_string()))
    ARRAY_HOMED.with(|a| a.borrow().contains(name))

`thread_local!` itself already lowered (its contents splice in as ordinary
statics), so the cell was typed `Ty::Lock(..)` and `get()`/`set()` already
worked — only `.with()` was missing, and with it the whole idiom.

**The accessor is not an operation.** Under the Ty::Lock model the cell IS
the store variable (one thread, nothing can observe a borrow), so
`local_with_body` SUBSTITUTES the closure's parameter with the cell's own
path and lowers the body in place: `p.get()` reads the cell, `p.set(v)`
assigns it, `p.replace(v)` becomes the read-then-write pair,
`*p.borrow_mut() = v` lands on the existing `guard_cell_target`, and
`p.borrow().len()` reads the same value. Two boundaries refuse: the handle
ESCAPING (a bare argument to a call, a return value, an array/tuple
element, a whole `let`/assign rhs — in Rust it is `&Cell<T>` and a callee
could write through it later, which the store's copied text would not
reflect) and the name being REBOUND anywhere in the body (the substitution
is syntactic, so a shadowed name would be rewritten too).

Four supporting fixes, each found by an exactness bug rather than by
reading code:

1. **`borrow()` / `borrow_mut()` type as the INNER value, not the lock.** A
   borrow is a *view* of the value and no `.unwrap()` can follow it (`Ref`
   has none), so `.borrow().contains(k)` / `.len()` / `.push(v)` can reach
   the array and string arms. `lock()` / `read()` / `write()` deliberately
   KEEP the lock — `.lock().unwrap()` strips it one layer at a time, and
   unwrapping twice would break every existing chain.
2. **An array-valued STATIC seeds through `setArray`, not a plain Assign.**
   The old initializer wrote only the scalar slot, so the arrays store
   stayed unwritten: the first `arrayItems` read saw `""` and the earlier
   element vanished on the next append (`n=1`, `no-x` where rustc printed
   `n=2`, `has-x`). `ty_holds_array` is consulted on the UNWRAPPED type —
   a lock adds no storage of its own.
3. **A guard over an array-valued cell reads `arrayItems`, not the scalar
   view.** `getVar` returns element 0 / the joined text, so
   `NAMES.borrow().len()` counted `"x y"` as ONE element (the second `n=1`).
4. **`clear()` → `setArray(name, [])`**, and `push`/`extend`/`clear`
   resolve their target through `guard_cell_target` — `a.borrow_mut().clear()`
   targets the cell, the same alias rule a deref-assign target uses.

**Verified.** `t124_local_with.rs` pins the whole idiom (two pushes, a
`contains` on the borrow, `replace` answering the previous value, `set`,
`get`, `len`): native rustc and the JS run print the same five lines.

**Gate: 96/118 match, 1 FAIL, 21 SKIP** (v0.62: 95/117/1/21 — the new
match is `t124`; t84 is now a match). The
first run of the pin DIFFed at 95/118 with native printing NOTHING because
the pin itself did not compile (`Cell<Mode>::get` needs `Copy`, so `Mode`
needs `#[derive(Clone, Copy)]`) — the oracle compared against an empty run
exactly as it should.

**Where the three corpus files went.** Each advanced past `.with` to a
deeper wall, which is the point of the histogram: `not_identity.rs:157`
`assignment target (only plain variables)`, `case_lowering.rs:110`
`contains` on array receiver, `default_empty_fold.rs:85` `&mut borrow` —
a bare guard LOCAL (`let mut v = a.borrow_mut();`). That last one is the
accessor's twin: the same substitution can alias a borrowed local to its
cell, but it has to be a scope-tracked alias rather than a syntactic
rewrite, so it is the next piece, not this one.

**Scoreboard: 14/237, unchanged — and the measurement nearly lied.** The
first sweep after this work printed 10/237 on a DIFFERENT snapshot
(`28c005ff…` vs `52aaac15…`: the fleet rewrites `sh2perl/src`
concurrently) with 20 `rc=124` timeouts against 0 in the baseline. The
pass SET was unchanged: the four files that disappeared (`ast.rs`,
`ast_annotations.rs`, `debug.rs`,
`render_ext_estree/handlers/mod.rs`) all time out under load and all pass
at `TMO=300`. Four fewer is not four regressions — but a score quoted
across two snapshots and two load levels is not a measurement either.

## v0.64 — the borrow local: a handle is not storage

v0.63 named this as the accessor's twin, and it is the class the histogram
put at 21 files (`&mut borrow (mutation through a borrow is not
representable)`):

    NAMES.with(|a| {
        let mut v = a.borrow_mut();
        v.push(s.to_string());
    });

The local has no storage of its own. Under the Ty::Lock model the cell IS
the value, so the binding becomes an **alias** of the cell — registered in
`cx.aliases` and typed as the WRAPPED value, so the ordinary method arms
dispatch on it — and every use resolves to the cell's store entry through
`alias_resolve`:

- the value read (`getVar` / `arrayItems`),
- `push` / `extend` / `clear` targets,
- `len` and `is_empty` (both the value arm and the condition hoist),
- assignment targets, `v = …` as well as `*v = …` — the latter reports
  `via_guard`, which already means "the target is the CELL and it keeps its
  Lock type".

Before this the local was a COPY: the push wrote the copy and the cell kept
its old contents, which is why a bare guard local was refused outright
("writing the local would not touch the cell"). The alias map is cleared
with `cx.vars` at every function boundary — the name space is flat per
body, so a stale alias would shadow the next function's parameter.

Boundaries that still REFUSE, deliberately: the handle escaping as a
reference argument (`&mut a.borrow_mut()` handed to a callee that mutates
through it — a copy cannot represent that), and `insert` / `contains` on aset-typed alias (no set-method arm yet).

**Verified.** `t125_borrow_local.rs` pins two appends through a local, a
`clear` + refill through the same local (the two writes must land in the
cell in order), and an `is_empty` through a shared borrow: native rustc and
the JS run print `n=2`, `n=1`, `not-empty`.

**Gate: 97/119 match, 1 FAIL, 21 SKIP** (v0.63: 96/118/1/21 — the new match
is `t125`; t84 is now a match).

**The scoreboard did not move, and that is the honest reading.** No file
that binds a guard local clears: they all carry an EARLIER wall
(`sh_backend.rs` nested items, `case_lowering.rs:110` `contains` on a
set-typed receiver, `default_empty_fold.rs:85` the `&mut` argument escape
above). So this is a prerequisite landed ahead of its class, not a pass
earned — it will pay out only once those earlier walls fall, and the
histogram class it removes is what should be re-measured then.

## v0.65 — nested items, and calls in arithmetic

Two first-blocker classes, both mechanical and both proven by pins.

**1. Items declared inside a body** (`nested item declarations`, 7 files).

    fn array_names(prog: &IrProgram) -> HashSet<String> {
        fn expr_names(e: &IrExpr, names: &mut HashSet<String>) { … }
        …
    }

A nested `fn` / `struct` / `enum` / `const` / `static` is CAPTURE-FREE —
unlike a closure it cannot see the enclosing locals — so lifting it to the
top level denotes exactly the same code, and its call sites keep the bare
name they already spell. `lift_nested_items` walks every block at every
depth (if/loop/closure bodies included), lifts the items out and repeats
until none are left (an item's own body can hold items). The one thing the
FLAT name space cannot honour is SHADOWING: Rust lets a nested `f` hide an
outer `f` inside that body, while the flat tables would resolve the outer
one — so a lifted name that collides with any existing item name REFUSES
with a message that says why. A body-local `use` stays where it is
(lower_stmt already ignored it: no runtime effect).

**2. A call as an arithmetic operand** (`expression in arithmetic`).

    println!("{}", scale(x) + 2);   v[1] - v[0]   v.len() * 3

The arith grammar reads variables and literals only, so these refused even
though nothing about them is unrepresentable. The operand now hoists into
a temp and the temp's NAME is the operand — in BOTH arith builders
(`hoisted_arith`, which carries its own statement list, and `arith_expr`,
which pushes through `cx.hoist`). Exactness: arithmetic is pure, so the
only effects are the operand calls, and the left-then-right recursion
pushes their hoists in Rust's evaluation order; rustc already proved the
result an INTEGER by accepting the arithmetic, so the temp types Int and a
later comparison stays numeric.

This one was found by DISCOVERING THAT IT WAS NOT THE PIN'S PROBLEM: the
nested-items pin originally wrote `scale_twice(x) + BONUS` and refused
"expression in arithmetic" at line 27. Probing the same expression over a
top-level fn showed the identical refusal, so the wall was general, not
nested-item-specific — the pin was rewritten to keep one call per
statement, and the general wall got its own fix and its own pin
(`t127_arith_call`). A pin that tests two things at once hides which one
failed.

**Verified.** `t126_nested_items.rs` (nested const + two nested fns, one
calling the other) prints `11`, `20` on both sides; `t127_arith_call.rs`
(call, index, method-call operands) prints `8`, `10`, `9`, `36` on both.

- **Gate: 99/121 match, 1 FAIL, 21 SKIP** (v0.64: 97/119/1/21 — the two
  new matches are the two new pins; t84 is now a match).

**Where the corpus files went.** `pipeline_native/capabilities/cmp.rs`
cleared its nested-item wall (line 20 → `method get_or_init` at line 21);
`sh_backend.rs`, `zsh_backend.rs` and `fish_backend.rs` carry other early
walls. `OnceLock::get_or_init` is the interesting next one and it hits the
model's recurring limit: a lazily-initialized cell needs to distinguish
UNINITIALIZED from `""`, which the store's None≡"" sentinel cannot — the
once-semantics lower exactly only with a tagged empty value, so that is
core-request material, not a frontend guess.

## v0.66 — `Result::ok`, and where the method wall now sits

`result.ok()` is an IDENTITY in this model, and saying so removed it from
the first-blocker histogram: a Result is already STORED in its Option form
— `Ok(v)` is the payload exactly like `Some(v)`, `Err` is `""` exactly like
`None` — the convention `?`, `is_none`, `is_ok`/`is_err` and `unwrap_or`
already rest on. So `.ok()` changes no byte, and the emptiness test after it
is the one Option uses.

The arm is deliberately NOT gated on the receiver's registered type.
`Result<T, E>` has no `Ty` of its own (`Ok(text)` types `Opt(Str)` by
convention; a call returning a Result types as whatever its declared return
maps to), so `Parser::new(s).parse().ok()` arrives Unknown — and identity is
still exact, because rustc already proved the receiver IS a Result. That is
why an unconditional `ok` arm is sound where a type-gated one would have
been dead code for exactly the chains the corpus writes.

- **Pin:** `t128_result_ok.rs` — `Ok("x").ok().is_some()` prints `some`,
  and the env-read presence chain prints `absent`, on both sides.
- **Gate: 100/122 match, 1 FAIL, 21 SKIP** (v0.65: 99/121/1/21; t84 is now a match).

**What it moved, honestly: one step, not a file.**
`pipeline_native/capabilities/head.rs` and `tail.rs` cleared the `ok` wall
and now stop one line earlier at `parse`:

    let n = p.words[0].strip_prefix('-')?.parse::<i64>().ok()?;

`str::parse::<i64>()` is the wall this leaves behind — 7 of the 94 refused
small files now name it first — and it CANNOT be lowered as a frontend
guess: Rust's `i64::from_str` accepts an optional sign then digits only
(no spaces, no hex, no overflow) and reports failure separately, while the
arith primitive this runtime has is bash arithmetic, where `$((abc))` is 0
with an error on stderr. A `strToInt` builtin on the contract (hosted by
sh2runtime) is the honest fix, so `parse` is an offer to file, not a
lowering to invent.

## v0.67 — `if *cond`: a deref is identity in bool position too

`unary operator in condition` (3 files) was the same wall three times —
every capability file opens with

    let NativeCtx::Exec { call, cond } = ctx else { return None; };
    if *cond { return None; }

The store holds VALUES, not pointers: a `&bool` argument erased at the call
boundary and the local holds the bool itself, so `*cond` IS `cond`. The
`operand()` table already said so for a COMPARISON operand (`*d > 4`, where
an `iter()` chain yields `&T`); `test_string` simply had no deref arm and
refused. One line, same rule, in bool position — where the bare path then
meets the ordinary proven-bool test (a `&bool` parameter types Bool, which
is what makes the string `$cond = "true"` rather than a refusal).

- **Pin:** `t129_deref_cond.rs` — `if *cond` as an if-value and `while`
  over a deref'd flag print `1`, `0`, `3`, `0` on both sides.
- **Gate: 101/123 match, 1 FAIL, 21 SKIP** (v0.66: 100/122/1/21; t84 is now a match).

**All three files advanced**, each to a different next wall — which is the
honest shape of this class: `pathops.rs` → `condition expression` at its
first GUARDED match arm (`"pwd" if words.is_empty()`), `mktemp.rs` → match
pattern, `sysinfo.rs` → ``expression kind `return``` from a `?` in an arm
body (`"sha256sum" | "sha512sum" => sha(cmd, words)?`, where the arm body
would need the Return form). No file cleared.

## v0.68 — arm bodies that ARE nodes, and `return`/`?` in them

Five shapes, one theme: each is something the frontend could already
lower one call away, refused because one dispatch table did not know a
rule its sibling implemented. Together they remove two classes from the
first-blocker frontier (`condition expression` 2 → 0, `expression kind
X` 6 → 3) and carry `pathops.rs` from line 60 to line 105 and
`sysinfo.rs` from 64 to 76.

| shape | why it is exact | corpus |
|---|---|---|
| a GUARD holding a method call (`"pwd" if words.is_empty()`) | guarded arms called `test_string` directly; an If condition runs `hoist_cond_calls` first, and a guard is an If condition — rustc proved it bool, and the temps land in that arm's prelude, after its bindings and inside the flag test | 2 first-blockers |
| a nested `match`/`if` as an arm BODY | `match_value_node`/`if_value_node` already take the arm's own `BranchTarget`; `value_expr` has no Match arm | 491 `=> match ` |
| the same, as a BLOCK TAIL (`X => { if … }`) | `push_branch_block` reached `value_expr` and DROPPED the tail — no refusal, an empty binding | same |
| `X => return Y` | target-independent: it leaves the fn wherever it sits | 889 arms / 83 files |
| `X => f()?` | the `let x = f()?;` propagation, one position out | pathops, sysinfo |
| `V(..)` / `V(a, ..)` in a pattern | a rest binds nothing, so skipping those reads is exact — struct variants already accepted `V { a, .. }` | pathops line 101 |

**The `?` fix is a semantic repair, not just a wall.** The old
propagation exited the PROGRAM when it saw the absent value, so a `?`
inside a helper ended everything instead of returning the absent value
to its caller. `t60_try_option` only agreed because its failure was the
last thing printed. Propagation now answers in the enclosing function's
own currency: a fn that declares a return type returns `""` (None≡"",
Err≡""); `main`, which has no caller, exits. `t132`'s `done` line is
unreachable under the old rule.

**One thing this change got WRONG first, and the gate did not catch.**
Routing the block tail through the value builders also sent
statement-position `if` tails to `if_value_node` — which wants an else
and binds a value — where they had always been `if_stmt`. That silently
weakened the statement path; it was found by diffing scoreboard verdicts
against the previous run, not by the test suite, because no testdata
file pinned a Unit-target match with an `if` tail. `t131` now does, and
`arm_body_value` sends everything except `return`/`?` back through
`lower_expr_stmt` when the target is `Unit`.

**On the aggregate number.** The scoreboard read 12/237 on a frozen
snapshot (hash `2af26b890acb7139`) with NINE files timing out at 300 s,
so that figure is a floor, not a measurement — and it is not comparable
to earlier runs either, because `sh2perl/src` is rewritten by fleet
workers between runs (compare hashes, not counts). The class counts
above are the honest progress signal, per the scoreboard's own rule.

## v0.69 — slice patterns as match ARMS

`[a, b]` / `[IrExpr::Str(f, _)]` worked in `let [ … ] = … else` (t89) but
not as a match arm, though the plan is the same one: a length test plus
one positional bind per element, a nested pattern recursing into the
payload machinery. Three things had to agree, and carving the reuse out
of `plan_slice_pattern` found two bugs that were SILENT — they printed a
plausible wrong answer, which is exactly the failure mode the refusal
policy exists to prevent.

- **The subject must be ADOPTED.** A slice arm reads POSITIONS, so the
  match now enters payload mode when any arm is a slice pattern
  (`slice_pat`). Without it the scrutinee took a scalar store assign,
  which String()s an array to `"a,b,c"` and makes every positional read
  index a CHARACTER.
- **The element read must be RAW.** `arrayIndex` String()s a payload
  element to `"tag,f0"`, so `[Ir::Str(f, _)]`'s tag test compared
  `"Ir::Str,cmd,1"` against `Ir::Str` and always fell through. The
  adoption now uses `array_index_raw` (`arrayItems(x).at(i)`), the
  uncoerced read. This also fixes the same element case on the `let`
  path, which reaches the same code.
- **The runtime's test parser has NO parentheses.** A joined condition
  must be flat: `( a = "a" )` is a hard `sh2.test: … missing )` error,
  measured directly. `-a` flattens safely up a conjunction chain, `-o`
  does not, so a disjunction inside an element now REFUSES rather than
  emitting a condition the parser cannot read (`flatten_conj`).

- **Pin:** `t134_slice_match_arm.rs` — payload and scalar elements, the
  empty arm, an arity test that binds two names, and the fall-through
  arm, all against rustc.
- **Gate: 106/128 match, 1 FAIL, 21 SKIP** (v0.68: 105/127/1/21).
- **`sysinfo.rs`: line 76 → 100.**

**A controlled before/after, for once.** Both runs used the SAME frozen
source tree (`/tmp/frozen-src`, hash `2af26b890acb7139`) and both hit the
same nine >300 s timeouts, so the only variable was the binary:
**LOWERED 12 → 13 of 237**, the file that flipped being
`pipeline_native/capabilities/mktemp.rs` (stuck at `match pattern` since
v0.67). At class level `match pattern` went **6 → 1** first-blockers,
and the classes whose counts ROSE (`assignment target` 10 → 12, `method
on receiver` 39 → 40, `nested item` 11 → 12) are files that used to stop
at `match pattern` and now stop one wall later — an advanced frontier,
not a regression. The remaining figure is still a floor: nine timeouts
and a corpus that fleet workers rewrite.

## v0.70 — a macro expression is not an array

`infer_ty` answered `Ty::Arr(None, None)` for **every** macro except
`vec!`, so `format!(…).contains("x")` refused as "method `contains` on
ARRAY receiver" — a wrong diagnosis for a plain `String`. It is only a
type label (the call still refused, loudly), but the label is what the
next reader — or the next fix — works from.

`format!` has no other signature, so it is String, always; `concat!` and
`stringify!` are the same literal-String macros, and `matches!` is a
pattern test rustc already proved bool. Everything else keeps the
catch-all it had, because nothing here declares one and guessing a type
is what makes a later lowering unsound.

- **Pin:** `t135_macro_type.rs` — the named binding and the inline
  macro expression, `if` and value position (`starts_with`), against
  rustc. `concat!` in value position is still its own refusal; the pin
  only uses it where the corpus does.
- **Gate: 107/129 match, 1 FAIL, 21 SKIP** (v0.69: 106/128/1/21).
- **One file advanced, none cleared.** `transforms/case_lowering.rs`
  now stops at ``{:?} on a non-proven-integer argument`` — the real
  wall behind `format!("{stmts:?}").contains("nocasematch")`, which is
  Debug formatting of a Vec and not a typing question at all. The other
  three files that named this class (`numeric_observed.rs`,
  `div_mod_pow2.rs`, `i32_provable.rs`) are still there for a different
  reason: their receiver is a `Vec<(String, usize)>` and the search is
  `contains(&(name.to_string(), idx))`, which needs element equality on
  a payload — a contract shape, not a method arm.

## v0.71 — "no method on struct" was not the wall it looked like

Four of the corpus files stop at ``no method `peek` on struct `Lexer` ``
(the `assignments`/`redirects`/`utilities`/`words` chain). That reads as
a missing dispatch, and it is not: inherent dispatch already lowers
`obj.m(args)` to `Type_m(obj, args)`, and the impl blocks of a linked
struct DO join the walk. What happens is per-item isolation — every
linked def is lowered once under `catch_unwind`, and a method whose
body refuses is DROPPED from `fns` — after which every call site can
only report that the name is missing. The reason was traced once, to a
log the caller never sees.

So the fix is diagnostic, and it earned its keep immediately. With
`RUST_FRONTEND_LINK_VERBOSE=1` the drop reasons for `lexer.rs` are:

```
  drop Lexer_new:          call to unknown function `Token::lexer`
  drop Lexer_peek:         method `map` on receiver (no proven JS-equivalent yet)
  drop Lexer_peek_n:       method `map` on receiver (…)
  drop Lexer_next:         method `map` on receiver (…)
  drop Lexer_consume:      call to unknown function `std::mem::discriminant`
  drop Lexer_current_line: method `unwrap_or` on receiver (…)
  drop Lexer_get_span:     method `map` on receiver (…)
```

The frontier is `Option::map` on an UNPROVEN receiver, not struct
dispatch. `map` has two meanings (Option and Iterator) and the receiver
type decides which; when it is `Ty::Unknown` the frontend cannot tell,
so it refuses — correctly. That ambiguity, not a missing arm, is the
thing to solve.

Two changes, both diagnostics (no behavior change, gate unmoved):

- `[link+] impl <Type> from <file> (N block(s))` in the link trace, so
  "the impl did not join" and "the impl joined and its methods were
  dropped" stop looking alike.
- The drop reason is RECORDED against the fn name and reported at the
  call site: ``no method `peek` on struct `Lexer` (dropped: method `map`
  on receiver (no proven JS-equivalent yet))``.

- **Gate: 107/129 match, 1 FAIL, 21 SKIP** (unchanged — diagnostics).
- Same message now on `utilities.rs`, `words.rs` and
  `all_nodes.rs`'s `child` (`dropped: method `render_child` …`), which
  is the next reader's whole investigation, already done.

## v0.72 — a tuple inside an array is an ARRAY, and `map` on a tuple payload

v0.71 left the frontier at `Option::map` on an unproven receiver. With
`get()` proving the receiver, `lexer.rs`'s accessors hit the next
already-known wall — `self.tokens.get(self.cur).map(|(token, _, _)|
 token)` — and the reason it stayed shut was not the closure.

A tuple that is an ARRAY ELEMENT was represented by indirection:
`array_lit_element` hoisted it to its own `setArray(__sh2tupN, …)` and
put the temp's NAME (a scalar string) in the outer literal. Measured,
that is broken twice over. The name is indistinguishable from data, so
`v.at(i)` — the RAW element read every payload reader uses — hands back
the text `"__sh2tup1"`; and the core's own store passes fold a literal
`setArray(v, ["__sh2tup1", …])` into `let v = ["__sh2tup1", …]` and drop
the two temps as dead stores. The tuple then does not exist at runtime:
t136 printed `none` where rustc printed `word echo`.

`wrap_array_elem` already does this job for an enum payload (`[[tag,f0]]`
splices to ONE element, read back raw) — a tuple is the same problem, so
the special case is gone and a tuple element is a real nested array.
Three sites had to agree, and each was pinned separately:

- the array LITERAL (`array_lit_element`) — nested array, no temps;
- the `for`-loop destructure (`for (n, l) in pairs`) — the element holder
  is adopted through `setArray` and each field is read RAW (`t84`,
  which was passing on the old name indirection and now passes on the
  array);
- `Option::map` with a TUPLE parameter — the param adopts the payload,
  each name binds from its own slot (raw for an array-backed field,
  `arrayIndex` for a scalar), and the branch declines on
  `arrayLen(recv) > 0` rather than the scalar `!= ""` test, which is
  always true for an array-backed option and answered "absent" for
  every `Some` (`t136`, both the in-range and the out-of-range read).

`t136` is now a passing pin again; it was briefly a REFUSAL pin while
this was withdrawn, and its header records that.

One more thing the flat `cx.vars` forced: a closure param that REUSES an
outer name (`|(a, _)| a` in a fn that already has `a`) used to refuse.
It is now SUPPORTED, and the pin (`t137`) caught the first attempt being
wrong: restoring only the TYPE left the runtime store holding the inner
value, so the outer `a` read back as the tuple's field. The branch
overwrites one flat slot, so the outer value is SAVED before the branch
and written back after it — the pair is what the test checks.

- **Gate: 110/131 match, 0 FAIL, 21 SKIP** (+2 passing tests: t136,
  t137).
- `Vec<(A, B)>` is no longer a dead end: `let (a, b) = &v[1]` reads the
  tuple out of the array and prints rustc's answer.
- **Dogfood: 16/237 (6.8%)** at `TMO=600`. The count is TMO-sensitive on
  a loaded box — the same binary scored 11/237 in a run with 20 files
  over a 120 s bound and 15/237 in a run with 2. Every lost "pass" was a
  TIMEOUT, not a refusal, so compare runs at one TMO before reading a
  regression into the number.

What is still shut, from the scoreboard's own histogram: `call to
unknown function` (58 files — a long tail of one native per name),
`method \`X\` on receiver` (42), `&mut` borrow (27, the store's own
model), `nested item shadows a top-level name` (12) and `assignment
target (only plain variables)` (12 — `self.current += 1`, which needs an
lvalue FIELD write in shIR; `AssignTarget` carries `var` + `indices` and
no field, and a dotted `var` is dropped by the ESTree backend, so this
one is core work, not a frontend arm).

## v0.73 — a numeric struct field stores a NUMBER

`Point { x: 3 }` lowered every field initializer through the generic
value path, so the record held the STRING `"3"` even when the field is
declared `i64`. A later `let a = p.x; a + 1` then concatenated (`31`)
instead of adding: the hoisted field read was typed Int, so the arith
channel read its temp as already-numeric and emitted no coercion. A
field whose DECLARED type is numeric now stores the arith form when its
initializer is one `arith_expr` lowers in place (int literals, paths,
parens, unary minus, arithmetic/bitwise binaries) and the generic value
otherwise — an improvement only, never a new refusal.

Five pins that had been parked in `testdata-pending/` now pass the full
oracle and moved to `testdata/`: t45_structs (the field-number fix),
t46_methods, t53_iter_collect, t56_enumerate_rev, t58_iter_skip.

- **Gate: 131/149 match, 0 FAIL, 18 SKIP.**

## v0.74 — the ASCII predicate family on a one-char receiver

`is_ascii_alphabetic()` joins the already-lowered digit/alphanumeric
predicates. A char is one code point, so membership in the ASCII letter
class is exactly the Rust predicate (a non-ASCII letter is absent from
the class and answers false) — the same `strContains` op the digit arm
uses. The type table proves the result `Bool` for a proven or unknown
string receiver. Pinned by t139 (the `for c in ['a', 'Z', …]` loop plus
literal receivers).

- **Gate: 133/151 match, 0 FAIL, 18 SKIP.**

## v0.75 — the rest of the ASCII class predicates

`is_ascii_uppercase` / `is_ascii_lowercase` / `is_ascii_hexdigit` /
`is_ascii_whitespace` join the family: each is membership in its ASCII
class on a one-char receiver (the same `strContains` op). Whitespace is
Rust's exact set (space, tab, newline, form feed, carriage return) and
deliberately NOT the vertical tab. Pinned by t150 over a mixed char
loop plus literal receivers.

- **Gate: 134/152 match, 0 FAIL, 18 SKIP.**

## Gate

`make test` = refusal pins + ingress acceptance (`otranspilerl-cli -
--target estree` accepts the emitted A1) + the executed-stdout oracle
(`harness/frontend-stdout.sh` `rust`): native `rustc` compile+run vs
the A1->ESTree->JS run, normalized stdout match. Native compile with the
real toolchain is the source of truth — the frontend only ever sees
valid Rust (invalid input is rejected before the oracle runs).

Load hardening: the worker's `make test` holds the workspace
`.gate.lock` flock (same serialization backend workers use — commit
7edd76e) so the gate never races another worker's cargo build, and the
harness's rust native path retries a starved/OOM'd `rustc` compile
(2026-08-12 14:49: t01's native side came back empty on a concurrent
build, transpiled side correct, rest green). Oracle-tear hardening:
both oracle phases (ingress acceptance + stdout harness) run a
`snapshot-debashc.sh`-verified copy of debashc taken once per gate run,
never the shared binary — a concurrent estree-worker relink used to
read as a misleading "FAIL (emit is not valid A1 shIR)" and escalate
to pi as a build failure (2026-08-15, core round 177255ec; the
zsh-sh-go t71_var_name_mods precedent, 2026-08-12 20:55).

## Worker

Not yet registered (prototype). The fleet pattern is failure-driven
(`run_frontend_worker.sh` -> pi via `setup_backends.sh
--pi-fix-frontend <name>` -> commit/stash -> trap/escalate); registering
rust-frontend in `setup_backends.sh` is a follow-up.

## Layout & discipline

- `src/main.rs` — the whole frontend (parse + walk + A1 emit; ~700
  lines). A1 node constructors byte-match the core's `--shir` shapes
  (probe the core first, never guess).
- `testdata/` — t01–t12 positive (each pins one construct), t13–t23
  refusal pins.
- Offline build: `cargo build --offline` against the workspace's cached
  registry (pinned syn 2.0.119 / serde_json 1.0.151 / proc-macro2
  1.0.107+span-locations).

Shared (do NOT fork): frontends/shir-contract/, frontends/shir-emit-go/,
frontends/plan.md, frontends/cxx-rust-adequacy.md (the adequacy verdict
this subset lives inside), harness/frontend-stdout.sh (the `rust` lang
case). The core (sh2perl/src/*.rs) is single-owner (the estree worker).

## Honest scope (the adequacy verdict)

cxx-rust-adequacy.md: shIR cannot carry Rust beyond ~3/40 features
(types, borrows/lifetimes, traits, enums/patterns, closures, async,
generics). This frontend is a **source-to-shell filter for the
expressible subset** — every construct outside the subset REFUSES
loudly, nothing is smeared. The v0.1 subset is the shell-flavored
fragment of Rust (int state machines that print); the classic `for i in
0..N` + if/while + println program shape. It is a research/prototype
surface, not a Rust-to-anything compiler.
