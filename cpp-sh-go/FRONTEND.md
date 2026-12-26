# cpp-sh-go frontend (dir: /home/llm/sh2loop/frontends/cpp-sh-go)

C++14 source -> A1 shIR JSON — **the C++-only surface over the shared
C lowering** (CPP_PLAN.md: one runtime, two grammars, one shared
lowering; include but never modify).

Workspace-side dir; no git worktree. The "scope" is this dir +
harness/* (shared test infra).

## The split (CPP_PLAN §3)

- `parser.go` — **tree-sitter-cpp IS the parser**: the whole file
  parses (GLR error tolerance), and a whitelist walker REFUSES any
  NAMED node outside the expressible set (node-level refusal,
  REFUSE > GUESS — `template_declaration`, `class_specifier`,
  `qualified_identifier`, `reference_declarator`, `placeholder_type_specifier`,
  `try_statement`, `->`, syntax errors — with kind + line).
- `main.go` — the C++-only surface: a tokenizer demoted to C-text
  reconstruction for clib (string/char/comment/preprocessor-safe), and
  a bounded DESUGAR onto C:
  - `bool`/`true`/`false`/`nullptr` → `int`/`1`/`0`/`0`
  - `new T[N]`/`new T` → `malloc(N * sizeof(T))`/`malloc(sizeof(T))`
  - `delete[] p`/`delete p` → `free(p)`
  - `stripSwitchDefaultBreak` — a switch's default arm trailing
    `break` is dropped from the token stream before clib sees it.
    UPDATE 2026-08-23: clib now strips the default arm's breaks itself
    (c-sh-go v5.4), so both paths agree byte-for-byte; the token-level
    strip stays as harmless belt-and-braces.
- The shared lowering is **c-sh-go's `clib` package, imported as a Go
  module — never modified here.** Extensions to C-owned behavior go
  through `c-requests/` (see the channel at the workspace root).
- Emit is `clib.Shir` — the A1 JSON is byte-equivalent to the C
  frontend's on the expressible subset (the oracle).

The wasm packaging (CPP_PLAN §2: a self-contained tree-sitter wasm
binary for browser C/C++ source support) stays deferred; this is the
native Go + cgo tree-sitter adoption (CPP_PLAN Session 1 shape).

## v0.1 subset (REFUSE > GUESS)

Expressible (each pinned by a testdata_cpp/*.cc entry):
- everything c-sh-go proves (printf, int/char arith, if/while/for,
  functions, structs, pointers, malloc/free…) — `//` and `/* */`
  comments included
- `bool`/`true`/`false`/`nullptr`
- `new T[N]` / `new T` (heap) and `delete[] p` / `delete p`

Refused loudly (testdata_cpp/*_refuse.cc — the emit must FAIL):
templates, classes (use `struct` for data-only), `std::`/`::`,
`->`, exceptions, `auto`, `constexpr`, coroutines/concepts (C++20),
references `int&`, `new` with constructor args or pointer types,
`delete` of a non-identifier.

## Parse-only mode (full C++ syntax, no lowering)

`cpp-sh-go --parse <file.cc>` runs tree-sitter-cpp over the whole file
and reports the first syntax error or missing token. It does NOT apply
the lowering whitelist: full C++ files (classes, templates, namespaces,
exceptions, STL) can parse even though `--shir` refuses them.

Raw C++ needs macro expansion first. Qt/KDE statement macros
(`Q_UNUSED(x)`, `Q_GLOBAL_STATIC(...)`, `Q_OBJECT`) have no trailing
semicolon, so raw tree-sitter reports missing `;`. Use:

```
cpp-sh-go --parse --preprocess --compiler g++ \
  --cpp-flag=<define/include/flag>... <file.cc>
```

This runs `g++ -E -x c++ <flags> <file>`, keeps the preprocessed lines
from `<file>` only (drops system headers), and parses them. Flags come
from the build (`compile_commands.json` or `build.ninja` DEFINES,
INCLUDES, and `-std=`).

Measured on the KDE `inventory/sources/src` tree:
- Raw `--parse` (no preprocessor): 2241/4230 `.cpp` passed.
- Preprocessed `--parse` with `build.ninja` flags, sample of 4 files per
  framework (37 groups): 139/143 passed. The 4 failures: 3 tree-sitter
  grammar gaps (`.*` pointer-to-member call, `[[deprecated]]` in a
  template parameter, `new char *[N]`) and 1 missing private header in
  the build flags.

## C++ source emitter and Fil-C transform

`cpp-sh-go --emit-cpp <file.cc>` parses full C++ with tree-sitter-cpp (the
same parser as `--parse`) and emits C++ source text. Untouched source bytes
are emitted verbatim, so comments, preprocessor lines and formatting stay
intact. Use `--emit-cpp --preprocess --compiler g++ --cpp-flag=... <file.cc>`
for files that need macro expansion, like `--parse --preprocess`.

The emitter applies the safe Fil-C local pointer transform: when a
pointer-sized integer local holds a pointer cast and every use of that local
is a cast back to a pointer, the declaration becomes `void *` (or
`const void *` for a const pointee) and the integer cast is removed. Example:

```cpp
uintptr_t addr = (uintptr_t) p;   // becomes:  void * addr = p;
int *q = (int *) addr;            // unchanged
```

The transform refuses when the integer is used in arithmetic, comparison,
calls, returns, tagged pointer math, or any other way.

The emitter also rewrites safe **local tagged pointer** variables. A
pointer-sized integer local that holds a pointer with tag bits becomes
`void *`, and its tag math becomes the Fil-C `<stdfil.h>` helpers:

```cpp
uintptr_t d = reinterpret_cast<uintptr_t>(p) | uintptr_t(1u);
if ((d & uintptr_t(1u)) == uintptr_t(1u)) {
    int *q = reinterpret_cast<int *>(d & ~uintptr_t(1u));
}
// becomes:
void * d = zorptr(p, static_cast<unsigned long>(uintptr_t(1u)));
if (((reinterpret_cast<uintptr_t>(d) & static_cast<unsigned long>(uintptr_t(1u)))) == uintptr_t(1u)) {
    int *q = reinterpret_cast<int *>(zandptr(d, static_cast<unsigned long>(~uintptr_t(1u))));
}
```

Supported local forms: `quintptr`/`uintptr_t` etc. initialized or assigned from
a pointer cast, optionally `|`, `&` or `^` with tag bits; pointer casts after
an `&` mask; tag tests in comparisons (`==`, `!=`, `<`, `>`, `<=`, `>=`),
conditions, `!`, `&&`, `||`; `|=`, `&=`, `^=` compound updates of the tag;
constant `+`/`-` tag offsets (`d = (uintptr_t)p + N`, `d += N`, `d -= N`,
rewritten to `zmkptr`); and null checks (`!d`, `d == nullptr`, `d == 0`). The
pointer source must be a pointer-typed local or parameter in the same
function. A const-pointee source is wrapped with
`const_cast<void *>(static_cast<const void *>(p))`.

When any helper is used, the emitter adds one preamble at the file top:
`#include <stdfil.h>` under `__PIZLONATOR_WAS_HERE__`, and guarded fallback
inline helpers for non-Fil-C compilers (so the emitted source still compiles
with a host C++ compiler for review).

Refused (source stays byte-for-byte unchanged): candidate variables used in
non-constant arithmetic, calls, returns, comparisons with non-null integers,
integer copies, or masks that mention another pointer local; `+`/`-` offsets
that are named constants or mention a pointer local; tag-sentinel locals that
never receive a real pointer (for example `quintptr d = 0; d |= 1;`); fields,
atomics, unions, arrays, and lambdas. Named-constant tag math (for example
`StateLockedForRead` in the `QReadWriteLock` reader-count updates), tagged
pointer fields such as `QTaggedPointer::d`/`QVariant::Private`, and
cross-function tag flows are still manual. Preprocessor branches and statement macros need
`--preprocess`. Code: `emit.go`; tests: `emit_test.go` (`go test .`).

## Fil-C unsafe-idiom scanner

`cpp-sh-go --filc-scan [--preprocess [--compiler CXX]
[--cpp-flag=FLAG]...] [--scan-tolerant] [--scan-3rdparty]
<file-or-dir>...` uses tree-sitter-cpp to scan C/C++ files or directories
for Fil-C unsafe idioms: pointer-to-integer casts, integer-to-pointer
casts, tagged integer fields (including atomics), local pointer round
trips, and the semantic round-trip kinds `direct-expr-roundtrip` (one
expression casts a pointer to a pointer-sized integer and back),
`alignment-roundtrip` (the same with add/sub plus mask math on the integer
stage), and `function-boundary` (a function returns a pointer cast to a
pointer-sized integer and a same-file caller casts the result back to a
pointer). Cross-file flows and overloaded or ambiguous function names are
not reported. It writes TSV rows `file<TAB>line<TAB>kind<TAB>detail` to
stdout and exits non-zero if a file fails to parse. `--scan-tolerant`
accepts a tree-sitter partial parse (needed for Qt macro-expanded grammar
gaps); `--scan-3rdparty` includes `3rdparty` directories. Code:
`filc_scan.go`; tests: `filc_scan_test.go`.

## Gate

`make test` = the cpp gate (refusals + ingress acceptance via
`debashc --shir-in-estree` + executed-stdout vs native g++) **AND the
C-invariant** (the c-sh-go corpus stays green — the hard line, CPP_PLAN
§5). `make test-cpp` runs just the cpp gate; `make test-c-invariant`
just the C-invariant.

## JS-target dogfood (TRANSLATE_ONE_APPLICATION)

The cpp frontend's Go source is a dogfood target of the go-sh frontend
(the Go→JS pipeline): `./fail-go --app
frontends/cpp-sh-go/cmd/cpp-sh-go/main.go` — the CLI transpiles Go→JS
end-to-end and the translated JS reproduces the native no-args behavior
(usage → stderr, exit 2). The CLI is a thin wrapper (os.Args filter,
os.ReadFile, cppshgo.Shir call, os.Stdout.Write) — the same construct
set the go-sh CLI's app gate exercises.

The LIBRARY (`main.go` + `parser.go`) is **explicitly bounded for the
JS target** — its full transpilation + testdata_cpp reproduction is
blocked on four boundaries, none forkable in the frontend (Refuse >
guess):

1. **struct values** — `type tok struct{ kind, text string }`, 17
   `tok{...}` composite literals, 36 `t.kind`/`t.text` field reads
   (mostly on array elements: `toks[i].text`). The A1 has no struct
   value shape — category-1 A1-EXTENSION, core request
   `go-sh-structtype-20260814-054454` (the dotted member-key contract).
   The go-sh frontend erases the struct TYPE decl (compile-time only)
   but refuses the VALUE forms.
2. **byte semantics** — `src[i]` byte access: Go bytes are integers
   (the lexer's `c >= '0' && c <= '9'` digit test needs the ASCII
   VALUE), the A1 is string-flavored. A char-string lowering is
   faithful for `c == ' '` equality but silently mis-lowers the digit
   test (evalArith("a") = 0 passes `-ge 0`), so the construct stays
   REFUSED (Refuse > guess — no silent mis-lower).
3. **cgo tree-sitter** — `parser.go`'s `treeCheck` links
   tree-sitter-cpp via cgo; cgo cannot transpile to JS. The whitelist
   refusal is a parser concern that stays native (the CPP_PLAN §2 wasm
   packaging is the deferred resolution).
4. **clib dependency** — `clib.Shir` (c-sh-go, ~5k lines) is the shared
   C lowering, a separate Go module; the A1 emission depends on it.
   Transpiling it is its own dogfood effort (c-sh-go's), not the cpp
   surface's.

Landed in the go-sh frontend for the cpp surface's expressible parts
(probes t96/t98): `var m = map[K]V{...}` map literals (with bool
values), struct type decl erasure, `[]T` types, boolean switches
(`switch { case cond: }` → if-else chain), arithmetic comparison
operands (`"$((i+1))" -lt "$n"`), and De Morgan `!(a && b)`.

## Worker

`run_frontend_worker.sh` — failure-driven (mirror of c-sh-go's): gate
`make test` every iteration; green → commit in scope; red → pi
(`setup_backends.sh --pi-fix-frontend cpp-sh-go` — whose prompt says to
append to `c-requests/` instead of touching C-owned code); 3 fails →
trap via `core-requests/`.

Shared (do NOT fork): frontends/shir-contract/,
frontends/shir-emit-go/ (the A1 emitter, used read-only through clib),
frontends/plan.md, frontends/CPP_PLAN.md, frontends/cxx-rust-adequacy.md.
Also the core (sh2perl/src/*.rs) is single-owner (the estree worker).
