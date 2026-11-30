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
  count; `println!` appends the newline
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
  hoisting to temporaries comes with if-as-expression), generics,
  receivers/impl blocks, closures.

Pinned by t35_functions.rs; t14_fn_refuse moved to the generic-fn
refusal boundary.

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
  (`String::from`, mod-path calls like `math::triple`), closures

Pinned by t36_decls.rs + t37_method_refuse.rs. Corpus movement:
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
borrows `&x`, user functions, `String::from`/method calls, `match`,
`vec!`, `eprintln!`/`dbg!`, floats, `{:?}`/named/width format specs,
`loop`, indexing, dynamic range bounds, any other item/macro/statement.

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

Refused loudly (new pins t64/t65): `if let Some(<non-name>)`
(destructuring), and `matches!` on a compound subject.

## v0.21 additions — the backend dogfood frontier

Four subset holes that stopped the DOGFOODING walk early, all exact lowerings
(no guessing):

- **`|=` / `&=` on a PROVEN bool** are Rust's logical OR / AND
  (`BitOr`/`BitAnd` on bool), and they are NOT short-circuiting — the RHS
  always evaluates once, so hoisting it into a temp is the exact order.
  The result is the usual value-position `test` (a native JS boolean). A
  bitwise lowering would be silently wrong (the store's `"true"`/`"false"`
  coerce to NaN → 0 through JS `|`), and a NON-bool receiver refuses:
  i64 bitwise semantics are not the JS 32-bit `|`/`&` and the store is
  string-typed (REFUSE > GUESS). This was the first blocker for **24**
  `src/transforms/*.rs` files (`changed |= recurse(s);`) — the backend
  lowering pipeline itself.
- **Lifetime-only generic impl targets erase** (`impl<'a, 'r> T<'a, 'r>`,
  `impl Trait for T<'_>`, `impl<'a> Walker<'a>`), exactly like the v0.14
  function-level lifetime erasure: a lifetime has no runtime
  representation. Type/const generics still refuse. This unblocked the
  first hole in `rust_backend.rs` and `python_backend.rs`.
- **Match literal / binding / `_` arms.** Integer literals lower to
  `$t -eq N`; string and bool literals to quoted test equality; `A | B`
  joins with `-o`; bare `None` tests the None≡"" marker; a plain binding
  arm (`other => …`) binds the hoisted scrutinee and is the
  irrefutable fall-through, as is `_` (both only in last position —
  rustc's unreachable-arm rule). The always-true guard `1 -eq 1` keeps
  the one-node shape for an irrefutable-only match. Payload/struct
  patterns still refuse (record storage).
- **Primitive associated constants** (`i128::MAX`, `u64::MAX`, `u8::MIN`, …)
  fold to their EXACT decimal text. The store is decimal-string-typed, so
  the positive i128/u128 range survives verbatim; an arithmetic use beyond
  i64 refuses at its own site. (The ESTree executor still parses a
  numeric-looking A1 `Str`, so the pin stays on positive out-of-i64
  values; the frontend's A1 carries the exact string either way.)

**Scoreboard movement (the histogram is the metric, not the pass count).**
The first-blocker classes removed: `binary-operator statement` 24 → 0,
`impl of generic/qualified type` 8 → 0, `path expression` 2 → 0. As the
v0.20 note predicts, the whole-file count does not move (each refused file
carries 10–49 blockers); the frontier does — e.g. `rust_backend.rs` now
stops at an item-level macro, `python_backend.rs` at `.lines()` iteration,
and the transforms files at `&mut` borrows / payload matches.

Pinned by t16 (promoted from its old refusal pin), t66–t69 (executed-stdout
vs native rustc), and t70/t71 (the refusal boundaries: non-bool bitwise
compound assign, payload match patterns).

## v0.22 additions — environment reads and Option presence

`.lines()` and `&mut` are the obvious next examples, but neither is exactly
representable in the store yet: a split/line array has a RUNTIME length (the
A1 array reads need a proven length; `param("len")` is the scalar view), and
`&mut` writes through an alias a value store cannot express. The highest-value
EXACT class actually on the frontier is the environment read that gates the
transform pipeline: `env::var`/`env::var_os` appears **195** times in the
tree, and the first-blocker class was "method on receiver" mostly from
`.unwrap_or_default()` / `.is_ok()` / `.is_some()` on those reads.

- `std::env::var("NAME")` / `env::var_os("NAME")` lower to
  `getVar("NAME")`, whose runtime lookup falls back to `process.env`. The
  Result/Option shape is `Ty::Opt(Str)`; `unwrap_or_default`,
  `unwrap_or("")` and `as_deref` (already supported) collapse to the read.
- `is_some`/`is_ok` are `getVar(..) != ""`; `is_none`/`is_err` are
  `== ""` (an A1 `BinOp`, the same marker test as `if let Some(x)`).
- Exactness preconditions are ENFORCED, not assumed: the name must be a
  string LITERAL, a plain store identifier (getVar parses `#`/`[...]`), and
  no program binding anywhere may share the name (getVar reads the store
  before the environment). `var` vs `var_os` differ only for non-UTF-8
  values, which the string store cannot hold. Presence uses the documented
  None ≡ "" convention: a set-but-empty env var reads as absent, exactly
  as `Some("")` already does (t73/t75 pin the two refusals).

**Scoreboard, one frozen source for both binaries (hash `422a3436f88b0ceb`,
254 files):**

```
LOWERED                14 / 254   (unchanged)
method on receiver     22 -> 19
call to unknown        67 -> 68
compound subject        1 -> 2
macro invocation        0 -> 1
```

The pass count is unchanged because each refused file still carries several
blockers — the first-blocker histogram is the frontier metric. Seven files
moved past their first blocker: the four `transforms/*_lift` /
`text_ops_planner` A/B gates now stop at `.split(',').any(..)` (a DYNAMIC
split, i.e. the array-length core request), `perl_generator_fixed` at
`eprintln!`, `echo_return` at a cross-module call, and `str_chop_cursor` at
`matches!` on a compound subject.

Pinned by t72 (executed stdout: set/unset reads in value and condition
position, `is_ok`/`is_err`) and t74 (Option presence predicates), with the
refusal boundaries t73 (computed env name) and t75 (env name shadowed by a
program binding).

## v0.28 additions — exact compile-time integer `as` casts

`as` was the *named* expression refusal, and its biggest site class is a
compile-time fact, not a semantics wall: when the operand is a CONSTANT and
the value fits the target type's range, Rust's integer `as` yields the same
value, so the store's exact decimal text IS the answer. The first blocker of
`src/c_backend.rs` (the flagship backend) was `const VER_M: i128 =
i64::MAX as i128;` — pure constant folding.

Lowered (all exact, no guessing):

- **A constant cast to an integer type** — the operand may be an integer
  literal (i128-parsed, so u64/u128 literals survive), a parser-level
  negative, a paren, a tabled `const`, a primitive assoc const
  (`u8::MAX`), or another constant cast. The value is range-checked
  against the target type's own range and, when it fits, emitted verbatim.
  Nesting composes left to right (`(u8::MAX as u16) as i64`).
- `const_int`/`const_int_i128` fold the same casts, so `const A: i128 =
  i64::MAX as i128;` lands in the int-const table and later constant uses
  (conditions, other casts) see the value.
- `infer_ty` types a cast to an integer type as `Int` (a float/pointer
  cast types as Unknown instead of pretending).

Refused loudly (t83/t84):

- a cast of a **non-constant** expression — a runtime value can wrap, and a
  wrapped u64 has no decimal-store representation, so a guessed truncation
  would be silently wrong;
- a constant cast that would **wrap** (`300 as u8`), named as such;
- a cast to a non-integer type (float/pointer), its own message.

One runtime note for future pins: the A1 carries the exact decimal text even
above 2^53, but the ESTree executor parses a numeric-looking value as a JS
number, so PRINTING `i64::MAX` through the JS path loses digits (caught by
the stdout oracle on the first draft of t82). The pin therefore stays inside
the double-exact range; the cast lowering itself is exact either way.

**Scoreboard movement (the histogram is the metric).** The first-blocker
class `expression kind `cast (`as`)`` is gone from the histogram; the
whole-file count stays 17/254, as the v0.20 note predicts. Frontiers moved:
`src/c_backend.rs` 7120 → 145 (`condition operand`), `src/cuda_backend.rs`
and `src/vulkan_backend.rs` still `.chars()` iteration, `fish/sh/zsh/rust_backend`
still `lazy_static!`, and the three `go/perl/zig_backend` files still stop at
`fallback_builtin_to_exec`, whose body needs `&mut`.

Pinned by t82 (executed stdout vs native rustc) and the refusal boundary
pins t83 (wrapping constant) / t84 (non-constant).

## v0.29 additions — the first COMPLETELY lowered backend file

The dogfood mission's first concrete win: **`src/vulkan_backend.rs` (334
lines) now lowers END TO END** — zero refusals, A1 accepted by the core,
ESTree rendered, JS evaluated. It is the first `src/*_backend.rs` file to
reach LOWERED. It was chosen by *measured frontier*, not by size: after
v0.28 the 13 `*_backend.rs` files stood at `c_backend.rs` 145,
`cuda_backend.rs` 8, `vulkan_backend.rs` 3 — the smallest path to a
finished file.

Classes lowered on the way, each exact:

- **Code-point iteration** — `for c in s.chars()` and `for line in
  s.lines()` materialise `strChars`/`strLines` into a temp array (the
  runtime carries Rust's semantics: Unicode SCALAR values, and `lines()`
  with `\r\n` stripped and no trailing empty line) and run the ordinary
  index loop over it.
- **`.chars()` / `.lines()` in VALUE position** — the same ops; `.next()`
  snapshots the sequence once, reads its length, and yields element 0 or
  the absent marker `""`.
- **`String::push(char)`** — a concat: rustc types the argument as `char`,
  so it is exactly one store element.
- **`is_ascii_alphanumeric` / `is_ascii_digit` on a char** — an anchored
  ASCII class (`globMatch`). The receiver is ONE char, both sets contain
  both cases and `[0-9]` has no case, so the answer is Rust's for every
  input. NOTE the A1 call order is `(value, pattern)`; the runtime
  signature is `globMatch(pattern, value)` and the emitter swaps.
- **`Vec<scalar>::contains`** — the ordered array cannot answer
  membership, so every `push` also maintains a parallel ASSOC SET
  (`<v>__set`) and membership is a key lookup folded into the store's
  text `"true"`/`"false"`. Exact because `push` is the only Vec mutation
  this frontend admits and a whole-variable REASSIGNMENT of such a Vec
  REFUSES (t89) rather than leaving a stale set.
- **`iter().enumerate().map(|(i, n)| (K, V)).collect()` into a map** —
  snapshot the source's elements, then one `assocSet` per element.
- **`for (i, x) in v.iter().enumerate()`** — the tuple pattern binds the
  loop index and the element.
- **`Option::copied`/`cloned`/`unwrap`** — identities (the store has no
  reference layer; a `None` `unwrap` panics in Rust, so there is no
  defined stdout to model). **`unwrap_or(d)`** is a conditional over the
  receiver: a variable, or a PURE store read hoisted once into a temp;
  anything with a side effect keeps its own refusal (t90).
- **`if` in VALUE position** (a `let` initializer, a `format!` argument) —
  a branch body is a STATEMENT LIST, so it lowers to a statement `If`
  writing a temp, emitted through a new pending-statement buffer that
  `lower_block` drains immediately BEFORE the statement that reads the
  temp (source order preserved; exactly one branch runs, as in Rust).

Three exactness bugs found by the pins, all fixed or documented:

1. The A1 **`Ternary` node is Perl-only IR** — the ESTree renderer panics
   on it. Value-level conditionals are therefore statement `If`s.
2. The emitter inlines a store read as `sh2.vars.x ?? ""`, which STRINGS
   an array: materialising an array variable must go through
   `arrayItems(x)` (a copy), never `getVar(x)`, or a 3-element source
   arrives as `"aa,b,cc"` and a loop runs once.
3. ~~**`BTreeMap` iteration order is not modelled**~~ — **CLOSED in v0.37**
   (see the v0.37 section above the Gate): the container's ordering is now
   part of its `Ty`, and a `BTreeMap`/`BTreeSet` receiver sorts its key
   array before the loop. The note is kept for the history: before v0.37
   the store's assoc arrays iterated in INSERTION order while rustc
   iterates a `BTreeMap` in KEY order, which made range-for over one
   inexact (`vulkan_backend.rs` only *builds* one — `ext_idx` — and never
   iterated it, so nothing pinned the divergence).

One robustness fix this surfaced: the method-dispatch table's struct/enum
receiver arms were `unreachable!`. A hoisted `if` condition can legitimately
reach them, and `src/c_backend.rs` then PANICKED instead of refusing; both
arms are now honest refusals ("method ... on enum receiver"), so every corpus
file still REFUSEs loudly rather than crashing (checked: zero `internal
error`/`panicked` lines across the 254-file run).

Scoreboard: **LOWERED 17 → 18 / 254**; `src/vulkan_backend.rs` moves from
3 first-blockers to 0. The frontend-stdout gate is **61/81 match, 0 FAIL,
20 SKIP** (was 57/75). Pinned by t85–t88 (executed stdout vs native
`rustc`) and the refusal boundary pins t89/t90.

## v0.30 additions — cuda_backend.rs frontier: 7 → 5, two registry bugs

The next-smallest backend file after v0.29 was `src/cuda_backend.rs`
(7 blocked units, first `assignment target` at line 214). Two of those
units were not Rust-idiom gaps at all — they were **registry bugs** in the
frontend that also silently weakened every other file:

1. **Self-referential types were dropped as `ambiguous`.** `ty_from_type`
   classifies a path by looking its name up in the enum/struct registry, so
   the field `body: Vec<CuSeqStmt>` inside `enum CuSeqStmt` typed as
   `Unknown` on the first registration pass and as `Arr(Enum)` on a later
   one (the same declaration is registered from the entry file, from the
   flattened mod tree and from the crate-wide declaration index). Two
   differing shapes for ONE declaration read as a real name collision, so
   `register_enum` removed the enum and marked it ambiguous — every
   `CuSeqStmt::While { .. }` pattern then refused with `struct pattern
   path`. A name is a declaration fact, so `predeclare_item` /
   `predeclare_types` now declare every enum and struct NAME (recursing
   into inline mods) before ANY shape is computed, in all three funnels.
   Resolution is order-independent; genuine collisions (same name, two
   different declarations) still go ambiguous and still refuse.
2. **`#[cfg(test)]` items with doc comments were not dropped.** The
   predicate required EVERY attribute to be `cfg(test)`, but `///`
   arrives in `attrs` as `#[doc = "..."]`, so a documented test helper
   looked like a semantic attribute and refused (`semantic attribute on a
   function`). `cfg_test_only` now accepts inert metadata (`doc`, `test`,
   `macro_export`, `allow`, `inline`, `deprecated`) beside the gate. The
   drop is applied at every funnel that can resurrect a test-only item:
   `flatten_items` (the flat item list), `defined_names` (call resolution),
   `collect_calls_in_items` (the demand set), the demand-pull extraction,
   `index_items` (the crate declaration index) and `predeclare_item`.
   This is exactly rustc's non-test behavior — such an item does not exist
   in the build we compile — and any call to one keeps refusing as an
   unknown function instead of reaching a missing definition.

`src/cuda_backend.rs` now clears `seq_lane_targets` and `undeclared_regs`
(the `#[cfg(test)]` register guard plus its `#[cfg(test)] mod tests`, which
has `#[test]` children and a `use super::*`). The remaining five units are
ALL the same wall, and it is a real one: `arith` / `divmod` / `seq_stmt`
(`*tmp += 1`, `*qlab += 1`), `seq_stmt`'s callers and `shir_to_cu_compute`
(`arith(..., &mut tmp, &mut used, &mut vlines)`) and `shir_to_cu_reduce`
(`for st in &spec.seq_prelude` then `seq_stmt(..., &mut qlab)`). The file's
whole API is `tmp: &mut u32`, `used: &mut BTreeSet<String>`, `out: &mut
Vec<String>`; the value store has no reference layer, so mutation through
a borrow keeps its own refusal (`&mut` borrow / `assignment target`).
`join` on an array receiver and `is_power_of_two` are the next first-blockers
beyond that, and neither can finish a unit while `&mut` is refused
(`divmod` hits `*tmp += 1` right after `is_power_of_two`, `shir_to_cu_compute`
hits `&mut` arguments right after `join`), so they stay refusals rather
than half-classes.

Measured (same repo state, binaries built from `17e7a5a` and from this
tree, `--census` over the 14 `src/*_backend.rs` files):

| file | before | after |
|---|---|---|
| `c_backend.rs` | 609 | 608 |
| `cuda_backend.rs` | 7 | **5** |
| `fish_backend.rs` | 164 | 164 |
| `glsl_backend.rs` | 90 | 90 |
| `go_backend.rs` | 125 | 125 |
| `java_backend.rs` | 67 | 64 |
| `lint_backend.rs` | 16 | 16 |
| `perl_backend.rs` | 49 | 49 |
| `python_backend.rs` | 140 | 140 |
| `rust_backend.rs` | 358 | 358 |
| `sh_backend.rs` | 70 | 70 |
| `vulkan_backend.rs` | 0 | 0 |
| `zig_backend.rs` | 63 | 63 |
| `zsh_backend.rs` | 78 | 78 |
| **total** | **1836** | **1830** |

Whole-tree dogfood unchanged at **LOWERED 18/254 (7.1%)** — `vulkan_backend.rs`
still `rc=0`, `cuda_backend.rs` still refuses, zero `internal error` /
`panicked` lines. Frontend-stdout gate **63/84 match, 0 FAIL, 21 SKIP**
(was 61/81, 0 FAIL, 20 SKIP). Pinned by t91 (self-referential enum struct
patterns, executed stdout vs native `rustc`) and t92 (documented
`#[cfg(test)]` helper + test mod dropped), with refusal pin t93 (`cfg`
that is not `cfg(test)` still refuses — it selects code for a build
configuration we cannot know).

### Known inexactness found while pinning t91 (CLOSED in v0.31 below)

A **struct or enum value does not survive a free-function parameter
boundary**: `fn get(p: &P) -> i64 { p.x }` + `get(&P{x:5})` prints `0`
where rustc prints `5`, and an enum argument makes `match` fall through to
`undefined`. The parameter prologue binds `param <- getVar("i+1")`, which
the emitter inlines as `String(sh2.positional[i] ?? "")` — text. Arrays
(`arrayLen`/`arrayItems` by name) and `&self` method dispatch are fine;
only record payloads are stringified. This is PRE-EXISTING and orthogonal
to lowering: it does not change a single refusal, but it means LOWERED is
not a fidelity claim for a file whose functions pass structs/enums (e.g.
`vulkan_backend.rs` calls `arith(&st.value, &ext_idx)`), which is why no
pin in this suite passes a record across a call. **v0.31 closes this** from
the frontend side (the parameter-prologue fix below); the reproducer there
is now a pin.

## v0.31 additions — record arguments cross the call boundary

LOWERED is now a fidelity claim for a file that passes structs/enums
between functions. The reproducer from v0.30 prints rustc's answer:

```rust
struct P { x: i64 }
fn get(p: &P) -> i64 { p.x }
fn main() { let p = P { x: 5 }; println!("{}", get(&p)); }   // 5 (was 0)
```

Cause: the parameter prologue emitted `param := getVar("1")`, and a
literal-digit `getVar` is a **text-mode** read — the core inlines it as
`String(sh2.positional[0] ?? "")`. That `String()` is right for every shell
value and destroys a record (the callee received `"[object Object]"`).

Fix (frontend only, no core change): a **record-typed** parameter
(`Ty::Struct`, `Ty::Enum`, and `Ty::Opt` of either) is bound through
`record_param_bind`, which hands `getVar` the index as an *arithmetic*
value instead of a literal string. That keeps the call generic —
`sh2.getVar(1)` — and the runtime answers it with the positional **exactly
as the caller passed it**: the same text every primitive gets (argv entries
are text anyway) and the object itself for a record. Every other parameter
keeps today's text read byte for byte: primitives, arrays, maps,
`Option<scalar>`, shared references to primitives and `&self` method
receivers (`self` is still bound by the receiver branch's own read, so
method dispatch is untouched). It is exact because `getVar(1)` reaches the
runtime's digit-named branch (`positional[0]`) — a store variable literally
named `"1"` would shadow the positional, and this frontend never creates
one, so the read equals the old inline one, which (never consulting the
store) had no such caveat. `Option<record>` moves too — its `None` is
the store's empty value, where a text read and a value read agree — because
leaving it behind would have kept the same silent wrongness for half the
record shapes.

Shapes covered, each its own pin and each executed stdout-exact against
native `rustc`:

| pin | shape | rustc stdout |
|---|---|---|
| t94 | struct arg by `&` | `12` |
| t95 | enum arg by `&` (payload variants) | `9`, `20` |
| t96 | struct field reads through the param (loop bound + condition) | `3 2 1`, `y=2` |
| t97 | enum MATCHED through the param (payload + unit) | `move 2 3`, `quit`, `peek 9 8` |
| t98 | two record args in one call | `309`, `102` |
| t99 | record param passed onward (three hops) | `42` |
| t100 | `Option<record>` param (`Some` + `None`) | `5`, `0` |

One record-passing shape genuinely stays unsupported and keeps a refusal
pin: **`&mut` record** (t101 — `fn bump(p: &mut P)`, refused as `` `&mut`
borrow (mutation through a borrow is not representable) ``), for the same
reason `&mut` scalars refuse: the value store has no reference layer.
Tuple structs are unaffected either way (their constructors refuse before
any argument crosses a call).

Measured, baseline binary built from `f54a335` vs this tree:

- record reproducer: `0` (struct) / `undefined` (enum) → **`5`** / payload exact;
- frontend-stdout gate: **63/84 match, 0 FAIL, 21 SKIP** → **70/92 match, 0 FAIL, 22 SKIP**
  (the 7 new matches are t94–t100; the extra SKIP is the t101 refusal pin);
- `--census` over the 14 `src/*_backend.rs`: **1830 → 1830** blocked units,
  every file byte-identical in count (`c_backend.rs` 608, `cuda_backend.rs` 5,
  `vulkan_backend.rs` 0, …) — no unit changed status, so nothing that used to
  lower "thanks to" the stringified read now refuses;
- whole-tree dogfood: **LOWERED 18/254**, and the LOWERED *set* is identical
  file-for-file; `vulkan_backend.rs` still `rc=0`, zero `internal error` /
  `panicked` lines. Note `vulkan_backend.rs` is exactly the case that
  improves: it calls `arith(&st.value, &ext_idx)` with a record payload.

The `&mut` wall that keeps `cuda_backend.rs` at 5 blocked units is unchanged
(see v0.30): `*tmp += 1`, `*qlab += 1` and `&mut` arguments have no exact
form in the value store, so `join`/`is_power_of_two` still stay refusals
rather than half-classes.

## v0.32 additions — `Self::m` associated-function calls

Inside an `impl` block, `Self::helper(..)` names exactly the item
`Type::helper` names: the impl's own associated fn, registered under the
mangled `Type_helper`. The resolver only knew the explicit spelling, so it
looked up `Self_helper`, which no impl ever registers — every
associated-function helper call was an `unknown function` refusal.
`c_backend.rs` spells `Self::` on 511 lines, `python_backend.rs` on 274,
`rust_backend.rs` on 234.

This is name resolution, not a new lowering path. `call_target` resolves
`Self::m` against the enclosing impl's type (`Cx::self_ty`, set by
`function_def` and cleared for free fns), and `infer_ty` gives a
`Self::m(..)` call the registered def's declared return Ty. The emitted
call is byte-identical to the `Type::m` spelling; no runtime shape
changes.

| pin | shape | native stdout |
|---|---|---|
| t102 | `Self::helper` from a `&self` method, bound to a `let` | `43` |
| t103 | `Self::helper` in TAIL position, String result | `336` |
| t104 | `Self::helper` from a receiver-less associated fn, two args + field args | `14`, `3` |

Refusal pins:

- t105 — `Self::missing(..)` with no registered `Type_m` stays
  `call to unknown function`: resolution never guesses a target.
- t106 — an **enum value receiver** (`w.rank()` where `w: Width`) stays
  refused. Enum method dispatch would bind `self` into the shared store,
  and the limitation documented in v0.8 (a callee's parameter names
  clobber the caller's variables) makes a method that calls another
  method silently wrong: the reproducer
  `Width::U8.widen(Width::U64)` printed `u64 u8` against rustc's
  `u64 u64`. Until per-function locals land, enum receivers stay out;
  struct receivers keep exactly the path they took before.

Measured against `ae27361`:

- frontend-stdout gate: **70/92 match, 0 FAIL, 22 SKIP** -> **73/97 match,
  0 FAIL, 24 SKIP** (t102-t104 match, t105/t106 are the new refusal pins);
- `--census` over the 14 `src/*_backend.rs`: **1830 -> 1815** blocked
  units — `c_backend.rs` 608 -> 602, `rust_backend.rs` 358 -> 352,
  `python_backend.rs` 140 -> 139, `go_backend.rs` 125 -> 124,
  `zig_backend.rs` 63 -> 62, every other file unchanged (no `Self::`
  refusal is left in the corpus);
- whole-tree dogfood: **LOWERED 18/254**, first-blocker histogram
  unchanged (the backends' first blockers are other classes: enum
  receiver, `&mut`, item macros), zero `internal error` / `panicked`
  lines, `vulkan_backend.rs` still `rc=0`.

## v0.33 additions — the item-macro / global-state class

The largest remaining first-blocker cluster was the one thing every
backend does at the top of its file: declare mutable program state.

```rust
lazy_static::lazy_static! {
    static ref NAMES: std::sync::Mutex<HashSet<String>> = Default::default();
    static ref NOCASEMATCH: std::sync::Mutex<bool> = std::sync::Mutex::new(false);
}
static COUNT: AtomicUsize = AtomicUsize::new(0);
thread_local! { static DEPTH: Cell<i64> = Cell::new(0); }
```

Three separate holes produced it: `ty_from_type` had no arm for the
interior-mutability wrappers, so `Mutex<T>` was `Unknown`; `Mutex::new`,
`Cell::new` and `AtomicUsize::new` were unknown call targets; and
`static`/`lazy_static!`/`thread_local!` refused at the item. Every access
to the state then refused as well, so each file stopped on line ~16-25.

### The lowering: erase the wrapper, keep the state

JS has one thread, so `Mutex`/`RwLock`/`Cell`/`RefCell` are vacuous and
an atomic is a plain number. The *state* is real, and the A1 store is
exactly a global mutable slot, so:

- `Ty::Cel(inner)` — `Mutex<T>`, `RwLock<T>`, `Cell<T>`, `RefCell<T>`
  (the wrapper erased, `T` kept); `Arc<T>`/`Rc<T>` are transparent;
  `AtomicUsize`/`U64`/`U32`/`I64`/`I32`/`U8`/`I8`/`AtomicBool` map to
  `Int`/`Bool`.
- `Ty::Guard(inner)` — what `lock()`/`read()`/`write()`/`borrow()`/
  `borrow_mut()` yields; `unwrap()` peels it, so `*S.lock().unwrap()`
  has the static's type.
- A static's lifetime IS a store global: the declaration emits one
  initializer statement at program start (`static_init_stmt`), never a
  per-call re-init. `static` items, `lazy_static!` (`static ref`) and
  `thread_local!` (`static`) all register the same way; the macros are
  parsed for their items and have no other effect.
- Storage per type: `Set`/`Map` statics use the **named associative
  store** (`assocEmpty`/`assocSet`/`assocGet`/`assocDel`/`arrayLen` —
  the same store a `let mut m = HashSet::new()` uses), `Vec` statics a
  native array, scalar statics their store slot. `Default::default()`
  is the type's zero value (`0`, `false`, `""`, empty assoc).
- `let g = S.lock().unwrap();` binds a **handle on the static**, not a
  copy: `cx.guards` maps `g -> (S, T)` for the function's scope, so a
  write through `g` is visible to the next `lock()` exactly like Rust.

### The operations (each one Rust's own answer, not an approximation)

| rust | lowered to |
|---|---|
| `S.lock().unwrap().insert(k)` | `assocSet(S,k,"1")`, value = "was it absent" |
| `S.lock().unwrap().remove(k)` | read, `assocDel(S,k)`, value = previous |
| `contains` / `contains_key` | `assocGet(S,k) != ""` |
| `len` / `is_empty` | `arrayLen(S)` / `arrayLen(S) == 0` |
| `clear()` | the assoc reset (empty store) |
| `get(k)` | `assocGet(S,k)` (the `None ≡ ""` convention) |
| `*g = v`, `*g += e`, `*g` | store assign / arithmetic update / store read |
| `g == x`, `g.get()` | store read in a test / in arithmetic |
| `a.load(o)` / `a.store(v,o)` | store read / store write |
| `a.fetch_add(e,o)`, `fetch_sub`, `swap` | read into a temp, update, value = OLD |
| `C.with(|c| c.get())` | store read |
| `C.with(|c| c.set(v))` | store write |
| `C.with(|c| c.replace(v))` | evaluate `v`, read old, write, value = old |

The `Ordering` argument of an atomic has no observable effect with one
thread (Rust constrains only cross-thread order), so it is dropped where
rustc can observe nothing. Nothing else is guessed.

### Kept refused, with the cause

- **A static collection has no value form** (pin `t110`): `.clone()` of a
  `Mutex<HashSet<..>>` static would need a deep copy of a *named* assoc
  under a new name, and `.iter()` order is the store's insertion order,
  not the set's — a HashSet has no order Rust can observe. Both refuse
  (`clone/iter of a collection`) instead of producing a second store.
  `Mutex<Option<T>>.take()`/`.as_ref()` chains refuse for the same
  reason: an option-of-collection would need a copy.
- **`include!(concat!(env!("OUT_DIR"), ..))`** in
  `render_ext_estree/mod.rs` stays refused: the included code is
  generated at build time and is not in the source, so there is nothing
  to lower. That file keeps its 2 blocked units.

### Two correctness fixes this required

- `static` initializers used to be lowered with plain `value_expr`,
  which is why `Mutex::new(0)` was an *unknown function* refusal even for
  a legal static; they now go through `static_init_stmt`.
- A function's **tail expression** dropped its hoisted statements, so an
  atomic RMW in tail position read the temp before writing it (the
  counter silently kept its old value). `function_def` now drains
  `pending` before the `Return`.

`const` items also fold integer expressions now (`1 << 53`, bit ops,
checked), which removed the blocker that stood after this class on the
JS path.

### Measured

Gate (`harness/frontend-stdout.sh rust`, native `rustc` vs A1→ESTree→JS):

| pin | shape | native stdout |
|---|---|---|
| t107 | atomic statics: `fetch_add`/`fetch_sub`/`swap`/`store`/`load` in `main` and in a tail slot | `0 3 5 100 5` |
| t108 | `Mutex<i64>`/`Mutex<bool>`: alias handle, `*g += n`, `*g = v`, `*g` read, `*g == v`, `if *g` | `5 7 on seven` |
| t109 | `thread_local!` `Cell<i64>`: `with(\|c\| c.set(c.get()+1))`, `replace`, `get` | `2 10 42` |

t110 is the refusal pin above. Gate: **73/97 match, 0 FAIL, 24 SKIP** ->
**76/101 match, 0 FAIL, 25 SKIP**.

`--census` over the 14 `src/*_backend.rs`: **1815 -> 1801** blocked units
— `fish_backend.rs` 164 -> 159, `sh_backend.rs` 70 -> 66,
`zsh_backend.rs` 78 -> 76, `rust_backend.rs` 352 -> 349, the other ten
unchanged. No file's first blocker is `lazy_static!`/`thread_local!`/
`Mutex::new`/`AtomicUsize::new` any more; they now stop on other classes
(fish/sh/zsh on nested item declarations, rust on a condition operand,
c on an enum receiver).

The JS path itself moved the most: `shir.rs` refused at
`Mutex::new` (line 25) in whole-program mode and now refuses at
`unwrap_or` (line 45); `estree.rs` is unchanged (93, the
iterator-length class).

Whole-tree dogfood: **LOWERED 18/254**, `EXIT=0`, no `internal error`
and no `panicked` line, and no `lazy_static!`/`thread_local!`/
`Mutex::new`/`AtomicUsize::new` first blocker anywhere in the tree.

What is *not* proven by execution: a `lazy_static!` set static cannot be
compiled by the gate's rustc (no crates are available to it), so the
collection branch is pinned by composition — the assoc primitives
(`t81`) plus the handle layer (`t108`) — while the runnable pins cover
atomics, `Mutex` scalars and `thread_local!` `Cell`. A candidate pin that
re-locks a `Mutex` while the guard is alive deadlocks native rustc and
was removed for that reason, not because the lowering failed.

## v0.34 additions — the Option/Result combinator algebra

The JS path stopped at `unwrap_or` (shir.rs line 45, whole-program) and the
census showed the whole combinator surface as the largest cluster behind
it: `unwrap_or` 32, `map_or` 17, `map` 15, `and_then` 21, `or_else` 3,
`unwrap_or_else` 3, `ok_or` 4 across the tree. They are lowered as ONE
value algebra, not a text substitution.

### The value model (unchanged, now used everywhere)

`Some(v)` / `Ok(v)` **IS** `v`; `None` / `Err(_)` **IS** the absent marker
`""`. So a combinator is a *branch on presence*, and presence is the
store test `"$x" != ""`.

### Evaluation order (the part that must not be guessed)

Rust's combinators differ in WHEN the argument runs, and the lowering
follows each one:

| form | argument timing | lowering |
|---|---|---|
| `unwrap_or(d)` | eager (it is an argument) | `d` hoists BEFORE the branch |
| `map_or(d, f)` | `d` eager, `f` only when present | `d` hoists, `f` in the then-branch |
| `unwrap_or_else(f)` | lazy, only when absent | `f` in the ELSE branch |
| `or_else(f)` | lazy, only when absent | `f` in the ELSE branch |
| `map(f)` / `and_then(f)` / `is_some_and(f)` / `ok_or(e)` | only when present | `f` in the then-branch |
| `unwrap_or_default()` | the TYPE's zero (0 for `Option<i64>`) | a constant |

`branch_value` is the helper: it records the pending length before each
branch, hoists the branch's own statements into that branch, and returns
the temp both branches store. An argument that would run eagerly is
lowered BEFORE `branch_value` is entered, so a side effect in `d` happens
whether or not the value is present — as in Rust.

Closures are INLINED with their parameter renamed to a fresh store temp
(`RenameIdent` over syn's `visit_mut`), so a closure body can never
capture or clobber an outer binding of the same name. A `move`/`async`
closure, a pattern parameter, a body that rebinds its parameter, and a
body containing `?` all stay refused (the parameter would become a
different variable, or the `?` would bind to the caller's function).

`Result<T, E>` maps onto the same model as `Ty::Opt(T)` (Ok ≡ Some,
Err ≡ absent) — the convention `?`/`ok()` already assumed. A unit-ish
`Ok(())` stays `Ty::Unknown`: both `Ok(())` and `Err(..)` are `""`, which
is exactly what the store can express.

### `any`/`all` in VALUE position

`.iter().any(P)` / `.all(P)` used to lower only as a `let` initializer or
an `if` condition; in a match-arm body or a call argument they refused
(`method `any` on array receiver`). They now lower through the same
bounded loop, hoisting its setup + iterations into `pending` when the
result is read by the enclosing statement. Refusals kept inside the
class: a function POINTER as the predicate (`any(Self::f)` — a fn item is
not a closure in this IR — pin `t116`), a tuple-pattern parameter, and a
parameter that shadows a store binding.

### Two bugs this exposed (both fixed)

- **A function body dropped its hoisted statements.** `lower_block`
  drains `pending` before each statement, but the function-body loop
  called `lower_stmt` directly — so `let a = opt.unwrap_or(d)` inside a
  fn WITH parameters assigned `a` from a temp that was never set (it read
  `null`). The gate caught it (t57). `lower_fn_stmt` now performs the same
  drain for function bodies.
- **`unwrap_or_default()` returned the absent marker** instead of the
  type's zero, so `Option<i64>` printed `""` where Rust prints `0`.

### Kept refused, with the cause

- **A `Result`'s ERROR payload is not representable** (pin `t114`).
  `unwrap_or_else(|e| ..)`, `.err()`, `unwrap_err`, `map_err`, `ok_or_else`
  with a payload consumer, and `Err(e)` patterns all observe the error
  value; the store carries Err as the absent marker and nothing else, so
  they refuse rather than silently dropping the payload. `is_ok_and`,
  `unwrap_or`, `map`, `and_then`, `flatten` and `ok()` (which DISCARD the
  error) do lower. `ok_or(e)` is refused too (pin `t115`): it answers a
  `Result` whose error payload has no place in the store, and evaluating
  `e` for its side effects and then dropping it is only sound while
  nothing observes it — which the frontend cannot see.
- **`strip_prefix`/`strip_suffix` values stay refused** (pin
  `t113_strip_affix_refuse`). The affix lowering is a conditional
  EXPRESSION and the ESTree renderer has no conditional expression (only
  branch statements); it also reads the affix length through a `length`
  METHOD call, which JS renders as `p.length()` (a property there). Even
  fixed, Rust's strip is BYTE-based while JS slicing counts UTF-16 code
  units, so a length-based slice is a DIFFERENT string for non-ASCII
  input — a silent mistranslation, not a lowering. Typing the result
  `Option<&str>` (which is what it is) was implemented, measured, and
  reverted: it turned a clean refusal into IR the JS renderer cannot
  render.
- Combinator chains whose closure body is a statement block, that rebind
  the closure parameter, or that contain `?`, and iterator laziness in
  `.map(..).collect()` pipelines, refuse as before.

### Measured

Gate (`harness/frontend-stdout.sh rust`, native `rustc` vs
A1->ESTree->JS), pins `t111`/`t112` executing byte for byte:

| pin | shape | native stdout |
|---|---|---|
| t111 | every combinator on `Option` and `Result`, present and absent, incl. `map_or`, `and_then`, `or_else`, `unwrap_or_else`, `unwrap_or_default`, `is_some_and`, `is_ok_and`, `flatten` | `5 9 7 1 10 0 6 0 true false true false -1 8 5 0 5 42 4 -2 hi` |
| t112 | `any`/`all` in value position (call argument), strings and ints, empty collections | `true false true true false true` |

`t113_strip_affix_refuse`, `t114_option_err_payload_refuse`,
`t115_ok_or_refuse` and `t116_fn_ptr_quantifier_refuse` are the refusal
pins (measured: `ok_or` and a fn-item predicate both refuse, `flatten`
lowers and matches `rustc` on `4 -2`). Gate: **76/101 -> 78/107 match, 0 FAIL, 29 SKIP**.

`--census` over the 14 `src/*_backend.rs`: **1801 -> 1795** blocked units
(`c_backend.rs` 602 -> 599, `fish_backend.rs` 159 -> 158,
`glsl_backend.rs` 90 -> 89, `python_backend.rs` 139 -> 138; the other ten
unchanged). The cluster shrank much further than the total, because many
of these units now die on the NEXT wall instead of the combinator one:
combinator-shaped refusals 110 -> 97 across the 14 files, `any`/`all`
refusals 27 -> 11.

The JS path itself (this is the target): `shir.rs` **802 -> 759**, first
whole-program blocker `unwrap_or` (line 45) -> `trim_start_matches`
(line 185); its combinator-shaped refusals **102 -> 42** (shir.rs +
estree.rs) and `any`/`all` refusals 36 -> 22. `estree.rs` **93 -> 92**
(the iterator-length class still leads). There is no `js_backend.rs`
anywhere in the corpus — the JS path IS `shir.rs`, `estree.rs`,
`render_ext_estree/mod.rs` and `shir_json*.rs` / `bin/shir_render.rs`;
`render_ext_estree/mod.rs` stays at 2 (`include!` of generated code).

Whole-tree dogfood (`harness/rust-dogfood.sh`, 254 files): **LOWERED
18/254, EXIT=0**, no `internal error` and no `panicked` line — unchanged
from v0.33, and here is exactly why, measured rather than assumed:

- Tree-wide, no file's FIRST blocker is a combinator any more except two,
  and both are refused BY RULE, not by omission: `bc.rs` stops at
  `ok_or_else(|| format!(..))` — a LAZY payload constructor, refused with
  `ok_or` because the closure's value is the error payload (pin `t115`);
  `grep.rs` stops at `grep_boolean(call).map(NativeEmit::Cond)` — a
  FN ITEM as the closure argument (pin `t116`). All other combinator
  refusals in the tree are below some earlier blocker in the same
  function.
- The seven files closest to a flip (`bin/{c,java,perl,python,sh}_backend`,
  `bin/sh2glsl`, `bin/shir_to_c`, one unit each) all stop at
  `env::args().collect()`. The JS runner models process arguments
  (`--name`/`--args` set `$0`/`$1..`), but there is no A1 op that reads
  them as an ARRAY, so `collect()` on `std::env::args()` has nothing to
  lower to. Refused rather than synthesised: a wrong argv array would
  silently change every driver's behaviour.

What is *not* proven by execution: `map_or`'s eager-default rule and the
lazy `or_else` branch are proven by the pins' stdout (an eager default
with a side effect is covered by `t90_unwrap_or_impure_refuse`, which
keeps the *impure* default refused), but no pin observes the ORDER of two
side effects inside a combinator chain — the argument-eagerness rule is
enforced structurally (arguments lower before the branch) rather than
measured.

## v0.35 additions — the process argument vector as a value

The seven files closest to a full lowering (`bin/{c,java,perl,python,sh}_backend`,
`bin/sh2glsl`, `bin/shir_to_c`) all stopped at `env::args().collect()`: the IR
had no expression that names the process argument vector, so a program could
not read its own argv and no pin could exercise one.

### The node (core, `src/shir_nodes/argv.node`)

`Argv` is a fieldless IR expression: the process argument vector as ONE
array value, element 0 = the program name as invoked (`sh2.argv0`), then the
arguments in OS order (`sh2.positional`). The ESTree renderer emits
`[sh2.argv0].concat(sh2.positional)` — a FRESH array, so a later write to
the caller's binding cannot reach the runtime's positional store (a shell
`shift`/`set --` rebinds `sh2.positional` and must not be able to rewrite a
Rust program's snapshot). The value is immutable input: argv is fixed
before `main`, so reading it twice in one run yields the same elements —
there is no aliasing or lifetime question to model.

### The frontend lowering

`std::env::args()` / `env::args()` is typed `Vec<String>`'s element type
(`Ty::Arr(Str)`) and lowered to `Argv`; `collect()` on it binds that value
directly (identity, no loop, no copy step), so `len`, indexing and
iteration over the result are the ordinary array operations. `first`/`last`
answer `Option<&elem>` — the element, or the absent marker when the array
is empty, with the length read ONCE and the index guarded so neither end
can be overrun. `str::is_empty()` is exact for every encoding (a string is
empty iff its stored text is `""`), and a map/set `is_empty()` now answers
in VALUE position too (its length is the same runtime count).

### Proven by execution

`t117_argv` — collects argv, prints its length, iterates it and counts:
with **no** arguments the gate sees `1 true 1` on both sides; with
identical arguments fed to both sides
(`estree-runner.mjs … --name <binary> --args a b` vs `<binary> a b`) both
print `3 true a b 3`, so argument CONTENT flows through the A1→ESTree→JS
path in OS order. The gate pin deliberately prints nothing that includes
argv[0], because a compiled binary's path and the runner's `--name` are
different strings by construction; that is a property of the harness, not
of the lowering.

`t118_edge_accessors` — `first`/`last` on a non-empty and an empty vector
plus `is_empty` on `""` and on a non-empty `String`: `a bb none none true false`.

### Kept refused, with the cause

- **`as_bytes()` stays refused** (pin `t119`). It is the largest remaining
  string cluster, and it is not a typing problem: a Rust `&str` is a BYTE
  view while the store's text is a JS string of UTF-16 code units, so
  `bytes[i]` and `bytes.len()` differ from the code-unit read for every
  non-ASCII input — exactly the inputs the corpus has (latin-1 fixtures
  included). The byte view needs an IR representation of its own.
- `env::args_os()` (OS strings, no text model), `env::args().nth(K)` and
  a `.skip(K)` chain in a `for` loop stay refused for now: `nth`/`skip`
  consume the iterator in Rust, and the store's array is a snapshot — the
  consuming forms need an explicit cursor, not a silent reuse.
- Everything refused in v0.34 stays refused for the reasons written there
  (Result error payloads, `ok_or`/`ok_or_else`, fn-item predicates,
  `strip_prefix`/`strip_suffix` values).

### Measured

Gate: **78/107 -> 80/110 match, 0 FAIL, 30 SKIP** (`t119_as_bytes_refuse`
is the new refusal pin; `t117`/`t118` execute and match native `rustc`
byte for byte).

`--census` over the 14 `src/*_backend.rs`: **1795 -> 1793** blocked units
(`c_backend.rs` 599 -> 598, `zig_backend.rs` 62 -> 61); the JS path
`shir.rs` **759 -> 758** and `estree.rs` **92 -> 92** (unchanged, see
below). The two lost units are files whose whole function turned green
from the empties/edges family; the near-flip files' first blockers moved
on (`eprintln!` in five of them, `nth`/`skip`/`expect` in the rest) but
their next blocker is a `debashl` crate call (`Parser::new`,
`std::fs::read`, `crate::shir::ast_to_ir`) that no frontend can lower, so
their unit count is 1 either way.

`estree.rs` did not move this turn, and the reason is measured rather than
assumed: every short unit in it has a SECOND blocker behind the argv/
iterator one — `ast_to_estree`/`ast_to_estree_json` (5 lines each) call
`crate::shir::ast_to_ir`, the `matches!`-with-guard family
(`is_ident_expr`, `is_sh2_call`, `is_last_exit_member`) needs a payload
FIELD read that the enum model does not carry (a variant with a payload is
not stored as a tag string), and `is_positional_name` is the
`strip_prefix` value refused in v0.34.

Whole-tree dogfood (`harness/rust-dogfood.sh`, 254 files): **LOWERED
18/254 — unchanged, and no file flipped this turn**, `EXIT=0`, no
`internal error` and no `panicked` line. The measured reason, not a
guess: lowering a file needs EVERY function in it to lower, and each of
the near-flip files has exactly one refusing function (`main`) whose
remaining blockers are, in order after argv: `eprintln!` (c/fish-go
style drivers), `.nth(1)`/`.skip(1)`/`.expect(..)`, and then a `debashl`
crate call — `Parser::new(..)`, `std::fs::read(..)`,
`crate::shir::ast_to_ir(..)` — which the frontend cannot resolve at all,
so those units stay at 1 whether argv lowers or not. What DID move is the
first blocker on every one of them (from `env::args().collect()` to the
next honest wall), which is the frontier the next class should attack.

## v0.36 additions — stderr as a typed output channel

`stderr` had no representation in the IR at all: the shell frontends reach it
through `>&2` and the runtime's diagnostics, but a batch frontend's program
could not write there, so the five drivers whose first blocker was
`eprintln!` had no honest path forward.

### The node (core, `src/shir_nodes/err_line.node`)

`ErrLine { value }` is an IR expression whose value is a formatted string; the
ESTree renderer emits `sh2.warn(value)` — the namespace member the shell path
already uses for `>&2`, which writes `String(v ?? "") + "\n"` to stderr and
leaves stdout untouched. Rendered code may only call whitelisted `sh2.<name>`
members, so a raw `process.stderr.write` was not an option: the channel has to
go through the namespace. The operand is built by the SAME formatter as a
stdout print (`format_value`: literal segments, `{}`, `{name}` captures, with
width/precision specs refused), so a diagnostic line cannot silently use a
different rendering than the print next to it. The trailing newline is part of
the node's contract, not the caller's string.

### The frontend lowering

`eprintln!` lowers to `ErrLine(<formatted value>)`. `eprint!` stays refused
(pin `t122`): it is the same channel WITHOUT the newline, the only stderr
member always appends one, and adding a newline the source does not emit would
be a behaviour change, not a lowering. `io::stderr().write_all(..)` and
`write!(io::stderr(), ..)` stay refused (pin `t123`): the first writes BYTES
(a byte view the store does not have) and both return a `Result` the program
may inspect. `stderr().lock()` stays refused with the same byte/Result reason.
`{:?}` on a non-proven integer stays refused (Debug is a different renderer),
identically on both channels.

`std::process::exit(N)` also landed in this pass (it is the next blocker in
four of the five drivers): the A1 `Exit` statement is exactly this call
(`process.exit(Number(N))`), the status is its only observable, and value
position cannot occur because the call's type is `!`. `nth(K)` on the
argument snapshot builds on v0.35: a CONSTANT `K` is a guarded index over a
fresh array (length read once, element only when `K < len`, absent marker
otherwise) — there is no iterator position to consume. A non-constant `K`,
and any consuming `skip(K)` chain bound to a variable, stay refused: those
need an explicit cursor, which is a different model, not a silent index.

### Proven by execution, both streams

`t120_stderr` interleaves `println!` and `eprintln!` (a literal, an
interpolated `String`, and a final line). Native `rustc` and the JS run agree
BYTE FOR BYTE on both streams: stdout `start|ok|`, stderr
`usage: dump_ast <script.sh>|reading file.sh|done|`.

`t121_argv_nth_exit` is the full channel test: `args().nth(1)` with a
`match`, `eprintln!` and `exit(2)` on the missing path, `println!` on the
present one. With NO argument both sides print nothing on stdout, write
`usage: need a name\n` to stderr and exit **2**. With one argument
(`estree-runner.mjs … --args alpha` vs `<binary> alpha`) both print
`name: alpha` on stdout, nothing on stderr, and exit **0**. The exit status is
compared as well as the two streams, so "it printed the usage line" is not
mistaken for "it took the failure path".

This turn also fixed an ORDERING bug the new pins exposed: a `match`
scrutinee whose value needs hoisted temps (a guarded index, a branch value)
had its binding statement emitted BEFORE the temps it reads, so
`match args().nth(1) { .. }` matched on the temp's initializer instead of the
element. `match_value_node` now evaluates the scrutinee first, flushes its
hoisted statements, and only then emits the binding — the general rule for
every caller of `value_expr`.

### Measured

Gate: **80/110 -> 82/114 match, 0 FAIL, 32 SKIP** (`t120`/`t121` execute and
match native `rustc` on stdout AND stderr with identical argv; `t122`/`t123`
are the new refusal pins).

`--census` over the 14 `src/*_backend.rs`: **1793 -> 1793, unchanged**, and
this is measured rather than assumed: no unit in those files first-blocks on
`eprintln!`/`eprint!`/`process::exit`/`nth`/`skip`, so the new capabilities
complete no unit there. The units that DO first-block on `is_empty` are all
`match`-payload bindings (`ArithAst::Var(n)`) whose next refusal is
`n.chars().all(..)` — an enum payload field read the model does not carry —
so lowering their `is_empty` would move the blocker without completing them.
JS path: `shir.rs` **758 -> 758** and `estree.rs` **92 -> 92** (unchanged);
`render_ext_estree/mod.rs` 2. Quoted proof lines and the reason are in the
report; the per-file first-blocker table is reproducible with
`for f in $(find /tmp/src-base/src -name '*.rs'); do ./target/release/rust-frontend --shir "$f"; done`.

Whole-tree dogfood (`harness/rust-dogfood.sh`, 254 files): **LOWERED 18/254,
EXIT=0**, no `internal error` and no `panicked` line. What moved is the
frontier: five drivers' first blocker went from `eprintln!` to
`std::process::exit` — which this turn lowered — and their next walls are
`.nth(1)` (now lowered for a constant), `.skip(1)` (cursor model, refused),
`.expect(..)`, the `debashl` crate calls (`Parser::new(..)`,
`std::fs::read(..)`, `crate::shir::ast_to_ir(..)`), so their unit count is 1
either way and no file can flip.

### The per-file structural proof (whole tree, 254 files)

`DOGFOOD_BLOCKERS.tsv` records, for every one of the **236 still-coded**
files, the refusing source LINE and the first blocker verbatim (regenerate
with `find /tmp/src-base/src -name '*.rs' | xargs -P8 -n1 <run
'rust-frontend --shir F'>`). Its measurement, not its assertion:

- **57 of the 236** first-block on a callee that does not exist in this
  frontend, i.e. a `::`-qualified path with no symbol table behind it:
  - `render_ext_expr/handlers/*.rs:7` — **23 files**, each stopping on
    `super::all_nodes::<node>` (the generated handler modules call a module
    this frontend never resolves);
  - `render_ext_estree/handlers/*.rs:7..12` — **10 files**, stopping on
    `crate::shir::expr_to_estree_pub` (`address_of`, `affix_strip`,
    `clone_deep`, `cutset_trim`, `deref`, `element_read`, `regexp_find`,
    `spread`, `type_assert`, plus `cgo_call.rs:10 crate::estree::str_lit`);
  - the four backend drivers and `zig_backend.rs:180`
    (`crate::transforms::builtin::fallback_builtin_to_exec`), the five
    `pipeline_native/capabilities/*.rs:22..49` (`crate::ir::exec_word_args`,
    `crate::ir::ir_expr_to_perl`), and the one-off crate calls:
    `lexer.rs:431 Token::lexer`, `lint_backend.rs:39` and
    `shir_passes/mod.rs:122 PassContext::default`,
    `transforms/planner.rs:45 Capabilities::default`,
    `shir_nodes/enc.rs:12 Value::Array`, `shared_utils.rs:23 fs::read`,
    `shir_passes/strip.rs:79 std::mem::take`,
    `shir_passes/interval.rs:59` and
    `shir_passes/list_profile/census.rs:105 crate::shir::analyze_var_ranges`,
    `transforms/arith_identity.rs:101 crate::shir::source_lang`,
    `transforms/echo_return.rs:76 crate::shir_passes::scc::build_call_graph_stmts`,
    `transforms/test_lowering.rs:83 crate::shir::walk_lastexit_liveness`.
- **3 files** stop on a bare call to a function defined in the same file
  (`ir_expr_to_perl` x2, `census`), which a local symbol table would resolve.
- **176 files** stop on a language feature, not a callee; the top classes
  are `method `X` on receiver` (20), `&mut` borrow (14), `assignment
  target` (10), `nested item declarations` (10), `condition
  expression`/`negated condition expression` (9+9), `binary operator in
  arithmetic` (9), `condition operand` (8).

A file flips only when EVERY function in it lowers, so a crate-callee file
cannot flip from any frontend-side typing work: the symbol is simply not
there. That is the measured reason LOWERED is 18/254 and not a claim that
"stderr did not help".

The JS path is measured the same way, with the census lines quoted verbatim
(columns are TAB separated):

```
CENSUS	fn	lang_has_exit_status	unsupported Rust: method `trim_start_matches` on string receiver (no proven JS-equivalent yet) (line 185)
CENSUS	fn	set_source_lang	unsupported Rust: method `with` on interior-mutable receiver (no proven JS-equivalent yet) (line 201)
CENSUS	fn	ast_to_estree	unsupported Rust: iterator source length unproven (param-len arrays core request) (line 315)
```

So `shir.rs` stays at 758 and `estree.rs` at 92 because their first units
refuse on a FEATURE (`trim_start_matches`, an interior-mutable `.with(..)`, a
`Vec::with_capacity(n)` length the length model does not track) and the next
wall is `crate::shir::ast_to_ir` — none of it stderr-shaped, so none of it
moved.

## v0.37 — `BTreeMap`/`BTreeSet` iteration is key-ordered

The gap was documented, not guessed: the store keeps an assoc in INSERTION
order, while `BTreeMap`/`BTreeSet` iterate in KEY order (`Ord` on the key
type), so a range-for over one produced the wrong sequence. The ordering is
now a fact of the type: `Ty::Map(..)` and `Ty::Set(..)` carry a `MapOrder`
(`Hash` | `BTree`), set from the annotation (`let m: BTreeMap<K, V>`) and
from the constructor (`BTreeMap::new()`, `BTreeSet::from([..])`).

### The lowering

A BTree receiver sorts its key array before the loop:

```
assocKeys(m).sort()     // shell path's `$(… | sort)` array sort, no new runtime member
```

`assocKeys` already returns a FRESH array, so the sort cannot reach the
store — the map itself keeps whichever order writes created, and only the
enumeration is ordered. `HashMap`/`HashSet` are untouched: Rust promises no
order for them, so the insertion order is a valid enumeration (and no
lowering may depend on it in the other direction either).

Why no new runtime op was needed: the A1 expression language already
renders `MethodCall{method:"sort"}` — that is the node the shell `sort`
fold emits — and rendered callees stay inside the whitelisted `sh2.*` +
array-method surface.

### Proven by execution

`t124_btreemap_order`: inserts `b, a, c` then iterates `m.keys()` and
`for (k, v) in &m`, and a second map with `ä`, `Z`, `日` (two non-ASCII BMP
keys), plus a `BTreeSet` with `y, x`. Native `rustc` and the JS run print the
same bytes:

```
a|b|c|a=1|b=2|c=3|Z|ä|日|set x|set y|
```

`Z < ä < 日` holds in both, which is the point of including them.

### Exactness domain (stated, not assumed)

JS `.sort()` compares UTF-16 code units; Rust `String: Ord` compares UTF-8
bytes (= code-point order). The two agree for every key whose characters
all lie in `U+0000..U+FFFF` — ASCII, Latin-1, CJK, everything in the corpus
fixtures. They can differ only when the first differing character is astral
(supplementary) on one side and in `U+E000..U+FFFF` on the other, because
UTF-16 puts the surrogates below `U+E000`. A fully general comparator would
have to compare code POINTS (e.g. a runtime helper iterating `codePointAt`);
until one exists, that narrow window is the documented boundary rather than
a silent claim of universality.

Gate: **82/114 -> 83/115 match, 0 FAIL, 32 SKIP**. Census over the 14
`src/*_backend.rs` **1793 -> 1793**, `shir.rs` 758, `estree.rs` 92 — no unit
in those files iterates a `BTreeMap`, so no unit completes; the change is a
correctness fix for programs that do, not a census mover.

## v0.38 — two lowering gaps closed; `cat.rs` flips

The dogfood census's closest files each had ONE blocked unit. Two of those
units were refused for reasons that were not modelling walls at all:

### 1. `return V;` inside a value-position `match`/`if` initializer

`let path = match w { Pat(s) => { if guarded(s) { return None; } v } .. }` —
the shape `src/pipeline_native/capabilities/cat.rs::cat_file` uses — refused
with `` `return` with a value ``. The cause was a dropped flag, not a
semantic gap: `lower_local` lowered the match/if arms of a `let` initializer
with `in_fn = false`, so an arm's `return` looked like a top-level one. An
arm of a value-position match is still the function's body, and Rust's
nested-item rules make a `return` there the function's early exit carrying a
value. `in_fn` is now threaded through `match_value_node`/`if_value_node` at
that site, and the A1 `Return` statement inside the arm renders as the
native JS `return` (the same node a plain early return already used).

That closed `cat.rs` — the unit was its only blocker — so the file now
LOWERS end to end.

### 2. An array `.len()` as a comparison operand

`fn body_needs_newlines(stmts: &[IrStmt]) -> bool { stmts.len() > 1 }`
(`fish_backend.rs`) refused with "condition operand (variable or integer
literal only)": the test grammar reads `$variables` and integer literals, and
a call was not one. The count is now HOISTED into a temp (`__sh2clN`) queued
on `cx.pending`, which `lower_block`/`lower_fn_stmt` flush BEFORE the
statement that reads it, so `$__sh2clN -gt 1` is the exact test. The arm is
deliberately narrow: only `.len()` on a receiver typed `Ty::Arr` — the store
counts array elements exactly. A STRING `.len()` stays refused (Rust counts
UTF-8 bytes, the store's text is UTF-16 code units — the v0.35 `as_bytes`
wall), and so does every other `&self`-shaped call.

`fish_backend.rs` 158 -> 157 blocked units.

### Proven by execution

`t125_early_return_arm` (extended this turn) covers both shapes and matches
native `rustc` byte for byte:

```
path 'a.txt'|path none|path none|small:3|big|nonpositive|false false true|two:2|none:0|
```

— the match-arm early return and the if/else-let early return (`classify`),
plus `needs_separator` (the `stmts.len() > 1` body) and `if two.len() > 1` /
`if none.len() > 1` in statement position, which also exercises the hoist
ORDER (the temp must be computed before the `if` that reads it).

### Measured

Gate: **83/115 -> 84/116 match, 0 FAIL, 32 SKIP**. Census over the 14
`src/*_backend.rs`: **1793 -> 1792** (`fish_backend.rs` 158 -> 157). Whole
tree dogfood: **LOWERED 18/254 -> 19/254**, the flip being
`pipeline_native/capabilities/cat.rs`; EXIT=0, no `internal error` and no
`panicked` line. `DOGFOOD_BLOCKERS.tsv` is regenerated from this tree (235
still-coded files).

Unchanged by design: `HashMap`/`HashSet` iteration keeps the store's
insertion order (Rust promises none), and the `BTreeMap`/`BTreeSet`
key-order lowering with its `U+0000..U+FFFF` exactness boundary is
untouched.

## v0.39 — nested `fn` hoisting, calls as operands/conditions

The dogfood census's top real lowering gap was the NESTED-ITEM class, and the
closest refused units were single refusals in that family. Five changes, all
inside the existing Ty/expr machinery:

### 1. Nested `fn` items are HOISTED (`collect_nested_fns`)

A `fn` item inside a body — at any depth of `if`/`while`/`for`/`loop`/`match`
— becomes a TOP-LEVEL definition named `<parent>__<local>`: Rust's own symbol
shape for it. Exact by construction: a `fn` item captures nothing, is visible
to its whole enclosing scope (even textually ABOVE its own definition), and
cannot see the enclosing function's variables. The collector runs before any
body lowers, so a call may precede the definition; `function_def` sets the
alias frame (`cx.fn_alias`) per function from `cx.fn_scopes`, which carries
each definition's OWN nested names plus the SIBLINGS inherited from its
enclosing scope (`outer__inner` calling `outer__helper` resolves). A refusal
inside a nested definition is not its own censused unit — it belongs to the
enclosing function — and the name is DROPPED, so every call site refuses
("unknown function") instead of calling something that was never emitted.

### 2. `use` inside a body is dropped

A nested `use` only names paths; it has no runtime effect (same rule the
top-level pre-pass already applied).

### 3. A CALL as an arithmetic operand

`free_double(x) + 10` refused with "expression in arithmetic". The call is
hoisted into a temp (`__sh2aN`) on the arithmetic buffer, so it runs exactly
once, at Rust's left-to-right operand order, and the arithmetic reads a
variable. Exact for any program that compiles: Rust's arithmetic operators
require numeric operands, and the callee's value form is the same one a `let`
initializer already uses.

### 4. An ARITHMETIC/CALL operand in a numeric comparison

`n % 2 == 0`, `(a - b) <= 1`, `f(x) > 3` refused with "condition operand
(variable or integer literal only)". A parenthesized operand is now
transparent, and an operand that needs it is hoisted exactly once
(`__sh2opN`). In a STATEMENT condition the hoist goes through
`hoist_cond_calls` (statements emitted before the `if`/`while`); in a value
position (a `let`, a returned tail) it goes on `cx.pending`, which
`lower_block`/`lower_fn_stmt` flush ahead of the statement that reads it.
`while_stmt` now takes that same sink (`hoist_cond_calls(&w.cond, cx, out)`),
so a loop condition cannot evaluate its operand after the loop starts.

**Short-circuit boundary (exactness, not a shortcut).** Rust's `&&`/`||` skip
the right operand; the flat `-a`/`-o` test evaluates both. So a hoist that
would introduce a CALL under a short-circuit — `if f(x) > 1 && g(y)` — now
REFUSES ("call operand inside a short-circuit chain") via `cx.sc_depth`, and
`contains_call` decides. Pure operands (`a.len()`, `n % 2`) still hoist: they
cannot be observed. Nothing about `-a`/`-o` shape changed.

### 5. `matches!` on a compound subject, `for _ in`, calls as conditions

- `matches!(f.as_str(), "x" | "y")` hoists the subject once (`__sh2msN`) and
  tests the temp — Rust evaluates the scrutinee exactly once.
- `for _ in 0..n` binds an unread temp: same iteration count and order, and
  the counter write is unobservable.
- `if pred(x) {` / `while ready() {` hoist the call into a temp
  (`__sh2cdN`) and test it as the store's boolean — exactly what
  `let b = pred(x); if b` already lowers to, i.e. the same value and the same
  test. Refused under `&&`/`||` for the short-circuit reason above.

### Proven by execution

`t126_nested_fn_hoist` covers every shape above and matches native `rustc`
byte for byte:

```
11|317|0|true false true|true|
```

— a nested `fn` called ABOVE its own definition, a nested `fn` calling a
sibling, a nested `fn` declared inside an `if` block calling a free function,
`needs_separator` (the `stmts.len() > 1` body), `is_even` (`n % 2 == 0`),
`near` (`(a - b) <= 1 && ra < rb + 3`) and `acc += rank(*it)` (a call on the
right of `+=`).

### Measured

Gate: **84/116 -> 85/117 match, 0 FAIL, 32 SKIP** (no new SKIP).
Census over the 14 `src/*_backend.rs`: **1793 -> 1783** (`c_backend.rs`
598 -> 593, `lint_backend.rs` 16 -> 15, `rust_backend.rs` 349 -> 346,
`fish_backend.rs` 157, `vulkan_backend.rs` 0). Whole-tree dogfood:
**EXIT=0, no `internal error`, no `panicked`**, LOWERED **19/254**
(unchanged: no file's LAST refusal was in these classes — see below).
`DOGFOOD_BLOCKERS.tsv` regenerated from this tree.

### Why no file flipped

Every file that still refuses now first-blocks on something the lowering
cannot supply on its own, and the machines are the same for all of them:

- **cross-module symbols** (the largest class: `super::all_nodes::*`,
  `crate::shir::expr_to_estree_pub`, `crate::ir::exec_word_args`,
  `MirCommand::Simple`, `census`, …) — these need a module/symbol resolver,
  not a lowering rule;
- **cross-module STRUCT FIELD types** (`ctx.out.push_str`, `node.keys.len()`,
  `p.words.is_empty()`, `ctx.indent`, `self.lifted_numeric.contains`) — the
  field-type table is per-file, so an imported `RenderCtx`/`Pipe`/`MapLiteral`
  has no fields; `infer_ty` already reads `cx.structs` when the struct IS in
  the file;
- **`*slot = value` / `*tmp += 1`** (deref assignment through a `&mut` or a
  static guard holding a COLLECTION) — the store has no aliasing model, so
  this is the ownership/aliasing decision the mission names;
- `str::parse::<i64>()`, `str::chars`, iterator chains (`.position`,
  `.skip`, `.collect` on options), `expect`/`unwrap` on `Result`, and
  `{:?}` on non-integers — each would need semantics sh2perl does not define
  (a Rust-exact integer parser, Result payloads, iterator adapters).

The narrowest of these (`words == ["-L"]`, slice equality against an array
literal) would need a deep-equality RUNTIME MEMBER; none exists, so the tsv
records it as the top wall rather than inventing one.

## v0.40 — writes through a `&mut` parameter (name-slot references)

A `&mut` argument names a LOCATION, and this store keys exactly one
location per NAME: scalars in `vars`, arrays in the native-array registry,
sets/maps in their assoc stores. References stay erased (`&mut u32` and
`u32` are the same `Ty`), which makes the lowering one rule, not a new
value form:

- inside the callee `*p` **is** the slot `p`. Reads already lowered that
  way; `*p = v` and `*p += e` now write it (`p = v`, `p = v + e`), and a
  write through a `&mut COLLECTION` (`*v = Vec::new()`) still refuses,
  because a collection has no value form to rebind;
- at the call site `&mut x` is accepted **only when the callee's parameter
  at that position is spelled `x`**. Then the callee's slot IS the caller's
  location, so the caller reads the mutation back: `*t += 1` in a parameter
  named `t` bumps the caller's `t`, and `lines.push(..)` in a parameter
  named `lines` appends to the caller's array. (v0.41 lifts the same-name
  restriction with an explicit copy-in/copy-out at the call site.)

Why the name rule instead of "just pass the object": measured, not assumed.
Binding `&mut lines` into a parameter named `out` and pushing there printed
**0** elements in the caller — arrays are name-keyed in this store, so a
second name is a second location. A different name therefore REFUSES rather
than silently dropping the write; making it exact needs a real reference
layer or call-site copy-out, neither of which exists yet.

Shapes covered (executed stdout-exact against native `rustc`) and the new
refusals, each its own pin:

| pin | shape | result |
|---|---|---|
| t127 | `&mut u32` writes (`*t += 1`, `*t = *t + 10`) + `&mut Vec<String>` push | `2 12 x` |
| t128 | `` `&mut` argument to `bump` under a different name `` | refuse |
| t129 | `` `&mut` of a non-variable `` (`&mut p.x`) | refuse |
| t130 | `` write through a `&mut` collection reference `` (`*v = Vec::new()`) | refuse |

Measured: gate **85/117 -> 86/121 match, 0 FAIL, 35 SKIP** (one new match,
three new refusal pins); census over the 14 `src/*_backend.rs`:
**1783 -> 1766** (`c_backend.rs` 593 -> 585, `lint_backend.rs` 15 -> 11,
`cuda_backend.rs` 5 -> 3, `fish_backend.rs` 157 -> 156,
`java_backend.rs` 64 -> 63, `python_backend.rs` 138 -> 137 — the deref
writes are exact in the same shape everywhere, not just here). Whole-tree
dogfood: **EXIT=0, no `internal error`, no `panicked`**, LOWERED
**19/254** (unchanged set — no file's LAST refusal was a scalar `&mut`).

### cuda_backend.rs: 5 blocked units -> 3

`arith` and `seq_stmt` now lower (they were exactly the `*tmp += 1` /
`*qlab += 1` units). The file does not flip yet, and the three walls left
are not `&mut` writes:

- `shir_to_cu_reduce` — `&mut vlines` into a parameter named `out`
  (line 672): a different name, i.e. the copy-out case above;
- `shir_to_cu_compute` — `.join(", ")` on a `Vec<String>` (line 339): there
  is no join member, so this needs a composed loop, not an invented member;
- `divmod` — `(*d as u64).is_power_of_two()` (line 250): exact without
  bitwise ops (halve while even, then `== 1`), but it is a loop in value
  position.

## v0.41 — join, power-of-two, and `&mut` readback (copy-in/copy-out)

Three shapes the dogfood still refused, each made exact rather than
approximated.

**`Vec<String>::join(sep)`** is loop-composed, because the store has no join
member and none was invented: an accumulator string plus `arrayLen` /
`arrayItems(name).at(i)`, the separator emitted only BETWEEN elements, each
element contributing its stored text. That is byte-identical to Rust's
`join` for the only element types it accepts (`String`/`&str`).

**`n.is_power_of_two()`** (unsigned integers — Rust has no signed version)
is exact without bitwise ops, which the store lacks: halve while even, then
test `== 1`. `0` never enters the loop and answers false; every value the
store can hold keeps its own answer, including powers of two above 2^53
(halving is exact on doubles).

**A `&mut` argument bound under a DIFFERENT name** now reads its mutation
back, by copy-in/copy-out at the call site:

1. the `&mut` parameter is **not bound from its positional** any more (the
   prologue skips it), because binding would clobber the caller's location
   with the argument's text;
2. the caller writes the callee's slot before the call (`p := x`, or
   `p := arrayItems(x)` for a `Vec`, plus a rebuilt `<p>__set` so the
   callee's `contains` sees the copied-in elements);
3. the call runs;
4. the slot is copied back (`x := p`, or `x := arrayItems(p)` plus a
   rebuilt `<x>__set`). rustc's borrow rules make `&mut` non-aliasing, so
   the caller observing the final state at return IS the borrow's
   observable semantics.

The readback statements are emitted only where the call is the statement's
whole value (a `let` initializer or a statement-position call), so they
cannot reorder anything. Everything else REFUSES: a `&mut` argument in a
larger expression, a bare reborrow into a parameter spelled differently, a
`&mut` set/map under another name (its store is keyed by name), and a
readback call returning a collection.

Pins (each executed through frontend -> `--target estree` -> node against
native `rustc`):

| pin | shape | rustc stdout |
|---|---|---|
| t128 | `bump(&mut n)` — differing name, scalar readback | `2` |
| t131 | `join`, empty/single/several, `""` and multi-char separators | `[] [a] [a-b-c] xy x :: y` |
| t132 | `is_power_of_two` on 0,1,2,3,4,6,8,64,1024,2^40,2^40+1 | `… false true true false true false true true true true false` |
| t133 | `&mut Vec` push through `out`, CALLER reads the pushed elements | `2 2 x` then `y` |
| t134 | `&mut` argument inside a larger expression | refuse |
| t135 | reborrow into a differently-spelled parameter | refuse |
| t136 | `&mut` set under another name | refuse |

Measured: gate **86/121 -> 90/127 match, 0 FAIL, 37 SKIP**; census over the
14 `src/*_backend.rs`: **1766 -> 1763** (`go_backend.rs` 124 -> 121);
whole-tree dogfood: **EXIT=0, no `internal error`, no `panicked`**, LOWERED
**19/254** — `cuda_backend.rs` does NOT flip yet, and its remaining three
walls are none of the shapes above: `(*d as u64)` (a cast of a variable),
`arrays.iter().position(..).unwrap_or(0)` (iterator chain + `unwrap_or`),
and `for .. in &spec.seq_prelude` / `used.iter()` (iterating a parameter's
collection whose length is unproven). `join`, `is_power_of_two` and the
differing-name `&mut` call sites in `cuda_backend.rs` now LOWER.

## v0.42 — variable integer casts and `position(..).unwrap_or(D)`

**`x as uN/iN` for a RUNTIME value** is Rust's modulo 2^bits, emitted as pure
arithmetics: unsigned `(x % M + M) % M` (so `-1 as u8` is 255), signed
`((x + H) % M + M) % M - H` (so `300 as i8` is 44 and `-300 as i8` is -44),
with M = 2^bits and H = 2^(bits-1). Every intermediate is an integer below
2^54, so doubles carry it exactly — the store's whole integer range. 64-bit
targets are the identity: rustc's wrap of a negative operand is >= 2^63, a
magnitude no double holds, so over the representable range the cast is the
value itself. A 128-bit runtime cast refuses (2^128 wraps never fit).

**`coll.iter().position(|e| COND).unwrap_or(D)`** is fused into ONE scan —
`r = D; while i < len { e = coll[i]; if COND { r = i; break } }` — because
`position`'s `Option<usize>` None is the store's empty string, which a
numeric read cannot tell from the index 0. First match and the default are
both exactly Rust's.

Pins: t137 (cast table, rustc `255 44 212 / -1 -44 / 1 1 / -2147483648 0`),
t138 (`position` found/not-found/first, rustc `1 9 0`), t139 (128-bit runtime
cast refusal).

Measured: gate **90/127 -> 92/130 match, 0 FAIL, 38 SKIP**; census over the
14 `src/*_backend.rs`: **1763 -> 1763** (unchanged, cuda still 3);
whole-tree dogfood: **EXIT=0, no `internal error`, no `panicked`**, LOWERED
**19/254** — `cuda_backend.rs` still does NOT flip. Its `(*d as u64)` and
`position(..).unwrap_or(0)` are gone; the remaining walls are deeper and
different: a condition whose operands are STRUCT FIELDS
(`if st.index_a == 1 && st.index_b == 0` -> "condition operand (variable or
integer literal only)"), iterating a PARAMETER's collections
(`for st in &spec.stores`, `used.iter().collect()` -> "iterator source
length unproven"), and a bool-typed condition the frontend cannot prove
("boolean variable as a condition (type not proven)").

## v0.43 — a hoisted `&&` operand carries its genuine type

`infer_ty` now knows the real result types of the methods v0.41/v0.42 taught
the lowering: `is_power_of_two` -> Bool, `trailing_zeros` -> Int, `position`
-> Option<Int>, and `join` -> Str only for a `Vec<String>` receiver (any
other receiver stays Unknown rather than being guessed). These are the
methods' own Rust types, not a list chosen to satisfy the test grammar.

That was the whole of cuda's `divmod` refusal: the `&&` operand
`(*d as u64).is_power_of_two()` is hoisted into `__sh2cN` and tested as a
bare Var, and because `infer_ty` answered Unknown the temp was registered
Unknown, so `test_string` refused "boolean variable as a condition (type not
proven)". The temp now carries Bool.

Two consequences had to be handled, both exactness, not convenience:

* the fused `position(..).unwrap_or(D)` lowering (v0.42) must not be
  swallowed by the plain Option reads now that `position` truthfully answers
  Option<Int> — a `position` receiver falls through to the fused scan.
* the generic MethodCall hoist arm queued the value's statements in
  `cx.pending` and never emitted them, so the hoisted temp was assigned from
  a value whose loop never ran (`t140` printed 0 where rustc prints 5). It
  now drains `pending` into the prologue like the static-guard and `matches!`
  arms already did.

Pin: t140 (`if n > 0 && n.is_power_of_two()` in a `while` loop over a
`Vec<u32>`), node == rustc `5` byte-identical; it refused before this pass and
printed 0 with the type registered but the statements dropped.

Measured with the shipped binary: gate **92/130 -> 93/131 match, 0 FAIL,
38 SKIP**; cuda blocked units **3 -> 3** (`divmod` line 250's boolean wall is
gone, the function now refuses on `trailing_zeros` at **line 255**); dogfood
`EXIT=0`, no `internal error`, no `panicked`, **LOWERED 19/254** — still not
cuda, whose remaining walls are `trailing_zeros` (255), the field-operand
condition (356) and param-collection iteration (716).

## v0.44 — `trailing_zeros` by halving, width from the pinned cast

`x.trailing_zeros()` lowers to a halving count: for a NON-ZERO operand, halve
while even, counting the halvings (each halving of a non-zero even integer
reaches an odd one, so the loop terminates). A ZERO operand answers the
RECEIVER'S WIDTH, so the width has to be pinned: the lowering accepts a
receiver that is a cast to a primitive integer type (`(*d as u64)`, parens
unwrapped) and reads the width from that type. Any other receiver still
refuses — "trailing_zeros on a receiver whose integer width is not pinned" —
because a guessed width would be wrong exactly at zero. A 128-bit receiver
refuses: a zero operand answers 128, which the store's numbers cannot hold.

Exact over the store's whole integer range: halving and `% 2` are exact for
every double-representable integer, signed operands included (truncating
division of a negative even value halves exactly). Both widths are pinned:
64 from `as u64` in divmod's shape, 32 in the u32 half of the pin.

Pin: t141, node == rustc byte-identical for `0 1 2 3 8 12 1024 255 2^40`
(64-bit, so `0 -> 64`) and `0 1 2 0x80000000 0xFFFFFFFF` (32-bit, so
`0 -> 32`, high bit -> 31, all-ones -> 0):
`64 0 1 0 3 2 10 0 40 32 0 1 31 0` from both.

Measured: gate **93/131 -> 94/132 match, 0 FAIL, 38 SKIP**; cuda blocked
units **3 -> 2** — `divmod` is no longer a refused unit; the remaining two
are the untouched `shir_to_cu_compute` field-operand condition (line 356) and
`shir_to_cu_reduce` param-collection iteration (line 716); dogfood `EXIT=0`,
no `internal error`, no `panicked`, **LOWERED 19/254** (cuda still listed as
refused: those two functions are unchanged work).

## v0.45 — lazy short-circuit chains, a re-evaluated `while`, and the `&mut` collection readback

The backend dogfood walk kept stopping on the same shape: a CONDITION whose
operand Rust might SKIP. `if out.is_empty() || out.chars().next().unwrap()…`
(cuda_backend.rs `ident`, and rust_backend.rs `is_ident` in the `!s.is_empty()
&& s.chars().all(..)` form) either refused or, worse, hoisted the skipped
operand out of the chain. Six lowerings and three exactness bugs landed here;
every one is pinned by executed stdout against native `rustc`.

Lowered (all exact):

- **LAZY short-circuit chains.** A `&&`/`||` operand that is not a TOTAL PURE
  read is lowered to NESTED `if`s (`A && B` -> `if (A) { <B> } else { t =
  false }`) instead of being hoisted ahead of the chain, so an operand Rust
  skips is never evaluated here either. This is what makes the cuda/rust
  `ident` shapes exact: on the empty string Rust short-circuits and never
  reaches `chars().next().unwrap()`, which PANICS — an eager hoist crashed (or
  took the wrong branch) where rustc printed `v_`. Same pre-pass for a
  value-position bool (a fn tail, a `let` initializer).
- **Total pure operands still hoist under `&&`/`||`.** `pure_total_method`
  (is_empty/is_some/is_none/is_ok/is_err/contains/starts_with/len/chars/lines/
  next/ascii predicates/is_power_of_two) + `total_pure_cond` (no effect, no
  panic path) are what the hoist admits; a quantifier under a chain is allowed
  only when its closure is total pure (`.all(|c| c.is_ascii_digit())`).
  Anything else REFUSES loudly — three new guards (`method call`, `call
  condition`, `index read`, `matches! subject`, `any/all` under a chain).
- **A shared borrow as a comparison operand is the value** (`a == &st.array`):
  the store has no reference layer, exactly like `*x`. `&mut` still refuses.
- **`position(|e| …)` hoists its predicate's leaves INTO the loop body** —
  `a == &st.array` reads a struct FIELD, which the test grammar cannot spell
  without a temp; inside the loop the hoist runs as often as Rust evaluates
  the predicate.
- **A `while` condition's hoists run at the TOP OF THE BODY.** They were
  emitted before the loop, so `while v.is_empty() { v.push(1); }` tested one
  length read forever — an INFINITE LOOP where rustc runs the body once
  (measured: JS timed out, rustc printed `done 1`). The loop now re-checks the
  hoisted form each pass (`while 1 -eq 1 { <hoists>; if cond {} else { break } }`).
- **`v.extend(src)`** appends every element of a COPY of src
  (`setArrayAppend(v, arrayItems(src))`), and the static
  LENGTH of a grown Vec becomes unknown so a later loop re-reads `arrayLen`.
- **`&mut` readback for a `BTreeSet`** bound under a different name: clear the
  target from an `assocKeys` SNAPSHOT, then rebuild it (scalars and
  `Vec<scalar>` already had this from v0.41). Without it the callee's inserts
  vanished.

Exactness bugs this surfaced (all pre-existing, all now fixed):

1. **A push after a literal-built Vec iterated a STALE length.**
   `let mut v = vec![1, 2]; v.push(3); for x in &v { s += x; }` printed
   `3 3` (rustc: `3 6`) — the literal's folded length 2 was the loop bound.
   `push` (and now `extend`) drop the static length, so the loop reads
   `arrayLen`.
2. **A spliced sibling module silently replaced the entry file's `fn`
   signature.** `cuda_backend.rs` has `fn arith(..)` with 7 parameters and
   `vulkan_backend.rs` has a 2-parameter `arith`; the flat `fn_params` map is
   filled from the entry's expansion FIRST and the spliced modules after, so
   last-wins made cuda's own calls read vulkan's parameter NAMES — and the
   `&mut` contract matches arguments to parameter names. Registration is now
   FIRST-wins (`seen_fns`), which is Rust's own scoping rule.
3. **`t136_mut_set_arg_refuse` is retired** (converted, not deleted): the
   `&mut BTreeSet` readback makes its program lower exactly, so it became the
   positive pin `t150_mut_set_readback` (BTreeSet order, repeat inserts, a
   parameter-passed key, `contains`, `is_empty`).

Pins: `t146_shortcircuit_lazy`, `t147_while_cond_rerun`,
`t148_mut_collection_readback`, `t149_vec_extend`, `t150_mut_set_readback`.

Measured: gate **103/135 -> 108/139 match, 0 FAIL, 31 SKIP** (one refusal pin
retired by conversion; every remaining SKIP is a refusal pin stage 1 proves);
refusal pins OK, ingress OK, 14 warnings, no new ones. Backend frontier:
`cuda_backend.rs` blocked units stay **2** but moved through six classes —
both now stop at the SAME remaining wall, `used.iter().collect()` over a
BTreeSet ("iterator source length unproven", the param-len core request), so
the file is one class away from LOWERED; `rust_backend.rs`'s first blocker
moved 519 -> 528 (`is_ok` on receiver). `c_backend.rs` is 576 blocked units
(first: `match`, line 906); `sh`/`zsh`/`zig` are 67/77/62.

Whole-tree dogfood (266 files, measured over the same content-hashed
snapshot with both binaries): **LOWERED 20/266** for the new build and 20/266
for the pre-session HEAD build — the LOWERED *set* is identical, as the v0.20
note predicts (no single fix moves the whole-file count; the HISTOGRAM is the
metric). `EXIT=0`, no `internal error`, no `panicked`, no timeouts. The
first-blocker classes that moved toward the frontier: `negated condition
expression` 8 -> 2, `condition expression` 5 -> 4, `condition operand` 3 -> 2,
`array index` 1 -> 0, `write through a collection reference` 2 -> 1,
`call condition inside a short-circuit chain` 2 -> 1, `call to unknown
function` 69 -> 67. Files whose first blocker advanced now stop at a LATER
wall (`is_empty on unproven receiver` 3 -> 4, `method X on receiver`
19 -> 23, `reborrow ... different name` 17 -> 26 — the last two are the
`&mut`/receiver contracts being *reached* now that the condition layer no
longer refuses first).

## v0.46 — cuda_backend.rs reaches 0 blocked units, and the `contains` shadow set is seeded

`src/cuda_backend.rs` was the smallest frontier (2 blocked units) and both were
one WALL: `used.iter().collect()` over a `BTreeSet`, and the `Vec<&String>`
that the `.iter().map(..).collect::<Vec<_>>().join(", ")` chain then joined.
The file now lowers with **0 blocked units** — the second backend file in the
tree to do so (`vulkan_backend.rs` was the first).

What had to become true (every piece exercised by `t152`):

- **A SET source has no array to index.** `collect_chain_stmt` snapshots the
  KEYS (`assocKeys(src)`, SORTED first for a `BTree` — Rust enumerates a
  `BTreeSet` in key order while the store keeps insertion order) into a temp
  array and bounds the loop by the snapshot's RUNTIME length (`arrayLen`)
  instead of a folded constant.
- **The `param-len arrays` core request is answered, not refused.** An ARRAY
  source whose length cannot be folded (a parameter, or one that GREW through
  `push`/`extend`) snapshots its ELEMENTS (`arrayItems`, an element copy) and
  bounds the loop the same way. `rev`/`skip`/`take` on a runtime bound still
  refuse (no exact arithmetic without a length).
- **`Vec<String>.sort()`** rebuilds the array from a sorted COPY
  (`arrayItems(v).sort()`): JS's default comparator is lexicographic over
  UTF-16, the same order Rust's `Ord` for String gives within the documented
  domain. A Vec of NUMBERS refuses — JS would sort those lexicographically.
- **`CHAIN.collect::<Vec<_>>().join("..")`** in VALUE position: the pipeline
  materializes into a temp with the same accumulator loop a `let` uses, and
  the temp is joined with the loop-composed join.
- **A bare BLOCK statement** (`{ let mut lanes = ..; .. }`) lowers in place:
  no store binding depends on Rust's scope, and its tail is discarded under
  the unit-branch rule (a pure read is dropped, anything impure refuses).
- **A DECLARED result type beats inference** for a collect: `let ls:
  Vec<&String> = lanes.iter().collect()` types the result `String` even when
  the source (`BTreeSet::new()`) has no element type written down.
- **`format!(..)` is a String**, and a range-loop counter is an **integer**
  (its bound is an integer literal): both were typed Unknown, which is what
  hid the element type behind `|t| format!("%{t}")` and `vec![k]`.

And the exactness bug this round had to fix (`t151`), which was PRE-EXISTING and
silent: a Vec of scalars answers `contains` from a parallel assoc set
(`<v>__set`) that only `push`/`extend` maintained. `vec![1, 2, 3].contains(&2)`
printed **false** where rustc prints `true`, and a loop-local `let v = vec![..]`
could answer from the PREVIOUS iteration's keys. Now:

- a `let` SEEDS the set from the array it just stored and CLEARS first
  (`shadow_seed_stmts`), so a re-executed binding starts empty;
- `Vec::new()` clears it too;
- a LITERAL receiver (`vec![1, 2, 3].contains(&x)`) answers through its own
  elements (the OR-equality chain), so it needs no temp at all;
- the same lowering is reachable from the condition/hoisted-operand
  dispatcher, not just from the main value path (`scalar_contains_value`).

Pins: `t151_contains_shadow`, `t152_cuda_set_collect_sort`.

Measured: gate **108/139 -> 110/141 match, 0 FAIL, 31 SKIP** (both new pins
compared against native `rustc` stdout), refusal pins OK, ingress OK, 14
warnings, no new ones; backend first blockers/counts re-measured over all 13
`src/*_backend*.rs`: cuda **2 -> 0 units (LOWERED)**, the other eleven
unchanged (`rust_backend.rs` still stops at `is_ok` on line 528 — a distinct
wall, `str::parse::<iN>()`, which has no JS equivalent and is NOT the class
built here).

### Whole-tree dogfood: baseline vs this build on ONE identical snapshot

`sh2perl/src` is edited by other workers while these numbers are taken, so a
whole-file count belongs to a REVISION. To settle whether this work regressed
anything, both builds were run over the SAME freshly copied snapshot (same
bytes, same mtimes, same file set), the baseline being a clean build of HEAD
`c20acf5` from a `git archive` worktree in `/tmp/base-wt`:

```
                               LOWERED / 266
  baseline (HEAD c20acf5)             0
  this build (v0.45 + v0.46)          1   (cuda_backend.rs)

  files baseline lowered, this refuses:  NONE
  files this build newly lowers:         cuda_backend.rs
  both lower: 0     both refuse: 265
```

So: **no regression, one gain**, measured per file on one snapshot.

Why the earlier revision reported 20/266 and the current one reports 1 — the
obvious suspects, each tested:

- **Not this change.** The baseline built from HEAD scores **0** on the same
  snapshot. Whatever moved the count is upstream of every lowering this work
  added.
- **Not a stale clean-lowering cache**, the explanation the previous revision
  guessed at and did not prove. The frontend keeps an mtime-keyed cache, so
  the test is a touched file: `touch src/ast.rs` and re-run keeps its verdict
  (LOWERED both before and after), i.e. no cached "clean" entry is masking a
  refusal.
- **The tree itself.** Two files changed under the measurement window
  (`src/ir.rs`, `src/parser/words.rs`, both edited by other workers), and the
  snapshot's verdicts differ from the live tree's for exactly that reason. The
  19 files the previous revision lowered now stop on a **demanded sibling
  module** refusing first — the `&mut` argument bound under a different name
  whose readback needs a `let` or statement-position call (`&mut` to `arith`
  inside `ir.rs`). That class is unchanged by this work and is listed in
  `DOGFOOD_BLOCKERS.tsv`.

`DOGFOOD_BLOCKERS.tsv` is regenerated from the run recorded above (265 refused
rows, the snapshot's first blocker per file); class movement stays the metric,
the whole-file count moves with the tree.

## v0.47 — the `&mut` readback reaches `return` and argument positions; the `arith` wall is not a position

The readback contract (v0.41) emitted copy-in / call / copy-out only where the
call WAS the statement's own value: a whole `let` initializer or a
statement-position call. Anywhere else a `&mut` argument bound under a
different name refused, because the callee's writes would have vanished.

`call_mut_readback` now returns the call's own result temp instead of an
assignment, and a new `mut_readback_hoist` queues the whole sequence on the
`pending` channel, which every statement lowering flushes BEFORE the statement
that reads the temp. Two more positions are exact that way:

- **a `return` value** — `return bump(&mut n, &mut lines);` runs the copies and
then returns the call's result. Nothing else in the statement evaluates, so
the hoist is Rust's order.
- **an argument of another call** — `show(9, bump(&mut n, &mut lines))` hoists
the readback ahead of `show`. Exactness needs Rust's left-to-right argument
order to be unobservable, so every SIBLING argument must be a total, pure read
(`total_pure_cond`: no call, no effect, no panicking index form) AND must not
mention a name the readback writes (`expr_mentions_any`, a deliberately
conservative walk). `pair(n, bump(&mut n))` therefore still REFUSES: rustc
reads `n` (5) before the bump, a hoist would pass 6.

Two exactness holes this closed, both now REFUSING rather than guessing:

- **a type gate on the copied value.** The copies are NAME-keyed, so they are
exact only for a scalar, a `Vec<scalar>` and a `Set<scalar>`; a
`BTreeMap`/struct/enum bound under a different name was riding the scalar
default (a silently wrong copy). It refuses in `call_mut_readback` with the
message the argument site already had (`t156`).
- **the call's own argument hoists** were flushed AFTER the call that reads
their temp (a computed collection argument is bound under a temp NAME).
`call_mut_readback` now splits them out of `pending` and emits them before the
call.

Pins (compared against native `rustc` stdout): `t153_mut_readback_positions`
(return + argument position, `u32` / `Vec<String>` / `BTreeSet<String>`,
repeat calls, `contains`), plus refusal pins `t154` (impure sibling), `t155`
(sibling reads the mutated name), `t156` (the Map gate).

Measured: gate **110/141 -> 111/145 match, 0 FAIL, 34 SKIP** (34 refusal pins:
the 31 previous ones plus the three new; every SKIP backed by a refusal pin),
refusal pins OK, ingress OK, 14 warnings (unchanged); `cuda_backend.rs` still
**0 blocked units**.

### Whole-tree: this work moved no file, and the `arith` class was misdiagnosed

Same frozen snapshot as the recorded table (266 `.rs`), previous build vs this
build, so the file set, bytes and mtimes are identical:

```
                        LOWERED / 266   verdict changes   first-blocker changes
  previous build (v0.46)      1                -                   -
  this build (v0.47)          1                0                   0
```

Every file keeps its exact verdict and its exact first-blocker string. That is
the honest result: no file in this tree was FIRST blocked by a `return`- or
argument-position readback.

And the class this work was asked to take on is not a position class at all.
22 files' first blocker is "`&mut` argument to `arith` bound under a different
name ... readback cannot be emitted (line 363)" — line 363 of
`cuda_backend.rs`, reached through a demanded module. The cause is a NAME
COLLISION in the whole-crate splice: `cuda_backend.rs` declares
`fn arith(e, ext_idx, arr_idx, tmp, used, out, mask_fast)` and
`vulkan_backend.rs` declares a two-parameter `fn arith`; the registry keeps the
FIRST registration, so cuda's `&mut tmp` lands at an index vulkan's signature
does not have, and the argument site refuses.

Disproof is a one-line edit to a COPY of that snapshot: move
`pub mod cuda_backend;` above `pub mod vulkan_backend;` in `lib.rs` and nothing
else. `lib.rs` then goes 2 blocked units -> 0, and `variable_analysis.rs` and
`transforms/sub.rs` LOWER (their first blocker disappears). The message names
a position it is not about — so the v0.46 reading of it as a position class is
refuted by measurement.

Adopting that declaration order would be a GUESS: exactly one `arith` body is
registered and emitted, so the other module's calls would dispatch to the wrong
function (LOWERED here means "emits an A1 module", not "no name collisions").
The exact fix is per-module fn IDENTITY — mangled names for spliced module
functions plus a rewrite of that module's own call sites — i.e. the resolver
`DOGFOOD_BLOCKERS.tsv` already lists. That, not another position, is what
these 22 files need.

## v0.48 — per-module function identity: the `arith` collision becomes two real functions

v0.47 established that the class first-blocking 22 files was NOT a call position
but a NAME COLLISION: `cuda_backend.rs` declares
`fn arith(e, ext_idx, arr_idx, tmp, used, out, mask_fast)` and
`vulkan_backend.rs` declares a two-parameter `fn arith`, and the registry kept
the FIRST registration — so cuda's `&mut tmp` was checked against vulkan's
parameter list, found no slot at that index, and refused. Reordering the
`pub mod` lines in `lib.rs` made everything lower, and was rejected as a guess:
one `arith` body would have served two different signatures.

v0.48 gives every free fn its MODULE-QUALIFIED identity instead.

- **Provenance.** `expand_crate` returns `FlatItem { mod_path, item }`,
  recursive through `mod x;` and (via `flatten_items`) through inline
  `mod x { .. }`, so every spliced item knows the module it was declared in.
  A leaf entry that lives inside a crate is itself a module
  (`render_ext_estree::handlers::argv`); a source with NO crate root is its own
  crate, so its module path is empty and `crate::x` means its own `mod x`.
- **Identity.** `fn_identity(mod_path, base)` is `base` at the crate root and
  `__m__<module>__<base>` inside a module; it is what the definition is
  REGISTERED and EMITTED under, and `mod_fns`/`fns_by_base` record
  `(module, name) -> identity` and `name -> every identity declaring it`.
  Inherent impl methods keep the `Type_method` mangling (a method is owned by
  its TYPE). Hoisted nested fns carry their parent identity as prefix, so they
  cannot collide across modules either. Demand-pulled functions get their
  file's module path, so a pull is not a second unqualified registration.
- **Resolution.** `resolve_fn_path` runs with `cx.cur_mod` set for the body
  being lowered (a `ModScope` guard restores it even on a refusal panic):
  the CURRENT module's own declaration first (Rust's item lookup), then a
  `use` binding (`use crate::x::f;` and `use super::x::f as g;` are recorded
  per module — the item pass drops `use`, but it is how a bare name denotes
  another module's item), then a SINGLE unambiguous declaration anywhere (the
  splice's flattening; a glob import cannot be resolved exactly). A name that
  two modules declare and the current module does not own REFUSES with the
  candidates named — never `first registration wins`.
- **Qualified paths** resolve through the module table in Rust's order:
  `crate`/`self`/`super` prefixes are resolved, and a bare prefix can name a
  child of the current module or a crate-root module. A qualified path that
  names no module item is NOT resolved by its last segment any more
  ("`crate::shir::f` means the `shir` module's `f`"): with per-module identity
  a namesake elsewhere is a different function, so picking one by spelling
  would be a silent miscompile. It refuses as an unknown function.

Pins, both compared against native `rustc` stdout:

- `t157_module_fn_identity` — three modules declare `arith` with different
  signatures (3 params with two `&mut`, 2 params, 1 `&str`). It pins each
  module's OWN bare call (including the `&mut` copy-in/copy-out readback in
  `wide::run`), a qualified call into a sibling module with a readback, a
  `use ... as` binding, recursion in two modules with different bodies, and
  calls from the crate root into all three. Byte-for-byte equal:
  `a 105 2 1 / b 42 / wide 102 41 1 / ... / f 3 200 / ...`
- `t158_module_fn_ambiguous_refuse` — a bare `dup` two modules declare, called
  from a scope that owns neither: REFUSES, naming both declarations.

Measured: gate **111/145 -> 112/147 match, 0 FAIL, 35 SKIP** (35 refusal pins;
refusal pins OK, ingress OK). The real `src/cuda_backend.rs` now emits BOTH
`__m__cuda_backend__arith` and `__m__vulkan_backend__arith`, with 24 calls to
the first and 9 to the second inside the same module — each body's calls reach
its own signature.

### Whole-tree: 1 -> 54 lowered, no regression, the class gone

Same frozen snapshot (266 `.rs`), before = the v0.47 build, after = this one:

```
                          LOWERED / 266   refused
  before (v0.47)                1            265
  after  (v0.48)               54            212

  files lowered before, refused after:  NONE
  files newly lowered:                  53
  both lower: 1 (cuda_backend.rs)   both refuse: 212
```

Required targets, verified individually on that snapshot with no edit to the
tree: `lib.rs` **2 blocked units -> 0**, `variable_analysis.rs` LOWERED,
`transforms/sub.rs` LOWERED — and the same 22 files that carried the `arith`
first blocker now lower.

First-blocker class movement over all 266 files:

```
  `&mut` argument to `arith` ... readback cannot be emitted   20 -> 0
  call to unknown function (a name the flattening could not place)  67 -> 18
  reborrow into `X`'s parameter (the largest remaining wall)   26 -> 27
  NEW message class introduced by this change                   0 -> 1
```

The one new message class is the explicit ambiguity refusal, and it fires in
the file that previously refused at the SAME site as "call to unknown function
`census`" (`shir_passes/list_profile/mod.rs`): a better diagnosis of an
already-blocked call, not a new wall. Every other remaining first blocker is a
pre-existing refusal kind; files like `pipeline_native/capabilities/fileops.rs`
moved from "unknown function" to a DEEPER construct in the same file
("pattern kind"), which is what resolving the call bought them.

Method note, because it decides how much the numbers mean: the before run
reused the clean-lowering verdict cache the previous build had filled, while
the after run cleared `/tmp/rust-frontend-clean-cache.json` so every gated
module's splice verdict was recomputed by the new binary. Per-file verdicts are
computed fresh in both runs; the cache only decides which modules JOIN the
splice, so the verdict delta (1 -> 54) is not a cache artifact — re-running five
newly-lowered files with the warm cache reproduces LOWERED.

LIMITATION reconfirmed while pinning recursion: a function parameter is a
store NAME, so a recursive call clobbers the caller's copy of it (the
documented "params share the global store" rule). `t157` therefore reads the
recursive CALL's result, not a parameter, after the call — the pin tests name
resolution, not that pre-existing limitation. A cosmetic wart too: a refusal
about a module fn quotes its identity (`__m__transforms__arith_forms__...`)
rather than `module::name`.

## v0.49 — the reborrow: a `&mut` passed on is the caller's location

A `&mut` parameter handed to a callee that also takes `&mut` — `bump(n)` inside
`fn twice(n: &mut i64)` — is a REBORROW (Rust auto-reborrows); the callee's
writes belong to the caller's `n`. The store keys ONE location per NAME, so the
callee's slot `p` was a different location and v0.41 refused unless the names
matched. Worse, a bare COLLECTION argument never reached that refusal: the
collection shortcut ("an array argument travels as its store NAME") ran first,
and a `&mut` parameter never binds its positional, so the callee read nothing
at all. Both are now one rule, decided before the shortcut:

- `mut_arg_src` recognises the two shapes that bind a caller LOCATION: an
explicit `&mut x` (and `&mut *p`, unwrapped to `p` — the deref is erased) and a
bare `p` in a `&mut` parameter position.
- `call_mut_readback` copies for both: **copy-in** (callee's slot <- caller),
the call, **copy-out** (caller <- callee's slot). That is the v0.41 rule, and it
is exact because Rust's borrow rules forbid the caller observing the variable
while the borrow is live. Recursion and transitive chains need no extra rule:
each level's copy-out feeds the next level's copy-in (`t160`, `t161`).
- The POSITIONAL of a reborrowed parameter is the callee's own slot
(`slot_value`). A `&mut` parameter is never bound from its positional, and
passing the caller's name there was the silent-drop bug above.
- `mut_rw` is now `Option<callee identity>` instead of a bool: a NESTED call
can no longer inherit the permission to skip the copies.
- The readback exists where the v0.41/v0.47 machinery exists — a whole `let`
initializer, a statement-position call, a `return` value, a total-pure
argument position — plus one addition: the RHS of `|=` / `&=` on a proven
bool (`c |= stmt(st)`, the transform passes' whole shape) is hoisted ahead of
its temp. Refuses if the RHS reborrows the assigned variable.

### Locations, and the two shapes that do not have one

The copy is exact only where the argument NAMES a location.

* a STORE location (a parameter, a `let`): a scalar, `Vec<scalar>`, `Set<scalar>`
  copy by name; a RECORD copies with `setVar` (an `Assign` would String()-coerce
  the object away) and therefore aliases the same JS object (`t164`).
* a HANDLE (`cx.elems`: a loop element, a match-bound field): there is no store
  slot, so `pn == an` is NOT the same location and the copy-in is always
  emitted, from the ELEMENT EXPRESSION. A record element is a JS object, so
  the copy-in aliases it and no copy-out is needed — a whole-value write
  through the parameter (`*p = ..`) does not lower at all ("write through a
  `&mut` collection reference").
* anything else REFUSES, loudly and specifically:
  * a Map parameter (`t162`) — an assoc store keyed by name has no copy the
    handle protocol would honour;
  * a SCALAR loop element (`t165`) — the loop COPIES the element into a store
    slot, so a write through the callee lands where nothing reads it. Measured
    before the refusal: `for x in v.iter_mut() { inc(x) }` printed `1 2` where
    `rustc` prints `2 3`. That is a silent miscompile, so the shape refuses.

Pins (all printed lines compared byte-for-byte with native `rustc`):

- `t135` (converted from a refusal pin: the shape it pinned now lowers),
  `t159` (scalar + `Vec<String>` reborrow, two calls, write visible after
  return), `t160` (two-level transitive, scalar and Vec), `t161` (mutual
  recursion: `ping`/`pong` reborrow into each other at every depth; `v 46`,
  `w 42`), `t164` (record through a store location: `5 7`).
- `t162` (Map reborrow refuses), `t165` (scalar loop element refuses).

Measured: gate **112/147 -> 117/153 match, 0 FAIL, 36 SKIP** (refusal pins OK,
ingress OK).

### Whole-tree: the reborrow class 27 -> 13, and LOWERED did NOT rise

Same frozen snapshot (266 `.rs`), both runs with a COLD clean-lowering cache:

```
                       LOWERED / 266
  before (v0.48)             54
  after  (v0.49)             54

  lowered before, refused after:  NONE
  newly lowered:                  NONE

  first-blocker class                       v0.48  v0.49
  reborrow ...                                27     13
  method `X` on receiver                       26     28
  call to unknown function                     18     17
  method on interior-mutable receiver          10     10
  method on array receiver                      9      9
  expression kind `X`                           7      8
  for-loop iterator (non-range)                 -      7
```

Stated plainly because it is the number the census exists for: **the reborrow
wall is halved but no file crossed the finish line.** The other 14 files did
not fail for a new reason — they now stop at a wall that was always behind the
reborrow (receiver methods, for-loop iterators, `expr` kinds, `array index`,
`write through a `&mut` collection reference`), which is why the method and
iterator classes each grew by exactly the files that moved on. Both backends
`src/cuda_backend.rs` and `src/vulkan_backend.rs` still lower.

The 13 remaining reborrow rows, accounted for one by one: 7 are POSITION
refusals (a reborrow in a match-arm body or an operand, where the copies cannot
be hoisted: `estree.rs`, `transforms/arith_forms.rs` [also `&mut Vec<IrStmt>`, a
Vec of records whose copy would drop a `push`], `transforms/bc_float_clean.rs`
[likewise], `transforms/const_str_cmp_fold.rs`, `transforms/seq_range_for.rs`,
`transforms/split_set.rs`, `transforms/string_accumulator.rs`); 4 are SCALAR
`for`-loop elements (`transforms/const_capture_fold.rs`, `transforms/grep_o.rs`,
`transforms/ternary_desugar.rs`, `transforms/test_simplification.rs`); 2 are
non-record element handles (`shir_passes/strip.rs`,
`transforms/isolate_accumulate.rs`).

What a rise would need is NOT more reborrow: it is (a) a writable ELEMENT place
so a scalar loop element can carry a write back, and (b) `&mut Vec<record>`
readback, which is exact only if the callee cannot `push` (a Vec copy is an
element copy, so an append would vanish). Both are new features with their own
proofs, and inventing them to raise a count would be the guess this project
refuses.

## v0.50 — four proofs made exact, and the first file across the line

v0.49 halved the reborrow wall and moved no file; v0.50 adds no construct at
all. It closes four places where the frontend HAD the fact and threw it away,
and the cheapest blocked file in the snapshot —
`pipeline_native/capabilities/unset.rs`, 53 lines, one `emit` — was blocked by
exactly that:

- **a qualified call's return type.** `infer_ty` consulted `cx.fn_rets` only
  under `if let Some(id) = single_path(p2)`, i.e. a SINGLE-SEGMENT path. Every
  `crate::ir::grep_lit_str(w)` / `super::x::f(w)` therefore typed as `Unknown`
  however exactly the callee resolved. `resolve_fn_path` has been per-module
  exact since v0.48, and the CALL lowering already used it; only the type
  query did not. A qualified call now carries its declared Ty exactly like a
  bare one.
- **`let x = f()?;` binds the INNER type.** Under the store's `None` = `""`
  convention `Some(v)` IS `v`, and `?` has already turned `None` into an early
  return, so the binding's Ty is the Option's inner type. Both `let` paths
  that handle `?` hard-coded `Ty::Unknown`. Without it `name.starts_with('-')`
  — a table entry that only needs a proven `str` — refused for want of a proof
  that was one `?` away.
- **`?` propagates by RETURNING inside a function.** The dedicated
  `let x = expr?;` path emitted `Exit`, the whole-process exit, for the `None`
  case — even inside a function whose caller expects the `None` marker. Found
  by the pin rather than by the census: `t168` printed NOTHING where rustc
  printed the `None` arm. Inside a function it now emits `Return ""` like the
  generic `try_prop` path; at the top level it stays `Exit`.
- **the `use`-binding pass runs again AFTER the demand pulls.** A `use` that
  names a declaration in a module the harvest GATED OUT can only bind once
  that module is pulled. `shir_passes/list_profile/mod.rs` does
  `pub use census::{.., census}` and `shir_passes::scoped_hoist` also declares
  `census`, so before the second pass the bare `census(prog)` was a v0.48
  ambiguity refusal naming both candidates; now the binding exists and the
  call resolves to `list_profile::census`.

Pins (every printed line compared byte-for-byte with native `rustc`):

- `t166_qualified_call_ret_ty.rs` — `let n = words::lit(e)?;` then
  `n.starts_with('-')`, three calls covering `Some(true)`, `Some(false)` and
  `None`: `a true` / `b false` / `c none`.
- `t167_use_binding_beats_ambiguity.rs` — two modules declare `census`, one
  `pub use self::census::census`; the bound call and the qualified namesake
  print `6 105`, i.e. each reached its OWN function. (The tree spells the path
  `census::{..}` — that crate is edition 2015, where a bare first segment is
  the current module; `self::` is the same resolution and compiles under
  today's rustc.)
- `t168_try_in_loop_returns.rs` — `?` inside a `for` loop plus a `return None`
  mid-loop: `a x,y` and `b none`. This is the pin that caught the `Exit` bug;
  before the fix the JS printed nothing at all.

Measured: gate **117/153 -> 120/156 match, 0 FAIL, 36 SKIP** (refusal pins OK,
ingress OK). No refusal was weakened: a bare name with two declarations and NO
`use` binding still refuses with both candidates named, the reborrow refusals
are untouched, and nothing here makes an unproven receiver look proven — the
type comes from the callee's own declared return type and from `?`'s own
guarantee.

### Whole-tree: 54 -> 55, the first file across

Same frozen snapshot (266 `.rs`), both runs with a COLD clean-lowering cache:

```
                        LOWERED / 266
  before (v0.49)             54
  after  (v0.50)             55

  lowered before, refused after:  NONE
  newly lowered:                  pipeline_native/capabilities/unset.rs
                                  (v0.49 blocker: method `starts_with` on receiver)

  first-blocker class                       v0.49  v0.50
  method `X` on receiver                       47     45
  call to unknown function                     17     17
  reborrow ...                                 13     13
  expression kind `X`                           9      9
  for-loop iterator (non-range)                 7      7
  tuple-struct pattern                          6      6
  condition expression                          4      4
  split on a non-string receiver                4      4
```

Two first-blocker TEXTS disappeared and none appeared: the `census` ambiguity
refusal (now a binding) and `method `starts_with` on receiver` (now a proven
prefix test). Three files moved, each onto a wall the frontend already refused
elsewhere — no new class:

```
  pipeline_native/capabilities/unset.rs
      method `starts_with` on receiver  ->  LOWERED
  shir_passes/list_profile/mod.rs
      `census` ambiguity                ->  combinator closure with a statement body
  pipeline_native/capabilities/sort.rs
      method `chars` on receiver        ->  irrefutable match arm before later arms
                                            (a text two files already carried in
                                             v0.48 and v0.49 alike)
```

`src/cuda_backend.rs` and `src/vulkan_backend.rs` still lower. The 13 reborrow
sites are byte-identical to v0.49 and named one by one in
`DOGFOOD_BLOCKERS.tsv` (7 POSITION, 4 scalar `for`-loop element, 2 non-record
element handle).

What each remaining class costs, plainly:

- **reborrow, 13** — 7 POSITION refusals need the copy-in/copy-out hoisted to
  statement position (a real lowering feature, and two of them reborrow
  `&mut Vec<IrStmt>`, where a Vec copy would drop the callee's `push`
  outright); 4 scalar `for`-loop elements need a writable ELEMENT place
  (without one the write lands where nothing reads it — a measured silent
  miscompile, `1 2` against rustc's `2 3`); 2 are non-record element handles.
- **method on receiver, 45** — one semantics decision per method. The
  PROOF-shaped ones (`starts_with`, `ends_with`, `chars`, ...) can fall one at
  a time as type provenance improves; the rest (`.as_mut`, `.ok_or_else`,
  `.expect`) need runtime semantics sh2perl does not define, so they are
  refused rather than guessed.
- **call to unknown function, 17** — a call into a module the harvest gated
  out that no pull reached, or a path naming a trait/assoc item.
- **for-loop iterator, 7 / expression kind, 9** — `.chain`/`.skip`/`.peekable`
  and `match` in expression position; each is its own lowering.
- **tuple-struct pattern 6, condition expression 4, split-on-non-string 4** —
  small, distinct, and each needs a proof the frontend does not yet have.

`unset.rs` has no `main`, so it has no runtime pin of its own: its lowering
rests on the semantics `t166` and `t168` pin (the `?` payload type, the prefix
test, and `?`-in-a-function returning rather than exiting). Stated because a
census count is a verdict on lowering, not a proof of behaviour.

### v0.51 — a match-arm body is a statement position (reborrow class 13 -> 10)

v0.50 closed four proofs and moved one file; the reborrow class stayed at 13.
v0.51 converts ONE reborrow shape: **a match-arm body is a statement
position.** The arm already owns a statement list (`then`: the pattern's
bindings, then the guard, then the body) that runs before the arm's value, and
the pattern's bindings are in scope inside it — so the copy-in / call /
copy-out sequence is hoisted INTO the arm and the call's result temp becomes
the arm's value. That is the shape the census named in
`IrStmt::Redirect { inner, .. } => transform(inner)` and
`IrStmt::Assign { expr, .. } => transform_expr_stmt(expr)`.

Two exactness rules came out of building it, both measured:

- the hoist is emitted for the VAR and RET arm targets only. The UNIT target
  already lowers its body as a statement and emits its own readback; running
  both emitted the call **twice** (a `Vec` push inside an arm reported length
  4 where rustc prints 3).
- the copy-out must carry a callee's `push`. `t170` pins exactly that:
  `3 3 9` (length inside the callee, length at the caller, the pushed element)
  — a readback that copied elements without the append prints `2 2`.

Pins (printed output compared byte-for-byte with native `rustc`):

- `t169_arm_body_reborrow.rs` — `S::A { c } => peek(c)`: the arm body IS the
  call, the argument is an enum-payload FIELD (a handle), so the copy-in fills
  the callee's slot from the field expression. Prints `5`; an empty slot
  reads 0.
- `t170_arm_body_vec_push.rs` — the `&mut Vec<...>` push through a reborrow
  (`out` -> parameter `v`) at an arm body: `3 3 9`.
- `t171_reborrow_arg_position_refuse.rs` — the widening does NOT reach
  argument positions: `println!("{}", go(&mut a))` still refuses, naming the
  callee, the parameter and the position. (Refusal pin.)

Measured: gate **120/156 -> 122/159 match, 0 FAIL, 37 SKIP** (refusal pins OK,
ingress OK).

#### Whole-tree: reborrow 13 -> 10, LOWERED held at 55

Same frozen snapshot (266 `.rs`), cold cache on both sides:

```
                        v0.50   v0.51
  LOWERED / 266            55      55
  refused                 211     211
  lowered before, refused after: NONE
  newly lowered:                 NONE

  reborrow first-blockers   13      10
  for-loop iterator          7       8     (moved-on files)
  `&mut` of a non-variable   3       4     (moved-on files)
  every other class        unchanged
```

The three converted sites now stop at a wall the frontend already had:
`transforms/const_str_cmp_fold.rs` -> `for-loop pattern (destructuring not
supported)`, `transforms/seq_range_for.rs` -> `for-loop iterator`,
`transforms/split_set.rs` -> ``&mut` of a non-variable`. The first of those is
the one first-blocker TEXT that appears for the first time in this
measurement; it is a PRE-EXISTING refusal the file only now reaches, not a
wall v0.51 added. `src/cuda_backend.rs` and `src/vulkan_backend.rs` still
lower.

#### What each remaining reborrow site still costs (10)

- **POSITION, 3** — `estree.rs` refuses inside a closure body handed to
  `visit_exprs` (a closure with a statement body is its own wall, so there is
  no statement list to hoist into); `transforms/string_accumulator.rs`
  reborrows `refused` from a shape whose statements are not a lowerable list
  where the value is consumed.
- **an ENUM-PAYLOAD `Vec<...>` bound under a different name, 2** —
  `transforms/arith_forms.rs` and `transforms/bc_float_clean.rs` reborrow
  `inner`, a `Vec` payload of `IrStmt`. `IrStmt` is declared in a module the
  harvest gates out, so the payload type is Unknown, and no exact name-keyed
  copy exists for it: the runtime's `setArray` SPLICES the argument's elements
  into the existing array, so a copy-in/copy-out pair would double-count
  elements. A Vec copy is only pinned for `Vec<scalar>` (`t159`); the
  `&mut Vec<...>` push-through-reborrow is exact only in the same-name and
  store-location cases (`t159`, `t170`). Making these two exact needs either
  the payload type (a cross-module enum table) or a replace-not-splice runtime
  member.
- **a scalar or unproven `for`-loop element, 4** —
  `transforms/const_capture_fold.rs`, `transforms/grep_o.rs`,
  `transforms/ternary_desugar.rs`, `transforms/test_simplification.rs`. The
  loop copies the element into a store slot, so a write through the callee
  lands where nothing reads it (measured silent miscompile: `1 2` where rustc
  prints `2 3`). Carrying it back needs an ELEMENT WRITE, which is its own
  wall in this frontend (`assignment target (only plain variables are
  supported)`), so the refusal stays.
- **a loop element that is a handle but with an unprovable type, 2** —
  `shir_passes/strip.rs`, `transforms/isolate_accumulate.rs`. Aliasing (the
  only exact model for a handle) is sound only when the value is an object; a
  scalar element aliased that way would silently lose the write, so the type
  must be proven a record/enum/tuple/array before this can lower.

### v0.52 — the element-type proof (reborrow class 10 -> 5)

The largest remaining reborrow family was a `for`-loop element whose OWN type
this frontend cannot prove: the loop copies the element into a store slot with
no way to write back, so a reborrow of it refused. But the type is provable
somewhere else — **the callee's declared parameter type**. Rust rejected the
call unless the argument's type matched it, so at the call site that signature
IS the element's type. v0.52 uses that proof:

- every fn identity now records its parameter types (`fn_param_tys`), and
  `callee_param_ty(callee, i, cx)` resolves them at the reborrow.
- when that proven type is a **record, enum or tuple**, the store value IS the
  JS object, so the reborrow ALIASES the collection's own element: the loop
  element becomes a HANDLE (copy-in from the element expression, no copy-out),
  and a callee's field writes land on the caller's element. A whole-value write
  through the parameter still refuses, exactly as before.
- a handle whose own type was unproven takes the proven type, so the exactness
  gate can accept it on evidence instead of a guess.
- **arrays are excluded on purpose.** A nested `Vec<..>` element is a native
  JS array; `setVar` cannot carry it by reference and `setArray` splices, so
  aliasing loses the callee's `push` — measured: rustc `5`, JS `0`. Array
  elements keep refusing (`t174`), and so does a `&mut Vec<record>` bound under
  a different name (`t175`): there is no exact Vec copy either.

Pins (printed output byte-for-byte with native `rustc`):

- `t172_element_type_proof.rs` — the alias `type C = Ctr` hides the element
  type (the same situation as a `Vec<..>` payload of a gated-out type), the
  callee's `&mut Ctr` recovers it, and the sum of both records prints `12`; a
  store copy would read `""` and print 0.
- `t173_element_type_proof_recursive.rs` — the same element reborrowed
  RECURSIVELY (`deep(c, 3)`): `4`.
- `t174_vec_element_refuse.rs` / `t175_vec_reborrow_other_name_refuse.rs` —
  refusal pins for the two shapes left refusing at this boundary.

Measured: gate **122/159 -> 124/163 match, 0 FAIL, 39 SKIP** (refusal pins OK,
ingress OK).

#### Whole-tree: reborrow 10 -> 5, LOWERED held at 55

```
                        v0.51   v0.52
  LOWERED / 266            55      55
  refused                 211     211
  lowered before, refused after: NONE
  newly lowered:                 NONE

  reborrow first-blockers   10       5
  write through a &mut coll. 3       5     (moved-on files)
  binary operator in arith.  7       8     (moved-on file)
  every other class        unchanged
```

Five sites converted (`grep_o`, `test_simplification`, `const_capture_fold`,
`ternary_desugar`, `strip.rs`), each now stopped by a wall the frontend already
had: `write through a `&mut` collection reference` (2), `binary operator in
arithmetic`, `irrefutable match arm before later arms`, `call to unknown
function `std::mem::take``. Two first-blocker TEXTS are new to that position
and both are PRE-EXISTING refusals a moved-on file merely now reaches: the
`call to unknown function` family (new callee path) and the
`bound under a different name where no exact location copy exists` reborrow
message that `arith_forms`/`bc_float_clean` already carried —
`isolate_accumulate` now reaches it at its second site (its loop element
converted, its `&mut Vec` parameter did not). No refusal was added or widened.

#### What each remaining reborrow site still costs (5)

- **POSITION, 2** — `estree.rs` refuses inside the closure body handed to
  `visit_exprs` (a closure with a statement body is its own wall, so there is
  no statement list to hoist into); `transforms/string_accumulator.rs`
  reborrows `refused` in the nested `walk` helper's match arm and is still
  stopped at the position check. Converting either needs the closure/nested-fn
  lowering to expose a statement list, not a new permission.
- **an UNPROVEN `Vec<..>` PARAMETER bound under a different name, 3** —
  `transforms/arith_forms.rs` and `transforms/bc_float_clean.rs` (`inner`, an
  enum-payload `Vec`), `transforms/isolate_accumulate.rs` (`recurse_body`, the
  same shape from a pattern-bound field). Two independent gaps: the payload
  type lives in a module the harvest gates out (so the copy cannot be typed),
  and even with a type there is no exact array primitive — `setVar` drops a
  native array and `setArray` splices, which is the measured rustc `5` versus
  JS `0` that `t174` pins. An exact conversion needs a replace-not-splice
  runtime member (or an element-identity-aware copy), not a relaxed check.

## Gate

`make test` = refusal pins + ingress acceptance (`debashc
--shir-in-estree` accepts the emitted A1) + the executed-stdout oracle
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
