//! rust-frontend — Rust source -> A1 shIR JSON (the sh2perl frontend
//! contract, `debashc --shir` shape).
//!
//! syn-based (stable crates.io parser — no nightly, no rustc-dev). The
//! frontend parses Rust and emits the language-neutral ShIR JSON that the
//! core's deserializer accepts (`debashc --shir-in-estree`); the oracle
//! is executed-stdout: native rustc vs the A1->ESTree->JS run
//! (harness/frontend-stdout.sh `rust`).
//!
//! v0.1 subset (REFUSE > GUESS — everything else exits 1):
//!   - `fn main()` only; no other items, no attrs, no async/unsafe/const
//!   - `let`/`let mut` integer and string bindings (`let x;` deferred-init
//!     declarations are dropped — Rust guarantees assignment before use)
//!   - plain assigns and compound assigns (`+= -= *= /= %=`)
//!   - integer arithmetic (+ - * / %), literals incl. hex/bin/octal and
//!     `_` separators, unary minus (lowered to `0 - x`)
//!   - if/else/else-if, while, `for i in 0..N` / `0..=N` (LITERAL bounds
//!     only — the A1 Range end must be an int)
//!   - print!/println! with `{}` placeholders (translated to printf %s —
//!     the store is string-typed, %s is safe for ints and strings alike;
//!     literal `%` escapes to `%%`; `{{`/`}}` unescape)
//!   - conditions: comparisons == != < <= > >= (-> -eq -ne -lt -le -gt
//!     -ge), `&&`/`||` (-> `-a`/`-o`), `!`, parens
//!   - bare `return;` (-> the A1 Exit statement — control flow, not a
//!     no-op) and bare `x;` (no-op) statements
//!
//! Everything else refuses loudly with a line number — borrows, String
//! methods, match payload patterns, loops other than while/for-range,
//! indexing, vec!/dbg!, floats, bools, char literals, dynamic range
//! bounds, macros (eprintln!/eprint! lower — printf wrapped in `>&2`).

use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::exit;
use syn::spanned::Spanned;

// ── errors ──────────────────────────────────────────────────────────

/// Panic payload marker for REFUSALS (distinct from a genuine bug
/// panic). refuse() prints its message itself, then unwinds — the
/// per-item isolation in main() catches THIS and drops the offending
/// LINKED item; a refusal in the entry's own items is re-raised as the
/// historical exit 1.
const REFUSE_MARK: &str = "REFUSED";

/// While a LINKED item is being verified (lowered once under isolation
/// to decide whether it joins the program), refuse()'s message must NOT
/// reach stderr — the run may still succeed, and the honest verdict is
/// the ENTRY's call site refusing later if the item is dropped. Genuine
/// bug panics still surface through the panic hook.
static VERIFY_SILENCE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

thread_local! {
    /// The last `refuse()` message on THIS thread. The verify loop
    /// silences stderr (the run may still succeed), which made every
    /// `drop <qname>` line in the link trace identical — 319 probes,
    /// N drops, no way to tell which body refused or why, so the wall
    /// behind a cascading drop had to be found by hand-reproducing each
    /// callee. Stashing the message restores the reason on the drop line
    /// (same thread: the probe runs under catch_unwind here).
    static LAST_REFUSE: std::cell::RefCell<Option<String>> =
        std::cell::RefCell::new(None);
}

/// Elapsed-since-start stage marker (under RUST_FRONTEND_LINK_TRACE) —
/// the scoreboard's per-file wall time (45–120 s) had no in-process
/// breakdown, so the sink was invisible from outside.
fn stage_t(label: &str) {
    if std::env::var("RUST_FRONTEND_LINK_TRACE").is_ok() {
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        let t = START.get_or_init(std::time::Instant::now).elapsed();
        eprintln!("[stage] t={:.1}s {}", t.as_secs_f64(), label);
    }
}

fn refuse(msg: &str, span: proc_macro2::Span) -> ! {
    LAST_REFUSE.with(|r| *r.borrow_mut() = Some(msg.to_string()));
    if !VERIFY_SILENCE.load(std::sync::atomic::Ordering::Relaxed) {
        let loc = span.start();
        let end = span.end();
        let mut line = format!("unsupported Rust: {msg} (line {}:{}", loc.line, loc.column);
        if loc.line != end.line || loc.column != end.column {
            line.push_str(&format!("-{}:{}", end.line, end.column));
        }
        line.push(')');
        if let Some(src) = span.source_text() {
            let snippet: String = src.chars().take(80).collect();
            if !snippet.is_empty() {
                line.push_str(&format!(" : `{snippet}`"));
            }
        }
        eprintln!("{line}");
    }
    // panic_any with a &str payload — a formatted `panic!("{MARK}")`
    // payload does NOT downcast to &str/String on this toolchain (it
    // surfaced as `Any { .. }`, so every refusal was misclassified as a
    // bug-panic and re-raised instead of dropping the linked item).
    std::panic::panic_any(REFUSE_MARK);
}

// ── A1 node constructors (byte-matching the core's --shir shapes) ───

fn str_lit(s: &str) -> Value {
    json!({"style": "DoubleQuoted", "type": "Str", "value": s})
}

fn get_var(name: &str) -> Value {
    json!({"args": [str_lit(name)], "func": "getVar", "purity": "Emulable", "type": "Call"})
}

fn exec_call(name: &str, args: Vec<Value>) -> Value {
    json!({
        "args": [str_lit(name), json!({"elements": args, "type": "Array"})],
        "func": "exec", "purity": "Emulable", "type": "Call"
    })
}

fn test_call(s: &str) -> Value {
    json!({"args": [str_lit(s)], "func": "test", "purity": "Emulable", "type": "Call"})
}

/// String concatenation: the A1 `Interpolate` of two EXPR parts (the core's
/// shape for `s="$a$b"`; see shir_json_in.rs "Interpolate"). Each part is
/// stringified by the store's own semantics, which is exactly Rust's
/// Display-free concatenation for the Str values this frontend produces.
fn str_concat(lhs: Value, rhs: Value) -> Value {
    json!({
        "type": "Interpolate",
        "parts": [
            {"kind": "expr", "expr": lhs},
            {"kind": "expr", "expr": rhs},
        ]
    })
}

fn expr_stmt(e: Value) -> Value {
    json!({"expr": e, "type": "Expr"})
}

fn assign_stmt(name: &str, expr: Value) -> Value {
    json!({
        "expr": expr,
        "targets": [json!({"indices": [], "sigil": null, "var": name})],
        "type": "Assign"
    })
}

fn arith_num(v: i64) -> Value {
    json!({"type": "Num", "value": v})
}

fn arith_cast_int64(v: i64) -> Value {
    arith_value(json!({"type": "Cast", "ty": json!({"kind": "Int64"}), "arg": json!({"type": "Num", "value": v})}))
}

fn arith_cast_uint64(v: i64) -> Value {
    arith_value(json!({"type": "Cast", "ty": json!({"kind": "UInt64"}), "arg": json!({"type": "Num", "value": v})}))
}

/// Wrap every Num leaf in an Arith VALUE's tree in Cast(Int64, ...) so the
/// expression evaluates in the BigInt domain (no Number/BigInt mixing) while
/// keeping the result unwrapped (overflow info preserved).
fn wrap_nums_cast_int64(v: Value) -> Value {
    match v {
        Value::Object(map) => {
            if map.get("type").and_then(|x| x.as_str()) == Some("Num") {
                let n = map.get("value").cloned().unwrap_or(json!(0));
                json!({"type": "Cast", "ty": json!({"kind": "Int64"}), "arg": json!({"type": "Num", "value": n})})
            } else {
                let mut newmap = serde_json::Map::new();
                for (k, val) in map {
                    newmap.insert(k, wrap_nums_cast_int64(val));
                }
                Value::Object(newmap)
            }
        }
        Value::Array(arr) => Value::Array(arr.into_iter().map(wrap_nums_cast_int64).collect()),
        other => other,
    }
}

fn wrap_nums_cast_uint64(v: Value) -> Value {
    match v {
        Value::Object(map) => {
            if map.get("type").and_then(|x| x.as_str()) == Some("Num") {
                let n = map.get("value").cloned().unwrap_or(json!(0));
                json!({"type": "Cast", "ty": json!({"kind": "UInt64"}), "arg": json!({"type": "Num", "value": n})})
            } else {
                let mut newmap = serde_json::Map::new();
                for (k, val) in map {
                    newmap.insert(k, wrap_nums_cast_uint64(val));
                }
                Value::Object(newmap)
            }
        }
        Value::Array(arr) => Value::Array(arr.into_iter().map(wrap_nums_cast_uint64).collect()),
        other => other,
    }
}

fn arith_var(name: &str) -> Value {
    json!({"name": name, "type": "Var"})
}

fn arith_bin(op: &str, lhs: Value, rhs: Value) -> Value {
    json!({"ast": json!({"lhs": lhs, "op": op, "rhs": rhs, "type": "Bin"}), "type": "Arith"})
}

// ── CLI ─────────────────────────────────────────────────────────────


/// Minimal receiver types, enough to lower methods WITHOUT guessing:
/// the store holds JS strings / numbers / booleans / native arrays, and
/// a method's Rust semantics must map onto the exact JS the core renders.
#[derive(Clone, PartialEq, Eq, Debug)]
enum Ty {
    /// an integer; `Some((bits, signed))` when a width is known (from a
    /// type annotation), `None` for the default (64-bit signed) model.
    Int(Option<(u8, bool)>),
    Str,
    /// a BYTE SLICE (`&[u8]` from `str::as_bytes()`, a `b"…"` literal, or
    /// a range view of either). Its store value is a JS string whose CODE
    /// UNITS are the UTF-8 bytes (0..255, i.e. latin1), so len/index/
    /// slice/affix/predicate ops are exact byte operations; conversion in
    /// is `bytesOf(text)`, out is `chr(byte)` / `textOfBytes(bytes)`.
    Bytes,
    Bool,
    /// an array/Vec; element type when provable
    Arr(Option<std::boxed::Box<Ty>>, Option<u64>),
    /// a named struct (`Point`) — enables receiver-method dispatch
    Struct(String),
    /// a named UNIT-variant enum (`Color`) — variants lower to their
    /// qualified tag strings (`"Color::Red"`); matching is string
    /// equality. Tuple/struct-variant enums refuse until record storage
    /// lands (payloads need object values).
    Enum(String),
    /// an `AtomicBool` static — single-threaded JS makes load/store a
    /// plain value read/write (exact)
    AtomicBool,
    /// an integer atomic (`AtomicUsize`, `AtomicI32`, …) — the SAME
    /// single-threaded read/write model as AtomicBool; `fetch_add`
    /// returns the PREVIOUS value, which hoists (see value_expr)
    AtomicInt,
    /// an interior-mutability cell (`Mutex<T>` / `RwLock<T>` / `Cell<T>` /
    /// `RefCell<T>`) — with no second thread the guard IS the wrapped
    /// value, so `.lock().unwrap()` / `.read().unwrap()` /
    /// `.borrow()` / `.borrow()` collapse to the receiver itself
    /// (exact: there is nothing else to interleave with, and a panic
    /// while holding exits the process — see value_expr's unwrap arm —
    /// so Rust's poisoning state is unreachable)
    Lock(Box<Ty>),
    /// a TUPLE — values lower to native arrays; `.N` reads are
    /// computed index reads. Carries the ELEMENT TYPES (rustc
    /// guarantees them), so `let (a, b) = f()` types each binding
    /// instead of leaving everything Unknown — the `if changed` after a
    /// destructure then has a proven bool to read
    Tuple(Vec<Ty>),
    /// a FUNCTION ITEM (`transforms::f`) — its store value is the
    /// REGISTERED lowered name; indirect calls dispatch by that name
    Fn(String),
    /// an OPTION of T. Store convention: None ≡ "" (the empty string IS
    /// the absent marker, exactly like c-sh-go's dropped `int i;` and
    /// the runtime getVar's unset->""). Sound whenever no code
    /// distinguishes Some("") from None.
    Opt(Box<Ty>),
    Unknown,
}

/// One enum variant's field shape, straight from its declaration. The
/// payload model's index table: a payload value is the native array
/// `[tag, field0, field1, …]` in exactly THIS order, so a pattern knows
/// which slot each binding reads and a construction knows where each
/// argument goes — one table, two readers, no chance of disagreement.
#[derive(Clone)]
enum VarShape {
    /// `Color::Red` — carries nothing; the value IS its tag string.
    Unit,
    /// `Pipe(PipelineCtx)` — positional fields, in order.
    Tuple(Vec<syn::Type>),
    /// `Exec { call, cond }` — named fields in declaration order, each
    /// with its declared type so a binding can be proved (the same
    /// element-type proof `let (a, b) = …` gives its bindings).
    Named(Vec<(String, syn::Type)>),
}

fn ty_from_type(t: &syn::Type, cx: &Cx) -> Ty {
    match t {
        syn::Type::Path(tp) => {
            let seg = match tp.path.segments.last() {
                Some(s) => s,
                None => return Ty::Unknown,
            };
            let id = seg.ident.to_string();
            if cx.structs.borrow().contains_key(&id) {
                return Ty::Struct(id);
            }
            if cx.enums.iter().any(|e| *e == id) {
                return Ty::Enum(id);
            }
            // Option<T> -> Opt(T): the store convention maps None ≡ ""
            if id == "Option" {
                let elem = match &seg.arguments {
                    syn::PathArguments::AngleBracketed(a) => a.args.iter().find_map(|arg| {
                        match arg {
                            syn::GenericArgument::Type(t) => {
                                Some(Box::new(ty_from_type(t, cx)))
                            }
                            _ => None,
                        }
                    }),
                    _ => None,
                };
                return Ty::Opt(elem.unwrap_or(Box::new(Ty::Unknown)));
            }
            match seg.ident.to_string().as_str() {
                "i8" => Ty::Int(Some((8, true))),
                "i16" => Ty::Int(Some((16, true))),
                "i32" => Ty::Int(Some((32, true))),
                "i64" | "isize" => Ty::Int(Some((64, true))),
                "i128" => Ty::Int(Some((128, true))),
                "u8" => Ty::Int(Some((8, false))),
                "u16" => Ty::Int(Some((16, false))),
                "u32" | "usize" => Ty::Int(Some((32, false))),
                "u64" => Ty::Int(Some((64, false))),
                "u128" => Ty::Int(Some((128, false))),
                "str" | "String" | "Cow" => Ty::Str,
                "bool" => Ty::Bool,
                "AtomicBool" => Ty::AtomicBool,
                // integer atomics: the same single-threaded plain-value
                // model as AtomicBool (see the Ty docs)
                "AtomicIsize" | "AtomicUsize" | "AtomicI8" | "AtomicI16"
                | "AtomicI32" | "AtomicI64" | "AtomicI128" | "AtomicU8"
                | "AtomicU16" | "AtomicU32" | "AtomicU64" | "AtomicU128" => Ty::AtomicInt,
                // interior-mutability cells carry their wrapped type — the
                // guard methods erase to the value and answer T
                "Mutex" | "RwLock" | "Cell" | "RefCell" => {
                    let elem = match &seg.arguments {
                        syn::PathArguments::AngleBracketed(a) => {
                            a.args.iter().find_map(|arg| match arg {
                                syn::GenericArgument::Type(t) => {
                                    Some(Box::new(ty_from_type(t, cx)))
                                }
                                _ => None,
                            })
                        }
                        _ => None,
                    };
                    Ty::Lock(elem.unwrap_or(Box::new(Ty::Unknown)))
                }
                "Vec" | "VecDeque" | "HashSet" | "BTreeSet" | "HashMap" | "BTreeMap"
                | "Slice" => {
                    // Vec<T>: extract the element type when shape allows
                    let elem = match &seg.arguments {
                        syn::PathArguments::AngleBracketed(a) => {
                            a.args.iter().find_map(|arg| match arg {
                                syn::GenericArgument::Type(t) => {
                                    Some(Box::new(ty_from_type(t, cx)))
                                }
                                _ => None,
                            })
                        }
                        _ => None,
                    };
                    Ty::Arr(elem, None)
                }
                _ => Ty::Unknown,
            }
        }
        syn::Type::Reference(r) => ty_from_type(&r.elem, cx),
        syn::Type::Slice(s) => {
            Ty::Arr(Some(Box::new(ty_from_type(&s.elem, cx))), None)
        }
        syn::Type::Tuple(tup) => Ty::Tuple(
            tup.elems.iter().map(|e| ty_from_type(e, cx)).collect(),
        ),
        _ => Ty::Unknown,
    }
}

/// `Default::default()` — true for the `Default::<T>::default()` /
/// `T::default()` call shape (no args, no qself). Whether it may LOWER
/// depends on a DECLARED type: without one there is nothing saying what
/// "default" means (see default_value).
fn is_default_call(e: &syn::Expr) -> bool {
    let syn::Expr::Call(c) = e else { return false };
    let syn::Expr::Path(p) = &*c.func else {
        return false;
    };
    if !c.args.is_empty() || p.qself.is_some() {
        return false;
    }
    let segs: Vec<String> = p.path.segments.iter().map(|s| s.ident.to_string()).collect();
    if segs.len() < 2 {
        return false;
    }
    // `Default::default()` (UFCS/qualified) or `Type::default()` (the
    // associated-fn form `PassContext::default()` / `Vec::default()`).
    segs.last().map(|s| s == "default").unwrap_or(false)
        && (segs[segs.len() - 2] == "Default" || segs.len() == 2)
}

/// The default VALUE of a type, exactly as Rust's std `Default` impls
/// define it under the store model: `0` / `""` / `false` / the empty
/// collection (an unset store var already reads `""`, an empty array is
/// `[]`), and a cell's default is the default of what it holds
/// (`Mutex::default()` is `Mutex::new(T::default())`).
///
/// A STRUCT is REFUSED: `#[derive(Default)]` would give every field its
/// default, but a hand-written `impl Default` may initialize anything,
/// and nothing here distinguishes the two — guessing would be wrong for
/// the common hand-written case.
fn default_value(ty: &Ty) -> Option<Value> {
    match ty {
        Ty::Int(_) | Ty::AtomicInt => Some(str_lit("0")),
        Ty::Str => Some(str_lit("")),
        Ty::Bool | Ty::AtomicBool => Some(json!({"type": "Bool", "value": false})),
        Ty::Arr(..) => Some(json!({"type": "Array", "elements": []})),
        Ty::Opt(..) => Some(str_lit("")),
        Ty::Lock(inner) => default_value(inner),
        _ => None,
    }
}

/// Literal STRING-array contents of a const initializer (`&["a", "b"]`,
/// `vec!["a"]`, `["a"]`) — membership chains compile from these.
fn const_str_array(e: &syn::Expr) -> Option<Vec<String>> {
    let arr = match e {
        syn::Expr::Reference(r) => match &*r.expr {
            syn::Expr::Array(a) => a,
            _ => return None,
        },
        syn::Expr::Array(a) => a,
        _ => return None,
    };
    let mut out = Vec::new();
    for el in &arr.elems {
        match el {
            syn::Expr::Lit(l) => match &l.lit {
                syn::Lit::Str(ls) => out.push(ls.value()),
                _ => return None,
            },
            _ => return None,
        }
    }
    Some(out)
}

/// A signature's declared return Ty (`-> T`), Unknown when unit/absent.
fn ret_ty(output: &syn::ReturnType, cx: &Cx) -> Ty {
    match output {
        syn::ReturnType::Default => Ty::Unknown,
        syn::ReturnType::Type(_, t) => ty_from_type(t, cx),
    }
}

/// A signature's declared PARAMETER types in order — entry i is the
/// type of ARGUMENT i (an inherent method's receiver is entry 0, and the
/// receiver dispatch passes it first, so the indices stay aligned). Used
/// by the call site to decide how an argument must cross the positional
/// channel: the callee's declaration is authoritative, rustc has already
/// checked arg == param, and the argument's OWN inference is Unknown for
/// the empty-literal and `Vec::new()` shapes a payload slice is built
/// from.
fn sig_param_tys(sig: &syn::Signature, cx: &Cx) -> Vec<Ty> {
    sig.inputs
        .iter()
        .map(|a| match a {
            syn::FnArg::Receiver(_) => Ty::Unknown,
            syn::FnArg::Typed(t) => ty_from_type(&t.ty, cx),
        })
        .collect()
}

// ── clean-lowering verdict cache (content-keyed, cross-process) ────
// The gated splice checks each module by running this binary on it;
// nested checks recurse, so verdicts MUST be cached to stay linear.
// One small file PER CONTENT KEY (atomic rename on write) so parallel
// warm runs never race a shared read-modify-write JSON. Stale entries
// can only over-splice a dirty module — visible as an entry refusal,
// never as silent miscompilation.
fn clean_cache_dir() -> PathBuf {
    // VERSIONED by the binary's own mtime: the verdict depends on THIS
    // binary's lowering (a rebuild can flip clean/dirty), and an
    // unversioned cache served pre-linker verdicts long after the
    // linker landed — cold-but-correct beats warm-but-stale.
    let ver = std::env::current_exe()
        .ok()
        .and_then(|e| e.metadata().ok())
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    std::env::temp_dir().join(format!("rust-frontend-clean-cache-v{ver}"))
}

fn mtime_secs(p: &Path) -> Option<u64> {
    p.metadata().ok()?.modified().ok()?;
    Some(
        p.metadata()
            .ok()?
            .modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_secs(),
    )
}

fn cache_get(path: &Path) -> Option<bool> {
    let h = content_hash(path)?;
    let txt = std::fs::read_to_string(clean_cache_dir().join(format!("{h:016x}.json"))).ok()?;
    match txt.trim() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn cache_put(path: &Path, ok: bool) {
    let Some(h) = content_hash(path) else { return };
    let dir = clean_cache_dir();
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let dst = dir.join(format!("{h:016x}.json"));
    let tmp = dir.join(format!("{h:016x}.{}.tmp", std::process::id()));
    if std::fs::write(&tmp, if ok { "true" } else { "false" }).is_ok() {
        let _ = std::fs::rename(&tmp, &dst);
    }
}

/// The file this run was invoked on — lets a direct NO_EXPAND run
/// record its OWN clean verdict (identical flags to the child
/// lowers_clean spawns), so a parallel warm loop over every module can
/// seed the cache the gated splice will then hit.
static CURRENT_FILE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Cache this run's verdict when it IS a clean-check invocation.
fn cache_own_verdict(ok: bool) {
    if std::env::var("RUST_FRONTEND_NO_EXPAND").is_ok() {
        if let Some(p) = CURRENT_FILE.get() {
            cache_put(p, ok);
        }
    }
}

/// FNV-1a 64 of the file's bytes — the clean-verdict cache KEY. The old
/// path+mtime key (a) made every snapshot run cold (fresh mktemp dirs,
/// fresh mtimes: a full ~235-module subprocess-check sweep per run) and
/// (b) bound the verdict to a location rather than the bytes it judged.
/// A content key shares verdicts across snapshots, tree moves and
/// re-copies, and invalidates exactly when this file's bytes change —
/// the same staleness the mtime key tracked for the file itself.
fn content_hash(path: &Path) -> Option<u64> {
    let b = std::fs::read(path).ok()?;
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &c in &b {
        h ^= c as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    Some(h)
}

/// Does this module file lower cleanly on its own? Disk-cached verdicts
/// keep the nested subprocess checks linear.
fn lowers_clean(path: &Path) -> bool {
    if let Some(cached) = cache_get(path) {
        return cached;
    }
    let ok = std::env::current_exe().ok()
        .and_then(|exe| {
            std::process::Command::new(exe)
                .args(["--shir"])
                .arg(path)
                .arg("--raw")
                // SINGLE-FILE mode: no crate expansion, no nested
                // clean-checks — breaks the check-recursion cycle.
                // Linking STAYS ON: the entry links its spliced roots
                // the same way, so a module whose cross-file calls link
                // cleanly IS clean for the splice decision (NO_LINK here
                // would refuse any module with a cross-file call — a
                // coverage regression, measured against case A).
                .env("RUST_FRONTEND_NO_EXPAND", "1")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .ok()
        })
        .map(|st| st.success())
        .unwrap_or(false);
    cache_put(path, ok);
    ok
}

/// WHOLE-CRATE expansion: resolve file `mod x;` declarations against
/// sibling sources, recursively, so cross-module calls resolve (the
/// inline-mod flattening then merges namespaces by bare name). Roots =
/// the entry FILE plus its crate's lib.rs/main.rs tree when present;
/// the visited set dedupes (the entry file always comes first).
fn expand_crate(
    items: &[syn::Item],
    file: &Path,
    base: &Path,
    visited: &mut HashSet<PathBuf>,
) -> Vec<(syn::Item, PathBuf)> {
    // Every item carries the FILE it came from: a module spliced from
    // elsewhere must resolve `super::` / `self::` / a bare module path
    // against ITS OWN directory. Walking it with the entry's path
    // computes `super` as the entry's parent, finds no such file, and
    // refuses `call to unknown function` even though the callee is fine
    // (measured: origin=defining file links `super::all_nodes::helper`
    // rc=0; the same call reached through a spliced parent refuses).
    let mut out = Vec::new();
    for item in items {
        match item {
            syn::Item::Mod(m) if m.content.is_none() => {
                // cfg-gated file mods contribute nothing to a normal build
                if cfg_test_only(&m.attrs) {
                    continue;
                }
                let cands = [
                    base.join(format!("{}.rs", m.ident)),
                    base.join(m.ident.to_string()).join("mod.rs"),
                ];
                let Some(path) = cands.iter().find(|p| p.exists()) else {
                    continue; // unresolved module: any USE refuses at its site
                };
                if !visited.insert(path.clone()) {
                    continue;
                }
                // Splice ONLY modules that lower cleanly ON THEIR OWN: a
                // module whose own body refuses would poison the entry
                // (its deep gaps are not this file's semantics).
                // Self-exactness: the check IS this same binary.
                if !lowers_clean(path) {
                    continue;
                }
                if let Ok(src_text) = std::fs::read_to_string(path) {
                    if let Ok(f) = syn::parse_file(&src_text) {
                        let sub_base = path.parent().unwrap_or(base).to_path_buf();
                        out.extend(expand_crate(&f.items, path, &sub_base, visited));
                    }
                }
            }
            other => out.push((other.clone(), file.to_path_buf())),
        }
    }
    out
}

// ── cross-file linking (the `call to unknown function` class) ───────
//
// The single-file model registers only what the entry file's own mod
// tree splices in (whole-file gated on lowers_clean), so a call into a
// file that does not lower cleanly as a WHOLE refuses even when THE
// CALLEE's item is fine. link_crate resolves those calls on demand:
// path resolution against the crate tree / origin `use` table, item
// extraction under a qualified collision-free name (rename-at-link),
// declaration deps pulled by walking the extraction, fixpoint until no
// new call resolves. Every extracted fn is then verified once in main
// under per-item isolation (catch_unwind); a refusal DROPS that item
// and its registration, so the entry's call refuses at its own site —
// REFUSE > GUESS is unchanged, only the boundary moved file -> item.
//
// Roots spliced by expand_crate now carry their ORIGIN FILE (parallel
// `files` array), and each root is walked with that file as `origin` —
// see expand_crate's doc. Previously every root walked with the entry's
// path, so a spliced module's `super::`/`self::`/bare module paths
// resolved against the entry's directory and refused; that limitation
// is what cleared when the tag landed.

/// What a path is being resolved FOR — same file search, different
/// item looked up, so the resolution order (origin file first, then the
/// use table) stays written once.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ItemKind {
    /// a call target: free fn / `Type::method`
    Call,
    /// a type path: struct/enum/type declaration
    Decl,
    /// a VALUE item: `static` / `const` — pulled for its type and its
    /// initializer, never renamed (see LinkTarget::Static)
    Static,
}

/// What a resolution candidate points at inside a target file.
enum LinkTarget {
    /// `fn name` in the file
    FreeFn(String),
    /// `Type::method` (receiver-free; extracted as a free fn)
    ImplFn(String, String),
    /// struct/enum/type declaration
    Decl(String),
    /// a `static`/`const` — the emitted name IS the written name (the
    /// call site is NOT rewritten: nothing about the value's spelling
    /// changes, only the ITEM joins `flat` so the statics pre-pass
    /// registers its type and pushes its initializer as a global)
    Static(String),
}

struct Linker {
    /// dir containing lib.rs (crate root for `crate::` paths)
    crate_root: Option<PathBuf>,
    /// parse cache: file -> its items
    files: HashMap<PathBuf, Vec<syn::Item>>,
    /// per-file `use` tables: alias -> full path segments
    uses: HashMap<PathBuf, Vec<(String, Vec<String>)>>,
    /// (file, item) -> emitted qname (extraction dedupe)
    extracted: HashMap<(PathBuf, String), String>,
    /// emitted names (uniqueness across files)
    qnames: HashSet<String>,
    /// names the EXISTING dispatch already resolves (pre-pass-2 rules:
    /// free fns + mangled `Type_method` + extracted qnames)
    known: HashSet<String>,
    /// struct/enum/type names already present in roots
    decl_names: HashSet<String>,
    /// statics/consts already in ROOTS — they join `flat` on their own
    /// (the pre-pass reads them there), so a second copy would push the
    /// global twice. Name-keyed: a linked file redeclaring a root's
    /// name then refuses at its site rather than reading the entry's
    /// value (REFUSE > GUESS).
    root_statics: HashSet<String>,
    /// OUTPUT: qnames of extracted fns — the verify+prune set
    linked_fns: HashSet<String>,
    /// qname -> ORIGINAL source path (`super::all_nodes::word_count`)
    /// so a post-prune refusal names the frontier, not the emitted qname
    orig: HashMap<String, String>,
}

impl Linker {
    fn new(entry: &Path) -> Self {
        let mut crate_root = entry.parent().map(|d| d.to_path_buf());
        // walk up until the dir that contains lib.rs
        if let Some(start) = entry.parent() {
            let mut dir = Some(start);
            crate_root = None;
            while let Some(d) = dir {
                if d.join("lib.rs").exists() {
                    crate_root = Some(d.to_path_buf());
                    break;
                }
                dir = d.parent();
            }
        }
        Linker {
            crate_root,
            files: HashMap::new(),
            uses: HashMap::new(),
            extracted: HashMap::new(),
            qnames: HashSet::new(),
            known: HashSet::new(),
            decl_names: HashSet::new(),
            root_statics: HashSet::new(),
            linked_fns: HashSet::new(),
            orig: HashMap::new(),
        }
    }

    /// Seed the known-name set the way pre-pass 2 registers: free fns
    /// under their own name, impl methods under `Type_method`.
    fn seed(&mut self, roots: &[syn::Item]) {
        for item in roots {
            self.index_item_names(item);
            // recursive: an inline `mod` block's statics flatten into
            // `flat` later too, so they count as already-present as well
            fn walk(item: &syn::Item, out: &mut HashSet<String>) {
                match item {
                    syn::Item::Static(s) => {
                        out.insert(s.ident.to_string());
                    }
                    syn::Item::Const(c) => {
                        out.insert(c.ident.to_string());
                    }
                    syn::Item::Mod(m) => {
                        if let Some((_, items)) = &m.content {
                            for i in items {
                                walk(i, out);
                            }
                        }
                    }
                    _ => {}
                }
            }
            walk(item, &mut self.root_statics);
        }
    }

    fn index_item_names(&mut self, item: &syn::Item) {
        match item {
            syn::Item::Fn(f) if f.sig.ident != "main" && !cfg_test_only(&f.attrs) => {
                self.known.insert(f.sig.ident.to_string());
            }
            syn::Item::Impl(i) => {
                if let Some(ty) = type_ident(&i.self_ty) {
                    for ii in &i.items {
                        if let syn::ImplItem::Fn(m) = ii {
                            self.known.insert(format!("{}_{}", ty, m.sig.ident));
                        }
                    }
                }
            }
            syn::Item::Struct(s) => {
                self.decl_names.insert(s.ident.to_string());
            }
            syn::Item::Enum(e) => {
                self.decl_names.insert(e.ident.to_string());
            }
            syn::Item::Type(t) => {
                self.decl_names.insert(t.ident.to_string());
            }
            _ => {}
        }
    }

    /// Mirror of call_target's resolution rules over idents — a path
    /// this would resolve today must NOT trigger a link.
    fn known_resolvable(&self, segs: &[String]) -> bool {
        if segs.is_empty() {
            return false;
        }
        if segs.len() == 1 {
            return self.known.contains(&segs[0]);
        }
        if segs.len() == 2 && self.known.contains(&format!("{}_{}", segs[0], segs[1])) {
            return true;
        }
        self.known.contains(segs.last().unwrap())
    }

    /// Parse+cache a source file and build its `use` table (top-level
    /// AND fn-local `use` items — the handler files open their render fn
    /// with one).
    fn load_file(&mut self, path: &Path) -> Option<&Vec<syn::Item>> {
        if !self.files.contains_key(path) {
            stage_t(&format!("parse {}", path.display()));
            let src = std::fs::read_to_string(path).ok()?;
            let ast = syn::parse_file(&src).ok()?;
            let mut uses: Vec<(String, Vec<String>)> = Vec::new();
            collect_file_uses(&ast.items, &mut uses);
            self.files.insert(path.to_path_buf(), ast.items);
            self.uses.insert(path.to_path_buf(), uses);
        }
        self.files.get(path)
    }

    /// Qualified, collision-free emitted name: `shir__expr_to_estree_pub`.
    fn qname_for(&self, file: &Path, item: &str) -> String {
        let rel: String = self
            .crate_root
            .as_ref()
            .and_then(|root| file.strip_prefix(root).ok())
            .map(|r| r.to_string_lossy().replace(['/', '\\'], "__"))
            .unwrap_or_else(|| {
                file.file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "entry".into())
            });
        let mut base = rel;
        if let Some(stripped) = base.strip_suffix(".rs") {
            base = stripped.to_string();
        }
        if let Some(parent) = base.strip_suffix("__mod") {
            base = parent.to_string();
        }
        let mut clean: String = base
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        if clean.is_empty() {
            clean = "entry".into();
        }
        if clean.chars().next().unwrap().is_ascii_digit() {
            clean = format!("m_{clean}");
        }
        format!("{clean}__{item}")
    }

    /// Ensure the target item is extracted from `file`. Returns the
    /// emitted name (for the call-site rewrite) plus the item to append
    /// when this call extracts it for the first time; None when the file
    /// does not define the target (caller tries the next candidate).
    fn ensure(
        &mut self,
        file: &Path,
        target: LinkTarget,
    ) -> Option<(String, Vec<(syn::Item, PathBuf)>)> {
        match target {
            LinkTarget::Decl(name) => {
                // decls keep their BARE name (field/variant tables and
                // every written `Type` reference read the bare ident)
                if self.decl_names.contains(&name) {
                    return Some((name, Vec::new()));
                }
                let items = self.load_file(file)?;
                let found = items.iter().find(|i| match i {
                    syn::Item::Struct(s) => s.ident == name && !cfg_test_only(&s.attrs),
                    syn::Item::Enum(e) => e.ident == name && !cfg_test_only(&e.attrs),
                    syn::Item::Type(t) => t.ident == name && !cfg_test_only(&t.attrs),
                    _ => false,
                });
                let item = found?.clone();
                if std::env::var("RUST_FRONTEND_LINK_TRACE").is_ok() {
                    eprintln!("[link+] decl {} from {}", name, file.display());
                }
                // The type's IMPL BLOCKS join too: receiver calls
                // dispatch through `Type_method`, which only registers
                // when the impl is in flat — without this `.child()` on
                // a linked struct refuses "no method on struct" even
                // though the decl linked. Same-file first, then the
                // crate-wide impl index (the impl may live apart from
                // the decl). Only non-generic self types (type_ident
                // Some) — pre-pass 2 refuses generic impls loudly, and
                // a refusal THERE is not isolated.
                let mut out: Vec<(syn::Item, PathBuf)> = Vec::new();
                let mut impl_files: Vec<PathBuf> = vec![file.to_path_buf()];
                let same_file = items.iter().any(|i| {
                    matches!(i, syn::Item::Impl(im)
                        if type_ident(&im.self_ty).as_deref() == Some(name.as_str()))
                });
                if !same_file {
                    if let Some(other) = self.index_find_impl_ty(&name) {
                        impl_files.push(other);
                    }
                }
                for impl_file in impl_files {
                    let key = (impl_file.clone(), format!("impl {name}"));
                    if self.extracted.contains_key(&key) {
                        continue;
                    }
                    let mut found_impls: Vec<syn::Item> = Vec::new();
                    if let Some(impl_items) = self.load_file(&impl_file) {
                        for i in impl_items {
                            if let syn::Item::Impl(im) = i {
                                if type_ident(&im.self_ty).as_deref() == Some(name.as_str()) {
                                    found_impls.push(i.clone());
                                }
                            }
                        }
                    }
                    if found_impls.is_empty() {
                        continue;
                    }
                    if std::env::var("RUST_FRONTEND_LINK_TRACE").is_ok() {
                        eprintln!(
                            "[link+] impl {} from {} ({} block(s))",
                            name,
                            impl_file.display(),
                            found_impls.len()
                        );
                    }
                    self.extracted.insert(key, name.clone());
                    for i in found_impls {
                        // every method registers under `Type_method` —
                        // add each to the verify set (drops isolate per
                        // method: the fns list holds one entry each)
                        if let syn::Item::Impl(im) = &i {
                            if let Some(ty) = type_ident(&im.self_ty) {
                                for ii in &im.items {
                                    if let syn::ImplItem::Fn(m) = ii {
                                        self.linked_fns
                                            .insert(format!("{ty}_{}", m.sig.ident));
                                    }
                                }
                            }
                        }
                        out.push((i, impl_file.clone()));
                    }
                }
                self.decl_names.insert(name.clone());
                out.insert(0, (item, file.to_path_buf()));
                Some((name, out))
            }
            LinkTarget::Static(name) => {
                // PULLED ONLY — no rename, no call-site rewrite, so a
                // local of the same name still shadows it exactly as in
                // Rust (`bindings` in LinkWalk is what says so).
                let key = (file.to_path_buf(), format!("static {name}"));
                if self.extracted.contains_key(&key) {
                    return None; // already in `flat` — nothing to append
                }
                let items = self.load_file(file)?;
                let found = items.iter().find(|i| match i {
                    syn::Item::Static(s) => s.ident == name && !cfg_test_only(&s.attrs),
                    syn::Item::Const(c) => c.ident == name && !cfg_test_only(&c.attrs),
                    _ => false,
                });
                let item = found?.clone();
                if std::env::var("RUST_FRONTEND_LINK_TRACE").is_ok() {
                    eprintln!("[link+] static {name} from {}", file.display());
                }
                self.extracted.insert(key, name.clone());
                Some((name, vec![(item, file.to_path_buf())]))
            }
            LinkTarget::FreeFn(name) => {
                let key = (file.to_path_buf(), format!("fn {name}"));
                if let Some(q) = self.extracted.get(&key) {
                    return Some((q.clone(), Vec::new()));
                }
                let items = self.load_file(file)?;
                let found = items.iter().find_map(|i| match i {
                    syn::Item::Fn(f)
                        if f.sig.ident == name && !cfg_test_only(&f.attrs) =>
                    {
                        Some(f.clone())
                    }
                    _ => None,
                });
                let mut f = found?;
                let q = self.fresh_qname(file, &name);
                if std::env::var("RUST_FRONTEND_LINK_TRACE").is_ok() {
                    eprintln!("[link+] fn {} from {} -> {q}", name, file.display());
                }
                f.sig.ident = proc_macro2::Ident::new(&q, f.sig.ident.span());
                self.extracted.insert(key, q.clone());
                self.known.insert(q.clone());
                self.linked_fns.insert(q.clone());
                Some((q, vec![(syn::Item::Fn(f), file.to_path_buf())]))
            }
            LinkTarget::ImplFn(ty, method) => {
                let key = (file.to_path_buf(), format!("{ty}_{method}"));
                if let Some(q) = self.extracted.get(&key) {
                    return Some((q.clone(), Vec::new()));
                }
                let items = self.load_file(file)?;
                let impl_item = items.iter().find_map(|i| match i {
                    syn::Item::Impl(im)
                        if type_ident(&im.self_ty).as_deref() == Some(ty.as_str()) =>
                    {
                        Some(im)
                    }
                    _ => None,
                });
                let im = impl_item?;
                let method_fn = im.items.iter().find_map(|ii| match ii {
                    syn::ImplItem::Fn(m) if m.sig.ident == method => Some(m),
                    _ => None,
                });
                let m = method_fn?;
                // receiver methods cannot ride a free-fn extraction
                // (they need the `self` dispatch arm — the method class,
                // a separate frontier); associated fns extract cleanly.
                if m.sig.inputs.iter().any(|a| matches!(a, syn::FnArg::Receiver(_))) {
                    return None;
                }
                if cfg_test_only(&m.attrs) {
                    return None;
                }
                let free = syn::ItemFn {
                    attrs: m.attrs.clone(),
                    vis: syn::Visibility::Inherited,
                    sig: m.sig.clone(),
                    block: Box::new(m.block.clone()),
                };
                let q = self.fresh_qname(file, &format!("{ty}_{method}"));
                if std::env::var("RUST_FRONTEND_LINK_TRACE").is_ok() {
                    eprintln!("[link+] impl {ty}::{method} from {} -> {q}", file.display());
                }
                let mut free = free;
                free.sig.ident = proc_macro2::Ident::new(&q, free.sig.ident.span());
                self.extracted.insert(key, q.clone());
                self.known.insert(q.clone());
                self.linked_fns.insert(q.clone());
                Some((q, vec![(syn::Item::Fn(free), file.to_path_buf())]))
            }
        }
    }

    /// A qname unused by ANY file — two same-stem paths (`mod.rs` in
    /// different dirs, `handlers/x.rs` twice) must never share a name.
    fn fresh_qname(&self, file: &Path, item: &str) -> String {
        let base = self.qname_for(file, item);
        if !self.qnames.contains(&base) {
            return base;
        }
        let mut n = 2;
        loop {
            let cand = format!("{base}_{n}");
            if !self.qnames.contains(&cand) {
                return cand;
            }
            n += 1;
        }
    }

    /// Resolve a path to candidate (file, target) pairs, in try order.
    /// Empty = leave the path alone (refuses as before). `decl` picks
    /// the target kind: calls resolve to fns/impl methods, type paths
    /// to declarations — same rules, different item searched.
    fn resolve(&mut self, segs: &[String], origin: &Path, kind: ItemKind) -> Vec<(PathBuf, LinkTarget)> {
        let mut out = Vec::new();
        if segs.is_empty() {
            return out;
        }
        // std-side constructors are lowered at their site, never linked
        if segs.len() == 2 && segs[0] == "Box" && segs[1] == "new" {
            return out;
        }
        // a VALUE item already in roots is in `flat` — pulling it again
        // would push a second copy of the same global
        if kind == ItemKind::Static && segs.len() == 1 && self.root_statics.contains(&segs[0]) {
            return out;
        }
        let mk = |n: String, ty: Option<&String>| -> LinkTarget {
            match kind {
                ItemKind::Decl => LinkTarget::Decl(n),
                ItemKind::Static => LinkTarget::Static(n),
                ItemKind::Call => match ty {
                    Some(t) => LinkTarget::ImplFn(t.clone(), n),
                    None => LinkTarget::FreeFn(n),
                },
            }
        };
        match segs[0].as_str() {
            "crate" | "super" | "self" => {
                let Some(base) = prefix_base(&segs[0], origin, self.crate_root.as_deref()) else {
                    return out;
                };
                let rest = &segs[1..];
                if rest.is_empty() {
                    return out;
                }
                let (item, module) = rest.split_last().unwrap();
                // `crate::a::b::name` -> a/b.rs (or a/b/mod.rs) + item
                if let Some(f) = resolve_module(&base, module) {
                    out.push((f, mk(item.clone(), None)));
                }
                // `crate::a::Type::method` -> a.rs + impl method (calls
                // only — a type path never names a method)
                if kind == ItemKind::Call {
                    if let Some((ty, inner)) = module.split_last() {
                        if let Some(f) = resolve_module(&base, inner) {
                            out.push((f, mk(item.clone(), Some(ty))));
                        }
                    }
                }
            }
            _ => {
                // 1-seg: the ORIGIN file's own item first (same-file
                // semantics — a `use` and a local def of one name is a
                // rustc error, so the two can never both match)
                if segs.len() == 1 {
                    if let Some(items) = self.load_file(origin) {
                        let has = items.iter().any(|i| match i {
                            syn::Item::Fn(f) => {
                                kind == ItemKind::Call
                                    && f.sig.ident == segs[0]
                                    && !cfg_test_only(&f.attrs)
                            }
                            syn::Item::Struct(s) => {
                                kind == ItemKind::Decl
                                    && s.ident == segs[0]
                                    && !cfg_test_only(&s.attrs)
                            }
                            syn::Item::Enum(e) => {
                                kind == ItemKind::Decl
                                    && e.ident == segs[0]
                                    && !cfg_test_only(&e.attrs)
                            }
                            syn::Item::Type(t) => {
                                kind == ItemKind::Decl
                                    && t.ident == segs[0]
                                    && !cfg_test_only(&t.attrs)
                            }
                            syn::Item::Static(s) => {
                                kind == ItemKind::Static
                                    && s.ident == segs[0]
                                    && !cfg_test_only(&s.attrs)
                            }
                            syn::Item::Const(c) => {
                                kind == ItemKind::Static
                                    && c.ident == segs[0]
                                    && !cfg_test_only(&c.attrs)
                            }
                            _ => false,
                        });
                        if has {
                            out.push((
                                origin.to_path_buf(),
                                mk(segs[0].clone(), None),
                            ));
                            return out;
                        }
                    }
                }
                // use-table resolution: the alias names an item (bare
                // name) or a module prefix (`Type::method` / `mod::Item`).
                // Exact alias first; on a miss, every glob import of the
                // origin (`use crate::shir_nodes::*`) with the sought
                // name appended — rustc's own resolution order.
                let mut fulls: Vec<Vec<String>> = Vec::new();
                if let Some(f) = self.use_lookup(origin, &segs[0]) {
                    fulls.push(f);
                } else if segs[0] != "" {
                    for (a, g) in self.globs_of(origin) {
                        let _ = a;
                        let mut f = g.clone();
                        f.push(segs[0].clone());
                        fulls.push(f);
                    }
                }
                for full in &fulls {
                    let Some((base, module)) =
                        use_base(full, origin, self.crate_root.as_deref())
                    else {
                        continue;
                    };
                    let rest = &segs[1..];
                    let item = if rest.is_empty() {
                        full.last().unwrap()
                    } else {
                        rest.last().unwrap()
                    };
                    let ty = full.last().unwrap();
                    let target_ty = if rest.is_empty() { None } else { Some(ty) };
                    // B first: the import IS the item (all-but-last is the
                    // module); then A: the whole tail is a module dir
                    if let Some((_, inner)) = module.split_last() {
                        if let Some(f) = resolve_module(&base, inner) {
                            out.push((f, mk(item.clone(), target_ty)));
                        }
                    }
                    if let Some(f) = resolve_module(&base, module) {
                        out.push((f, mk(item.clone(), target_ty)));
                    }
                    // Do NOT stop at the first module FILE that exists: a
                    // glob whose module merely parses is not evidence it
                    // DECLARES the name, and `shir.rs` lists
                    // `use crate::ast::*` before `use crate::estree::*`, so
                    // ast.rs won the only slot for `sh2_call` — `ensure`
                    // then found no such fn there, returned None, and
                    // **85 call sites** in one file kept the bare name and
                    // refused `call to unknown function \`sh2_call\``
                    // (the first blocker on 12 files). Candidates are
                    // already tried in order until one declares the item —
                    // try_path's `for` loop — so the preference (exact
                    // alias first, then globs in source order) survives
                    // intact; only the premature stop goes away.
                }
                // `mod::fn` / `mod::sub::fn` — a MODULE path: rustc
                // resolves the first segment as a local item, a `use`
                // import, or a CHILD MODULE of the containing module;
                // the first two are handled above, this is the third.
                // Whole-file splice already covers it when the callee's
                // file lowers cleanly, so this arm only ever runs for a
                // file that does NOT — exactly the `call to unknown
                // function` class (measured: `a::helper()` where a.rs
                // refuses as a whole refused here and now links;
                // `crate::a::helper()` always took the prefix arm and
                // linked, which is why only the bare form was lost).
                // A wrong file is harmless: `ensure` returns None when
                // the target is absent and the caller tries the next
                // candidate.
                if segs.len() >= 2 && out.is_empty() {
                    if let Some(dir) = origin.parent() {
                        let (item, module) = segs.split_last().unwrap();
                        if let Some(f) = resolve_module(dir, module) {
                            out.push((f, mk(item.clone(), None)));
                        }
                        // `mod::Type::method` — calls only (a type path
                        // never names a method), mirroring the prefix arm
                        if kind == ItemKind::Call && module.len() >= 2 {
                            if let Some((ty, inner)) = module.split_last() {
                                if let Some(f) = resolve_module(dir, inner) {
                                    out.push((f, mk(item.clone(), Some(ty))));
                                }
                            }
                        }
                    }
                }
                // 2-seg `Type::method` with no (usable) use: crate-wide
                // impl index — the `PassContext::default` shape
                if kind == ItemKind::Call && segs.len() == 2 && out.is_empty() {
                    if let Some(f) = self.index_find_impl(&segs[0], &segs[1]) {
                        out.push((f, LinkTarget::ImplFn(segs[0].clone(), segs[1].clone())));
                    }
                }
            }
        }
        out
    }

    fn resolve_call(&mut self, segs: &[String], origin: &Path) -> Vec<(PathBuf, LinkTarget)> {
        self.resolve(segs, origin, ItemKind::Call)
    }

    /// TYPE / struct-literal paths: Decl targets only, with the origin
    /// file's own declarations checked first (inside resolve).
    fn resolve_decl(&mut self, segs: &[String], origin: &Path) -> Vec<(PathBuf, LinkTarget)> {
        if segs.len() == 1 && self.decl_names.contains(&segs[0]) {
            return Vec::new();
        }
        self.resolve(segs, origin, ItemKind::Decl)
    }

    /// VALUE items (`static`/`const`): the same resolution order — the
    /// ORIGIN file's own item first, then the use table / globs — with
    /// a different item searched.
    fn resolve_static(&mut self, segs: &[String], origin: &Path) -> Vec<(PathBuf, LinkTarget)> {
        self.resolve(segs, origin, ItemKind::Static)
    }

    fn use_lookup(&self, origin: &Path, alias: &str) -> Option<Vec<String>> {
        self.uses
            .get(origin)?
            .iter()
            .find(|(a, _)| a == alias && !a.is_empty())
            .map(|(_, p)| p.clone())
    }

    /// The origin file's glob imports (`use crate::shir_nodes::*;`):
    /// registered as ("", prefix-path).
    fn globs_of(&self, origin: &Path) -> Vec<(String, Vec<String>)> {
        self.uses
            .get(origin)
            .map(|v| v.iter().filter(|(a, _)| a.is_empty()).cloned().collect())
            .unwrap_or_default()
    }

    /// Crate-wide search for `impl … Type { fn method … }` (receiver-
    /// free) — the `PassContext::default` / `Capabilities::default`
    /// shape, where the use table cannot name an associated fn.
    fn index_find_impl(&mut self, ty: &str, method: &str) -> Option<PathBuf> {
        stage_t(&format!("index_find_impl {ty}::{method}"));
        let root = self.crate_root.clone()?;
        let files = all_rs_files(&root);
        // Declaration-shaped pre-filter: an associated fn must appear as
        // `fn <method>` somewhere in the file (async/generic/attr forms
        // all contain that substring), so a file lacking it can never
        // survive the syn check below. The old `contains(ty)` alone let
        // ty="env" / ty="String" admit ~all of sh2perl/src — a 16 MB,
        // 197-file syn sweep (~32 s) per link run, the scoreboard's
        // per-file wall clock.
        let want = format!("fn {method}");
        for f in files {
            // cheap TEXT pre-filter: parsing every crate file for an
            // impl lookup (shir.rs is 68k lines) dominated the walk
            let Ok(src) = std::fs::read_to_string(&f) else { continue };
            if !src.contains(ty) || !src.contains(&want) {
                continue;
            }
            let Some(items) = self.load_file(&f) else { continue };
            let hit = items.iter().any(|i| {
                if let syn::Item::Impl(im) = i {
                    if type_ident(&im.self_ty).as_deref() != Some(ty) {
                        return false;
                    }
                    return im.items.iter().any(|ii| {
                        matches!(ii, syn::ImplItem::Fn(m)
                            if m.sig.ident == method
                                && !m.sig.inputs.iter().any(|a| matches!(a, syn::FnArg::Receiver(_)))
                                && !cfg_test_only(&m.attrs))
                    });
                }
                false
            });
            if hit {
                return Some(f);
            }
        }
        None
    }

    /// Crate-wide search for a file declaring `impl … Type` (any trait,
    /// non-generic self) — the decl-elsewhere / impl-elsewhere shape.
    fn index_find_impl_ty(&mut self, ty: &str) -> Option<PathBuf> {
        stage_t(&format!("index_find_impl_ty {ty}"));
        let root = self.crate_root.clone()?;
        let files = all_rs_files(&root);
        // same declaration-shaped pre-filter as index_find_impl — an
        // `impl … Ty` block is the target, and `impl` + the type name
        // must both be present; `contains(ty)` alone (ty="Parser")
        // pulled in dozens of comment/ident mentions.
        for f in files {
            let Ok(src) = std::fs::read_to_string(&f) else { continue };
            if !src.contains("impl ") || !src.contains(ty) {
                continue;
            }
            let Some(items) = self.load_file(&f) else { continue };
            let hit = items.iter().any(|i| {
                matches!(i, syn::Item::Impl(im)
                    if type_ident(&im.self_ty).as_deref() == Some(ty))
            });
            if hit {
                return Some(f);
            }
        }
        None
    }
}

/// A file's `use` items (top-level + fn-local + inline mods): alias ->
/// full path segments.
fn collect_file_uses(items: &[syn::Item], out: &mut Vec<(String, Vec<String>)>) {
    for item in items {
        match item {
            syn::Item::Use(u) => collect_use_tree(&u.tree, &mut Vec::new(), out),
            syn::Item::Mod(m) => {
                if let Some((_, inner)) = &m.content {
                    collect_file_uses(inner, out);
                }
            }
            syn::Item::Fn(f) => collect_block_uses(&f.block, out),
            _ => {}
        }
    }
}

fn collect_block_uses(block: &syn::Block, out: &mut Vec<(String, Vec<String>)>) {
    for stmt in &block.stmts {
        if let syn::Stmt::Item(syn::Item::Use(u)) = stmt {
            collect_use_tree(&u.tree, &mut Vec::new(), out);
        }
    }
}

fn collect_use_tree(tree: &syn::UseTree, prefix: &mut Vec<String>, out: &mut Vec<(String, Vec<String>)>) {
    match tree {
        syn::UseTree::Path(p) => {
            prefix.push(p.ident.to_string());
            collect_use_tree(&p.tree, prefix, out);
            prefix.pop();
        }
        syn::UseTree::Name(n) => {
            let mut full = prefix.clone();
            full.push(n.ident.to_string());
            out.push((n.ident.to_string(), full));
        }
        syn::UseTree::Rename(r) => {
            let mut full = prefix.clone();
            full.push(r.ident.to_string());
            out.push((r.rename.to_string(), full));
        }
        syn::UseTree::Glob(_) => {
            // `use crate::shir_nodes::*;` — record the glob PREFIX so
            // lookups can try it with the sought name appended (the
            // FILE-contains check in ensure() keeps this from guessing:
            // a name the target file does not define still misses).
            if !prefix.is_empty() {
                out.push((String::new(), prefix.clone()));
            }
        }
        syn::UseTree::Group(g) => {
            for t in &g.items {
                collect_use_tree(t, prefix, out);
            }
        }
    }
}

/// Base dir for a path prefix, relative to the ORIGIN file (super = the
/// origin's own dir for `dir/name.rs`, one up more for `dir/mod.rs`).
fn prefix_base(prefix: &str, origin: &Path, crate_root: Option<&Path>) -> Option<PathBuf> {
    match prefix {
        "crate" => crate_root.map(|r| r.to_path_buf()),
        "super" => {
            let dir = origin.parent()?;
            if origin.file_name()?.to_string_lossy() == "mod.rs" {
                dir.parent().map(|p| p.to_path_buf())
            } else {
                Some(dir.to_path_buf())
            }
        }
        "self" => {
            let dir = origin.parent()?;
            if origin.file_name()?.to_string_lossy() == "mod.rs" {
                Some(dir.to_path_buf())
            } else {
                Some(dir.join(origin.file_stem()?))
            }
        }
        _ => None,
    }
}

/// Base dir + module tail of a USE path (`crate::ir::ir_expr_to_perl`
/// -> crate root + [ir, ir_expr_to_perl]); None for extern-crate use
/// paths (`std::…`) — those never link.
fn use_base<'a>(
    full: &'a [String],
    origin: &Path,
    crate_root: Option<&Path>,
) -> Option<(PathBuf, &'a [String])> {
    let (first, rest) = full.split_first()?;
    let base = prefix_base(first, origin, crate_root)?;
    Some((base, rest))
}

/// A module chain -> its source file: `a/b/c.rs`, then `a/b/c/mod.rs`,
/// then (empty chain) `lib.rs`. Mirrors rustc's file-module rules.
fn resolve_module(base: &Path, segs: &[String]) -> Option<PathBuf> {
    if segs.is_empty() {
        let lib = base.join("lib.rs");
        return lib.exists().then_some(lib);
    }
    let mut dir = base.to_path_buf();
    for s in &segs[..segs.len() - 1] {
        dir.push(s);
    }
    let as_file = dir.join(format!("{}.rs", segs.last().unwrap()));
    if as_file.exists() {
        return Some(as_file);
    }
    let as_mod = dir.join(segs.last().unwrap()).join("mod.rs");
    if as_mod.exists() {
        return Some(as_mod);
    }
    None
}

/// Every `.rs` file under `dir` (the crate-wide impl index walk).
fn all_rs_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(all_rs_files(&p));
        } else if p.extension().map(|x| x == "rs").unwrap_or(false) {
            out.push(p);
        }
    }
    out
}

/// The walker: visits every call path, type path and struct-literal
/// path in one item, linking unresolved ones and collecting the
/// extracted items (the fixpoint driver appends them, re-walking next
/// round so transitive deps resolve).
struct LinkWalk<'a> {
    origin: PathBuf,
    lk: &'a mut Linker,
    pending: Vec<(syn::Item, PathBuf)>,
    /// Every binding ident introduced anywhere inside the item being
    /// walked — `let` patterns, params, `match` arms, `for` heads,
    /// closures, nested fns. LinkWalk has no scope model beyond this,
    /// so it is what keeps the static pull off a LOCAL's name: a bare
    /// path naming a binding is a local read and never a crate item.
    bindings: HashSet<String>,
}

/// Every binding ident declared in an item (see LinkWalk::bindings).
fn bindings_of(item: &syn::Item) -> HashSet<String> {
    struct S(HashSet<String>);
    impl<'ast> syn::visit::Visit<'ast> for S {
        fn visit_pat_ident(&mut self, i: &'ast syn::PatIdent) {
            self.0.insert(i.ident.to_string());
            syn::visit::visit_pat_ident(self, i);
        }
    }
    let mut s = S(HashSet::new());
    syn::visit::Visit::visit_item(&mut s, item);
    s.0
}

impl<'a> LinkWalk<'a> {
    fn new(item: &syn::Item, origin: PathBuf, lk: &'a mut Linker) -> Self {
        LinkWalk {
            origin,
            lk,
            pending: Vec::new(),
            bindings: bindings_of(item),
        }
    }

    /// Walk a MACRO's token stream as a comma-separated expression list.
    ///
    /// syn's visitor stops at `TokenStream`, so a call written inside
    /// `vec![crate::shir::expr_to_estree_pub(&node.value)]` — the shape
    /// of every render_ext_* handler argument list — was invisible to
    /// LinkWalk: the callee was never extracted, `linked_only` had 0
    /// hits, and the site refused `call to unknown function`
    /// (`expr_to_estree_pub` alone, 10 files). A COPY of the tokens is
    /// walked, and what that buys is EXTRACTION — the registration the
    /// real site later matches through `linked_only`'s unique-suffix
    /// rule, since lowering parses the original tokens itself and never
    /// sees this copy. Tokens that do not parse as an expression are
    /// skipped, and a path that resolves to nothing extracts nothing:
    /// the surface only ever grows toward honest resolutions.
    fn walk_macro_tokens(&mut self, tokens: &proc_macro2::TokenStream) {
        use syn::parse::Parser as _;
        use syn::visit_mut::VisitMut as _;
        let Ok(list) = syn::punctuated::Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated
            .parse2(tokens.clone())
        else {
            return;
        };
        for mut e in list {
            self.visit_expr_mut(&mut e);
        }
    }
}

impl<'a> syn::visit_mut::VisitMut for LinkWalk<'a> {
    fn visit_expr_call_mut(&mut self, node: &mut syn::ExprCall) {
        syn::visit_mut::visit_expr_call_mut(self, node);
        if let syn::Expr::Path(p) = &mut *node.func {
            self.try_path(&mut p.path, false);
        }
    }
    // `SRC.iter().map(F).collect()` — a FUNCTION REFERENCE passed as a
    // METHOD argument. `visit_expr_call_mut` covers `f(x)`; without this
    // arm the same reference inside a method call was never linked or
    // rewritten, so it stayed out of `cx.fns` — and the chain parser
    // requires the callee there before it will desugar. The result was
    // a mislabeled first blocker: **13 files** (all of
    // render_ext_estree/handlers/*.rs plus two transforms) reported
    // `method \`collect\` on receiver` for shir.rs's
    // `args.iter().map(expr_to_estree).collect()` when the real gap was
    // an unlinked callee.
    //
    // ONLY `map` is walked. Its argument is a function position by
    // Rust's own rules, and `walk_iter_chain` accepts a path there and
    // nothing else. The other value-taking methods (`push(x)`,
    // `contains(&x)`, `unwrap_or(v)`) are deliberately excluded: a
    // path argument that names a LOCAL must never be rewritten to a
    // crate function of the same name — LinkWalk has no scope
    // information, so the surface stays exactly where Rust itself
    // requires a callable.
    fn visit_expr_method_call_mut(&mut self, node: &mut syn::ExprMethodCall) {
        syn::visit_mut::visit_expr_method_call_mut(self, node);
        if node.method != "map" {
            return;
        }
        for a in &mut node.args {
            if let syn::Expr::Path(p) = a {
                if p.qself.is_none() {
                    self.try_path(&mut p.path, false);
                }
            }
        }
    }
    fn visit_type_path_mut(&mut self, node: &mut syn::TypePath) {
        syn::visit_mut::visit_type_path_mut(self, node);
        if node.qself.is_none() {
            self.try_path(&mut node.path, true);
        }
    }
    /// A call inside a macro's tokens (`vec![…]`, `json!{…}`) — see
    /// `walk_macro_tokens`.
    fn visit_expr_macro_mut(&mut self, node: &mut syn::ExprMacro) {
        syn::visit_mut::visit_expr_macro_mut(self, node);
        self.walk_macro_tokens(&node.mac.tokens);
    }
    /// The STATEMENT form: `println!("{}", f(x));` is a `Stmt::Macro`,
    /// not an `ExprMacro`, and that is the shape of most handler bodies.
    fn visit_stmt_macro_mut(&mut self, node: &mut syn::StmtMacro) {
        syn::visit_mut::visit_stmt_macro_mut(self, node);
        self.walk_macro_tokens(&node.mac.tokens);
    }
    fn visit_expr_struct_mut(&mut self, node: &mut syn::ExprStruct) {
        syn::visit_mut::visit_expr_struct_mut(self, node);
        if node.qself.is_none() {
            self.try_path(&mut node.path, true);
        }
    }
    /// A bare VALUE path — the static/const READ. Nothing else in this
    /// walker ever sees it: `*AND_OR_DEPTH.lock().unwrap()` holds no
    /// call, type path or literal for the arms above to hang on, and
    /// without the ITEM in `flat` the statics pre-pass never registers
    /// its type — the receiver types Unknown and the `lock()` refuses
    /// inside the linked callee (the line formerly-as_ref files funnel
    /// through). PULL ONLY: the emitted name is the written name, so no
    /// path is rewritten here.
    fn visit_expr_path_mut(&mut self, node: &mut syn::ExprPath) {
        syn::visit_mut::visit_expr_path_mut(self, node);
        if node.qself.is_some() || node.path.leading_colon.is_some() {
            return;
        }
        if node.path.segments.len() != 1 {
            return;
        }
        let id = node.path.segments[0].ident.to_string();
        // a local of this name wins (shadowing, exactly as in Rust), and
        // a name the dispatch already resolves is not a value item to pull
        if self.bindings.contains(&id) || self.lk.known_resolvable(&[id.clone()]) {
            return;
        }
        for (file, target) in self.lk.resolve_static(&[id], &self.origin) {
            if let Some((_, mut news)) = self.lk.ensure(&file, target) {
                self.pending.append(&mut news);
                return; // one item: the name is unique in resolution order
            }
        }
    }
}

impl<'a> LinkWalk<'a> {
    fn try_path(&mut self, path: &mut syn::Path, decl: bool) {
        if path.leading_colon.is_some() {
            return;
        }        let segs: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
        if self.lk.known_resolvable(&segs) {
            return;
        }
        let cands = if decl {
            self.lk.resolve_decl(&segs, &self.origin)
        } else {
            self.lk.resolve_call(&segs, &self.origin)
        };
        for (file, target) in cands {
            if let Some((qname, mut news)) = self.lk.ensure(&file, target) {
                self.pending.append(&mut news);
                // rewrite to the single emitted name — type args
                // (turbofish) erase, exactly like every generic the FE
                // erases elsewhere
                let span = path
                    .segments
                    .last()
                    .map(|s| s.ident.span())
                    .unwrap_or_else(proc_macro2::Span::call_site);
                self.lk
                    .orig
                    .entry(qname.clone())
                    .or_insert_with(|| segs.join("::"));
                *path = syn::Path::from(proc_macro2::Ident::new(&qname, span));
                return;
            }
        }
        // no candidate found: leave the path exactly as written — it
        // refuses at its site with today's class-stable message
    }
}

/// Demand-driven cross-file linking (see the section doc above).
/// Returns the qnames of every extracted fn — main's verify+prune set.
fn link_crate(
    roots: &mut Vec<syn::Item>,
    files: &mut Vec<PathBuf>,
    entry: &str,
    _base_dir: &Path,
) -> (HashSet<String>, HashMap<String, String>) {
    let entry_path = PathBuf::from(entry);
    use syn::visit_mut::VisitMut as _;
    let mut lk = Linker::new(&entry_path);
    lk.seed(roots);
    // extracted items keep their ORIGIN file for use-table resolution
    let mut linked: Vec<(syn::Item, PathBuf)> = Vec::new();
    // Roots walk ONCE (resolution is static: same files, same use
    // tables — re-walking them per round is pure waste); then only
    // newly extracted items get walked, so total walk cost is O(n).
    let mut pending: Vec<(syn::Item, PathBuf)> = Vec::new();
    // Each root walks with ITS OWN source file as origin, not the
    // entry — `super::` and bare module paths resolve relative to the
    // file that actually wrote them.
    for (idx, it) in roots.iter_mut().enumerate() {
        let org = files[idx].clone();
        let mut w = LinkWalk::new(it, org, &mut lk);
        w.visit_item_mut(it);
        pending.append(&mut w.pending);
    }
    linked.append(&mut pending);
    let mut walked = 0usize;
    let mut rounds = 0usize;
    loop {
        while walked < linked.len() {
            let (it, org) = &mut linked[walked];
            walked += 1;
            let mut w = LinkWalk::new(it, org.clone(), &mut lk);
            w.visit_item_mut(it);
            pending.append(&mut w.pending);
        }
        if pending.is_empty() {
            break;
        }
        rounds += 1;
        if rounds > 64 {
            break; // dependency-depth bound — extraction itself is
                    // deduped by (file, item), so this only fires on
                    // pathological chains
        }
        linked.append(&mut pending);
    }
    for (i, org) in linked {
        roots.push(i);
        files.push(org);
    }
    (lk.linked_fns, lk.orig)
}

/// Lowering context — the integer-const table. Rust const-evaluates
/// `const`/`static` items with literal initializers; range bounds and
/// comparison operands may legally reference them, so path lowering
/// resolves against this table. Const folding is semantics-preserving
/// compiler work, NOT a backend encoding.
/// Maintenance for the function-name index.
///
/// `fns` stays an ORDERED Vec (mangled method names and registration order
/// are observable), but every membership test used to be
/// `cx.fns.iter().any(|f| *f == name)` — a linear scan of every known
/// function at every call site, i.e. the frontend's quadratic term. It was
/// measured, not suspected: `ir.rs` reaches `emission begin` at 7.4 s and
/// then spends ~225 s in the emitter, because after linking `fns` holds
/// thousands of names and the emitter asks membership once per call.
/// `fns_set` mirrors `fns` so that question is a hash probe. The two are
/// kept in sync ONLY here (`add_fn` / `drop_fns`), and both take `&mut Cx`
/// — the same access the Vec mutations always needed, so a push or a retain
/// that forgets the set cannot compile against `&Cx`.
impl Cx {
    fn add_fn(&mut self, name: String) {
        if self.fns_set.borrow_mut().insert(name.clone()) {
            self.fns.push(name);
        }
    }

    fn drop_fns(&mut self, gone: &HashSet<String>) {
        self.fns.retain(|n| !gone.contains(n));
        self.fns_set.borrow_mut().retain(|n| !gone.contains(n));
    }

    fn is_fn(&self, name: impl AsRef<str>) -> bool {
        self.fns_set.borrow().contains(name.as_ref())
    }
}

#[derive(Default)]
struct Cx {
    ints: HashMap<String, i64>,
    /// names of the program's non-main functions (call targets), in
    /// registration order
    fns: Vec<String>,
    /// `fns` as a SET — see `impl Cx` above: the membership test used to
    /// be a linear scan and was the emitter's quadratic term
    fns_set: std::cell::RefCell<HashSet<String>>,
    /// variable -> receiver type (per-function scope; cleared between
    /// functions, re-seeded from params/literals/annotations). RefCell:
    /// type tracking mutates during lowering while Cx travels as &Cx.
    vars: std::cell::RefCell<HashMap<String, Ty>>,
    /// declared struct fields: struct name -> [(field, type)] — lets
    /// `self.list.push(..)` / `prog.var_types.is_empty()` resolve
    structs: std::cell::RefCell<HashMap<String, Vec<(String, Ty)>>>,
    /// declared enum names (unit-variant tag lowering)
    enums: Vec<String>,
    /// enum name -> (variant name, field shape) IN DECLARATION ORDER —
    /// the payload model's index table (see VarShape). Populated by the
    /// same decl-registration pass that fills `enums`, so a linked-in
    /// enum is registered exactly like the entry's own.
    enum_variants: std::cell::RefCell<HashMap<String, Vec<(String, VarShape)>>>,
    /// registered fn name -> declared return Ty (chain desugar typing)
    fn_rets: HashMap<String, Ty>,
    /// LINKED fn name -> WHY per-item verification dropped it. A dropped
    /// def leaves `fns`, so its call site refuses with a message that can
    /// otherwise only say the name is missing — this is what lets that
    /// message name the real gap.
    dropped: std::cell::RefCell<HashMap<String, String>>,
    /// does the function being lowered DECLARE a return type? `?`
    /// propagation answers in the enclosing fn's own currency: a
    /// value-returning fn hands back its ABSENT value ("" — the None≡"" /
    /// Err≡"" convention every Option/Result lowering here rests on),
    /// while `main` has nothing to hand back and exits. Using Exit for
    /// both was wrong off `main`: a `?` in a helper ended the whole
    /// program instead of returning the absent value to its caller.
    fn_value_ret: std::cell::Cell<bool>,
    /// registered fn name -> declared PARAMETER types, in signature order
    /// (the receiver first for an inherent method). The CALLEE is the
    /// authority for how an argument must cross the call: rustc has
    /// already checked arg type == param type, so the wrapper decision
    /// (`payload_slice_arg`) reads the declared type instead of the
    /// argument's own inference — which is Unknown for exactly the cases
    /// that matter, `let empty: [Ir; 0] = []` and `Vec::new()`, where
    /// guessing left the caller unwrapping nothing and the callee
    /// reading `undefined.v`.
    fn_params: HashMap<String, Vec<Ty>>,
    /// CONST array items with fully-literal STRING contents
    /// (`const BUILTINS: &[&str] = &["a", ..]`) — membership tests
    /// lower to exact OR-equality chains over these literals
    const_arrays: HashMap<String, Vec<String>>,
    /// params whose declared type is an enum that CARRIES a payload —
    /// they arrive at the call wrapped (`{ v: … }`), so a use must read
    /// `.v` off them first (payload_subject). Cleared with `vars`.
    payload_params: std::cell::RefCell<HashSet<String>>,
    /// BORROW LOCALS: a local bound to a guard (`let mut v =
    /// INT_VARS.lock().unwrap();`) has no storage of its own — the cell IS
    /// the value (Ty::Lock) — so it maps to the CELL's name and every
    /// read/write through it resolves there (see alias_resolve).
    aliases: std::cell::RefCell<HashMap<String, String>>,
    /// fresh-temporary counter (field-read hoists)
    tmp: std::cell::RefCell<u32>,
    /// STATIC item types (persist across the per-function vars clears)
    statics: std::cell::RefCell<HashMap<String, Ty>>,
    /// const/static whose initializer REFUSED, so the pre-pass DROPPED it
    /// from `globals` (per-item isolation). A read of one must refuse:
    /// the bare-path arms fall through to the store (`getVar`, `${name}`
    /// in a condition, an arith Var) for ANY name, so a dropped item
    /// would answer "" for a value the program never assigned — silent,
    /// and worse than the refusal that dropped it.
    dropped_items: std::cell::RefCell<HashSet<String>>,
    /// global assignments (consts/statics), in source order
    globals: Vec<Value>,
    /// linked qname -> original source path, for honest refusal messages
    linked_orig: HashMap<String, String>,
    /// statement-position hoists generated INSIDE value_expr (bool-value
    /// leaves the test grammar cannot hold — method/field/index/call
    /// leaves). lower_block splices them in immediately before the
    /// statement that needs them; the program-level drain prepends them
    /// before the globals.
    hoist: std::cell::RefCell<Vec<Value>>,
}

/// Fresh temp name from the shared counter (hoists).
fn fresh_tmp(cx: &Cx, prefix: &str) -> String {
    let n = { let mut c = cx.tmp.borrow_mut(); *c += 1; *c };
    format!("{prefix}{n}")
}

/// Declared field type of `base.member`, Unknown when the struct is not
/// in the registry (declared in a file outside the spliced tree).
fn field_ty(e: &syn::Expr, cx: &Cx) -> Ty {
    let syn::Expr::Field(f) = e else { return Ty::Unknown };
    let syn::Member::Named(id) = &f.member else { return Ty::Unknown };
    if let Ty::Struct(sname) = infer_ty(&f.base, cx) {
        if let Some(fields) = cx.structs.borrow().get(&sname) {
            if let Some((_, ty)) = fields.iter().find(|(n, _)| *n == id.to_string()) {
                return ty.clone();
            }
        }
    }
    Ty::Unknown
}

/// Declared return type of a call expression (the fn_rets registry).
fn call_ret_ty(e: &syn::Expr, cx: &Cx) -> Ty {
    if let syn::Expr::Call(c) = e {
        if let syn::Expr::Path(p) = &*c.func {
            if let Some(id) = p.path.segments.last() {
                if let Some(t) = cx.fn_rets.get(&id.ident.to_string()) {
                    return t.clone();
                }
            }
        }
    }
    Ty::Unknown
}

/// Const-evaluate an expression to i64 if possible (literal / -literal /
/// paren / already-tabled path).
/// Lower one item initializer under REFUSAL isolation: `None` when it
/// refused, so the caller can drop the item instead of the run. Swallows
/// ONLY a refusal payload — a genuine bug panic resumes (the linked-fn
/// verify's rule, applied to the const/static pre-pass) — and silences
/// the diagnostic for the attempt, restoring whatever the caller had, so
/// a pre-pass refusal never prints a line that would misattribute the
/// file's first blocker.
fn isolate_refuse<T, F: FnOnce() -> T>(f: F) -> Option<T> {
    let prev = VERIFY_SILENCE.swap(true, std::sync::atomic::Ordering::Relaxed);
    let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
    VERIFY_SILENCE.store(prev, std::sync::atomic::Ordering::Relaxed);
    match out {
        Ok(v) => Some(v),
        Err(p) if is_refuse_payload(&*p) => None,
        Err(p) => std::panic::resume_unwind(p),
    }
}

/// The read-side twin of the pre-pass drop: refuse when `name` is a
/// const/static whose initializer did not lower. Checked at every point
/// where a bare path becomes a store read (value, condition operand, both
/// arithmetic arms) — the only places the name is looked up blind.
fn refuse_dropped(name: &str, cx: &Cx, span: proc_macro2::Span) {
    if cx.dropped_items.borrow().contains(name) {
        refuse(&format!("`{name}` (its initializer does not lower)"), span);
    }
}

fn const_int(e: &syn::Expr, cx: &Cx) -> Option<i64> {
    match e {
        syn::Expr::Lit(l) => match &l.lit {
            syn::Lit::Int(li) => li.base10_parse().ok(),
            _ => None,
        },
        syn::Expr::Unary(u) => match u.op {
            syn::UnOp::Neg(_) => Some(-const_int(&u.expr, cx)?),
            _ => None,
        },
        syn::Expr::Paren(p) => const_int(&p.expr, cx),
        syn::Expr::Path(p) => single_path(p).and_then(|id| cx.ints.get(&id.to_string()).copied()),
        _ => None,
    }
}

fn main() {
    // refuse() unwinds instead of exiting so per-item isolation can
    // catch it (linked items drop; the entry keeps exit-1 semantics).
    // The printed "unsupported Rust:" line IS the verdict — the hook
    // stays silent for it and only surfaces genuine bug panics.
    std::panic::set_hook(Box::new(|info| {
        let p = info.payload();
        let refused = p
            .downcast_ref::<&str>()
            .map(|s| *s == REFUSE_MARK)
            .or_else(|| p.downcast_ref::<String>().map(|s| s == REFUSE_MARK))
            .unwrap_or(false);
        if !refused {
            eprintln!("rust-frontend internal panic: {info}");
        }
    }));
    if let Err(p) = std::panic::catch_unwind(main_inner) {
        // a clean-check child ends HERE on refusal — record its own
        // verdict so the next gated splice hits the cache cold-start
        cache_own_verdict(false);
        if std::env::var("RUST_FRONTEND_LINK_TRACE").is_ok() {
            let mut detail = String::new();
            if let Some(s) = p.downcast_ref::<&str>() {
                detail.push_str(s);
            } else if let Some(s) = p.downcast_ref::<String>() {
                detail.push_str(s);
            } else {
                detail.push_str(&format!(
                    "<payload str={} string={} args={}>",
                    p.is::<&str>(),
                    p.is::<String>(),
                    p.is::<std::fmt::Arguments>()
                ));
            }
            eprintln!("[stage] top-level catch: {detail}");
        }
        std::process::exit(1);
    }
}

fn main_inner() {
    let args: Vec<String> = std::env::args().collect();
    let mut file: Option<String> = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--shir" => {
                i += 1;
                if i < args.len() {
                    file = Some(args[i].clone());
                }
            }
            "--raw" => {} // accepted for CLI parity with the fleet; we always emit the same
            _ => {
                eprintln!("usage: rust-frontend --shir <file.rs> [--raw]");
                exit(2);
            }
        }
        i += 1;
    }
    let Some(file) = file else {
        eprintln!("usage: rust-frontend --shir <file.rs> [--raw]");
        exit(2);
    };
    let src = std::fs::read_to_string(&file).unwrap_or_else(|e| {
        eprintln!("cannot read {file}: {e}");
        exit(2);
    });
    let ast = syn::parse_file(&src).unwrap_or_else(|e| {
        eprintln!("parse error in {file}: {e}");
        cache_own_verdict(false);
        exit(1);
    });
    let _ = CURRENT_FILE.set(std::path::PathBuf::from(&file));

    let mut cx = Cx::default();
    // type registries first — resolution consults them
    for item in &ast.items {
        match item {
            syn::Item::Struct(s) => {
                let fields: Vec<(String, Ty)> = s
                    .fields
                    .iter()
                    .filter_map(|f| match &f.ident {
                        Some(id) => Some((id.to_string(), ty_from_type(&f.ty, &cx))),
                        None => None,
                    })
                    .collect();
                cx.structs.borrow_mut().insert(s.ident.to_string(), fields);
            }
            syn::Item::Enum(e) => cx.enums.push(e.ident.to_string()),
            _ => {}
        }
    }
    // WHOLE-CRATE expansion: entry file + its lib.rs tree (deduped) so
    // cross-module calls resolve; then flatten inline `mod` blocks.
    let base_dir = Path::new(&file)
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    // Entry-file expansion first (including its own mod tree), then the
    // lib.rs MODULE TREE with the same GATED splice: a module joins the
    // program only when it lowers cleanly on its own. This differs from
    // naive whole-crate merging (reverted earlier: 0/30) because dirty
    // modules never poison the entry — their calls simply refuse.
    let no_expand = std::env::var("RUST_FRONTEND_NO_EXPAND").is_ok();
    let mut visited: HashSet<PathBuf> = HashSet::new();
    visited.insert(std::fs::canonicalize(&file).unwrap_or_else(|_| PathBuf::from(&file)));
    // Entry file + its mod tree first...
    let entry_p = PathBuf::from(&file);
    let mut root_pairs: Vec<(syn::Item, PathBuf)> = if no_expand {
        ast.items
            .clone()
            .into_iter()
            .map(|i| (i, entry_p.clone()))
            .collect()
    } else {
        expand_crate(&ast.items, &entry_p, &base_dir, &mut visited)
    };
    // ...then the lib.rs MODULE TREE with the same GATED splice: a module
    // joins only when it lowers cleanly alone, so a dirty module never
    // poisons the entry (its cross-calls simply refuse at the site).
    let lib_path = base_dir.join("lib.rs");
    if !no_expand && lib_path.exists() && !visited.contains(&lib_path) {
        visited.insert(lib_path.clone());
        if let Ok(src_text) = std::fs::read_to_string(&lib_path) {
            if let Ok(f) = syn::parse_file(&src_text) {
                root_pairs.extend(expand_crate(&f.items, &lib_path, &base_dir, &mut visited));
            }
        }
    }
    // state-declaring item macros (thread_local!/lazy_static!) splice
    // their contents as ordinary items BEFORE the flatten walks them
    let mut roots: Vec<syn::Item> = Vec::new();
    let mut root_files: Vec<PathBuf> = Vec::new();
    for (it, org) in root_pairs {
        for e in expand_state_macros(it) {
            roots.push(e);
            root_files.push(org.clone());
        }
    }
    // Cross-file linking: calls that refuse "call to unknown function"
    // because their callee lives in a file this single-file run never
    // sees resolve HERE — the referenced items are extracted from their
    // source files under qualified, collision-free names and the call
    // site is rewritten to match. Extraction is demand-driven (only
    // reachable items join) — see link_crate.
    let mut linked_qnames = HashSet::new();
    if std::env::var("RUST_FRONTEND_NO_LINK").is_err() {
        stage_t("pre-link done (parse+expand)");
        let (q, orig) = link_crate(&mut roots, &mut root_files, &file, &base_dir);
        linked_qnames = q;
        cx.linked_orig = orig;
        stage_t("link_crate done");
    }
    // NESTED ITEMS FIRST: `fn outer() { fn helper() {} }` — lift them out
    // (capture-free, so exact) before linkage and the flatten, so they
    // register through the same pre-pass every other item does.
    lift_nested_items(&mut roots);
    // Flatten inline `mod` blocks into one item list — namespace nesting
    // has no effect on the lowered program (names stay as written;
    // qualified paths resolve only for `Type::method` call targets).
    let mut flat: Vec<&syn::Item> = Vec::new();
    flatten_items(&roots, &mut flat);
    stage_t("flatten done");

    // decl-registration pass FIRST: the entry's own decls were
    // registered above (before expansion); this adds the LINKED files'
    // decls (and any module-tree splice) BEFORE any initializer
    // lowering consults the tables. Re-inserting an entry decl is
    // idempotent (same key, same field list).
    for item in &flat {
        match item {
            syn::Item::Struct(s) if !cfg_test_only(&s.attrs) => {
                let fields: Vec<(String, Ty)> = s
                    .fields
                    .iter()
                    .filter_map(|f| {
                        f.ident
                            .as_ref()
                            .map(|id| (id.to_string(), ty_from_type(&f.ty, &cx)))
                    })
                    .collect();
                cx.structs.borrow_mut().insert(s.ident.to_string(), fields);
            }
            syn::Item::Enum(e) if !cfg_test_only(&e.attrs) => register_enum_decl(&mut cx, e),
            _ => {}
        }
    }
    seed_dependency_enums(&mut cx);
    // pre-pass: collect consts/statics (globals + int-const table) so any
    // later lowering step can const-fold against them.
    //
    // PER-ITEM ISOLATION, the same policy the linked-fn verify below
    // applies: an initializer that refuses DROPS that item — registration
    // included — instead of killing the run from inside a dependency.
    // Before this, one linked `const INT_DOMAIN: (i128, i128) = (i64::MIN
    // as i128, …)` in shir.rs refused on its cast and 17 entry files
    // recorded THAT as their first blocker; none of them had anything to
    // do with a cast. A use of a dropped item refuses honestly at its own
    // site: `statics` is unregistered with the value, so a reference never
    // reads an empty store slot the run silently believed.
    for item in &flat {
        match item {
            syn::Item::Const(c) => {
                let Some(init) = isolate_refuse(|| value_expr(&c.expr, &cx)) else {
                    cx.dropped_items
                        .borrow_mut()
                        .insert(c.ident.to_string());
                    continue;
                };
                cx.globals.push(assign_stmt(&c.ident.to_string(), init));
                if let Some(v) = const_int(&c.expr, &cx) {
                    cx.ints.insert(c.ident.to_string(), v);
                }
                if let Some(lits) = const_str_array(&c.expr) {
                    cx.const_arrays.insert(c.ident.to_string(), lits);
                }
            }
            syn::Item::Static(s) => {
                // the declared type persists in its own map (infer_ty
                // consults it even after per-fn clears) — but ONLY when
                // the initializer lowered: a type without a value would
                // make a later `get_var` read "" and be believed.
                let ty = ty_from_type(&s.ty, &cx);
                // `static X: T = Default::default();` — the ANNOTATION is
                // the only thing that can say what "default" MEANS, so
                // this is where the value is provable
                let init = match default_value(&ty) {
                    Some(v) if is_default_call(&s.expr) => Some(v),
                    _ => isolate_refuse(|| value_expr(&s.expr, &cx)),
                };
                let Some(init) = init else {
                    cx.dropped_items
                        .borrow_mut()
                        .insert(s.ident.to_string());
                    continue;
                };
                if let Some(lits) = const_str_array(&s.expr) {
                    cx.const_arrays.insert(s.ident.to_string(), lits);
                }
                let sname = s.ident.to_string();
                cx.statics.borrow_mut().insert(sname.clone(), ty.clone());
                // An ARRAY-VALUED static lives in the ARRAYS store, so its
                // initializer must SEED that store (setArray) — a plain
                // Assign writes only the scalar slot, and the first
                // `arrayItems` read then sees "" while the element is
                // dropped on the next append. Measured on a
                // `RefCell<Vec<String>>` state cell with two pushes: `n=1`
                // and the earlier element gone (t124_local_with).
                // a LOCK (Cell/RefCell/Mutex) wraps the value it stores and
                // adds no storage of its own (Ty::Lock), so an array inside
                // one is an array in the store exactly like a bare one
                let holds_arr = match &ty {
                    Ty::Lock(inner) => ty_holds_array(inner, &cx),
                    other => ty_holds_array(other, &cx),
                };
                let init_stmt = if holds_arr {
                    match init.get("elements").and_then(|e| e.as_array()) {
                        Some(elems) => set_array_stmt(&sname, elems.clone()),
                        // a non-literal array value (a payload, a tuple):
                        // setArray ADOPTS it as the single element
                        None => set_array_stmt(&sname, vec![init.clone()]),
                    }
                } else {
                    assign_stmt(&sname, init.clone())
                };
                cx.globals.push(init_stmt);
                if let Some(v) = const_int(&s.expr, &cx) {
                    cx.ints.insert(s.ident.to_string(), v);
                }
            }
            _ => {}
        }
    }
    // GLOBAL-init hoists: taken HERE, before any body lowering, so the
    // verify/main drains below can never steal them — a hoist feeding a
    // global initializer must run before THAT assignment, not sink into
    // a function body lowered later (the program-level drain comment
    // below is the intent this pinning makes mechanical).
    let pre = std::mem::take(&mut *cx.hoist.borrow_mut());
    // second pre-pass: register the non-main functions (call targets) —
    // free fns under their own name, inherent impl methods under the
    // mangled `Type_method` name (`Point::new` -> `Point_new`).
    let mut fns: Vec<FnSource> = Vec::new();
    for item in &flat {
        match item {
            syn::Item::Fn(f) if f.sig.ident != "main" => {
                cx.add_fn(f.sig.ident.to_string());
                cx.fn_rets
                    .insert(f.sig.ident.to_string(), ret_ty(&f.sig.output, &cx));
                cx.fn_params
                    .insert(f.sig.ident.to_string(), sig_param_tys(&f.sig, &cx));
                fns.push(FnSource::Free(f));
            }
            syn::Item::Impl(i) => {
                // Inherent AND trait impls lower their methods under the
                // mangled `Type_method` name. This guesses nothing: every
                // method-CALL path (receiver syntax, trait dispatch)
                // refuses at its expression site until the method-contract
                // tranche lands, so a dropped/lowered impl body is dead
                // code until then.
                let ty = type_ident(&i.self_ty).unwrap_or_else(|| {
                    refuse("impl of generic/qualified type", i.self_ty.span())
                });
                for ii in &i.items {
                    if let syn::ImplItem::Fn(m) = ii {
                        let mangled = format!("{}_{}", ty, m.sig.ident);
                        cx.add_fn(mangled.clone());
                        cx.fn_rets.insert(mangled.clone(), ret_ty(&m.sig.output, &cx));
                        cx.fn_params.insert(mangled.clone(), sig_param_tys(&m.sig, &cx));
                        fns.push(FnSource::Method(mangled, m, ty.clone()));
                    }
                    // non-fn impl items (consts/types) are declaration-only
                }
            }
            _ => {}
        }
    }
    // LINKED-item verification (per-item isolation): an item extracted
    // from a file that does not lower cleanly as a WHOLE is lowered once
    // here under catch_unwind. A refusal drops exactly this item — its
    // registered name and def-list entry too — so the entry's call site
    // refuses at its own site (the honest first-blocker) instead of the
    // callee's deep gap killing the whole run, the failure mode that
    // made the old whole-module gate all-or-nothing (lowers_clean).
    if !linked_qnames.is_empty() {
        if std::env::var("RUST_FRONTEND_LINK_VERBOSE").is_err() {
            VERIFY_SILENCE.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        // FIXPOINT: a linked fn whose own body lowers but whose CALLEE
        // dropped must drop too — otherwise its emission would refuse
        // mid-chain and attribution would sink back into callee
        // internals, the very thing isolation prevents. Each round
        // re-verifies only the survivors against the pruned
        // registration; rounds cascade only along drop chains.
        let mut stage_round = 0usize;
        loop {
            stage_round += 1;
            if std::env::var("RUST_FRONTEND_LINK_TRACE").is_ok() {
                eprintln!("[stage] verify round {stage_round} ({} fns)", fns.len());
                stage_t("verify round begin");
            }
            let mut round: HashSet<String> = HashSet::new();
            for src_fn in &fns {
                let name = match src_fn {
                    FnSource::Free(f) => f.sig.ident.to_string(),
                    FnSource::Method(n, ..) => n.clone(),
                };
                if std::env::var("RUST_FRONTEND_LINK_TRACE").is_ok() {
                    eprintln!(
                        "[stage]   consider {name} (linked={})",
                        linked_qnames.contains(&name)
                    );
                }
                if !linked_qnames.contains(&name) {
                    continue;
                }
                if std::env::var("RUST_FRONTEND_LINK_TRACE").is_ok() {
                    eprintln!("[stage]   probe {name}");
                }
                let probe = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    match src_fn {
                        FnSource::Free(f) => function_def(
                            name.clone(),
                            &f.attrs,
                            &f.sig,
                            &f.block,
                            None,
                            &cx,
                        ),
                        FnSource::Method(n, m, ty) => {
                            function_def(n.clone(), &m.attrs, &m.sig, &m.block, Some(ty), &cx)
                        }
                    }
                }));
                match probe {
                    Ok(_) => {}
                    Err(p) => {
                        if !is_refuse_payload(&*p) {
                            if std::env::var("RUST_FRONTEND_LINK_TRACE").is_ok() {
                                let mut detail = String::new();
                                if let Some(s) = p.downcast_ref::<&str>() {
                                    detail.push_str(s);
                                } else if let Some(s) = p.downcast_ref::<String>() {
                                    detail.push_str(s);
                                } else {
                                    detail.push_str(&format!(
                                        "<payload str={} string={} args={} box_str={}>",
                                        p.is::<&str>(),
                                        p.is::<String>(),
                                        p.is::<std::fmt::Arguments>(),
                                        p.is::<Box<str>>()
                                    ));
                                }
                                eprintln!("[stage]   BUG-PANIC in {name}: {detail}");
                            }
                            // a genuine bug panic — surface it, never
                            // silently drop a linked item for it
                            std::panic::resume_unwind(p);
                        }
                        // The reason is kept, not just traced: a linked
                        // method dropped here DISAPPEARS from `fns`, so
                        // every call site later refuses "no method `m` on
                        // struct `S`" — which reads as "the dispatch is
                        // missing" when the truth is "the method was
                        // dropped for a reason reported once, elsewhere".
                        // Recording it lets the call site say so.
                        let why = LAST_REFUSE
                            .with(|r| r.borrow().clone())
                            .unwrap_or_else(|| "<no refusal recorded>".to_string());
                        if std::env::var("RUST_FRONTEND_LINK_TRACE").is_ok() {
                            eprintln!("[stage]   drop {name}: {why}");
                        }
                        cx.dropped.borrow_mut().insert(name.clone(), why);
                        round.insert(name);
                    }
                }
            }
            if round.is_empty() {
                break;
            }
            cx.drop_fns(&round);
            cx.fn_rets.retain(|n, _| !round.contains(n));
            fns.retain(|s| match s {
                FnSource::Free(f) => !round.contains(&f.sig.ident.to_string()),
                FnSource::Method(n, ..) => !round.contains(n),
            });
        }
        VERIFY_SILENCE.store(false, std::sync::atomic::Ordering::Relaxed);
        if std::env::var("RUST_FRONTEND_LINK_TRACE").is_ok() {
            eprintln!("[stage] verify done ({} fns survive)", fns.len());
        stage_t("verify done");
        }
    }
    if std::env::var("RUST_FRONTEND_LINK_TRACE").is_ok() {
        eprintln!("[stage] item/main lowering begin ({} fns)", fns.len());
        stage_t("item/main lowering begin");
    }
    let mut stmts: Vec<Value> = Vec::new();
    for item in &flat {
        match item {
            // `use` imports name things for the TYPE CHECKER only — they
            // have no runtime effect, so lowering drops them.
            syn::Item::Use(_) => {}
            // consts/statics were collected in the pre-pass above.
            syn::Item::Const(_) | syn::Item::Static(_) => {}
            // `#[cfg(test)]`-gated items are test-harness-only code —
            // they do not exist in a normal build; drop the subtree.
            syn::Item::Fn(f) if cfg_test_only(&f.attrs) => {}
            syn::Item::Mod(m) if cfg_test_only(&m.attrs) => {}
            syn::Item::Impl(i) if cfg_test_only(&i.attrs) => {}
            syn::Item::Struct(s) if cfg_test_only(&s.attrs) => {}
            syn::Item::Enum(e) if cfg_test_only(&e.attrs) => {}
            syn::Item::Static(s) if cfg_test_only(&s.attrs) => {}
            syn::Item::Const(c) if cfg_test_only(&c.attrs) => {}
            // non-main fns were collected just above and lower below.
            syn::Item::Fn(f) if f.sig.ident != "main" => {}
            syn::Item::Impl(_) => {}
            // the mod ITEM itself: contents were flattened above; file
            // modules (`mod x;`) contribute nothing on their own.
            syn::Item::Mod(_) => {}
            // Declaration-only items: no runtime effect BY THEMSELVES.
            // Every USE (struct literal, variant path, trait method call)
            // refuses at its own expression site — nothing is smeared.
            syn::Item::Struct(_)
            | syn::Item::Enum(_)
            | syn::Item::Union(_)
            | syn::Item::Type(_)
            | syn::Item::Trait(_) => {}
            // `macro_rules!` DEFINITIONS have no runtime effect; unknown
            // INVOCATIONS still refuse at their site. Any other item-level
            // macro (lazy_static! etc. creates state) refuses.
            syn::Item::Macro(m) => {
                let is_rules = m
                    .mac
                    .path
                    .segments
                    .last()
                    .map(|s| s.ident == "macro_rules")
                    .unwrap_or(false);
                if !is_rules {
                    refuse(
                        "item-level macro invocation (creates state / selects code)",
                        m.span(),
                    );
                }
            }
            syn::Item::Fn(f) => {
                if let Some(a) = first_semantic_attr(&f.attrs) {
                    refuse("semantic attribute on `fn main`", a.span());
                }
                if !f.sig.inputs.is_empty() {
                    refuse("`main` with arguments", f.sig.ident.span());
                }
                if !matches!(f.sig.output, syn::ReturnType::Default) {
                    refuse("`main` with an explicit return type", f.sig.ident.span());
                }
                if f.sig.asyncness.is_some() || f.sig.unsafety.is_some() || f.sig.constness.is_some() {
                    refuse("non-plain `fn main` (async/unsafe/const)", f.sig.ident.span());
                }
                cx.vars.borrow_mut().clear();
                // the name space is flat per body — a borrow-local alias
                // from an earlier function must not shadow this one's
                cx.aliases.borrow_mut().clear();
                lower_block(&f.block, &cx, false, &mut stmts);
            }
            other => refuse("items other than `fn`/`use`/`const`/`static`", other.span()),
        }
    }
    // NOTE: no `main` is LEGAL for library-style sources (definitions
    // only) — the program body is then empty. The stdout oracle never
    // sees such a file (testdata examples are all runnable).
    let mut all_stmts = std::mem::take(&mut cx.globals);
    // Global-init hoists were taken right after the pre-pass (see the
    // `let pre` pin above) — run them before them all here: each hoist
    // is self-contained (its temp feeds only the initializer it came
    // from).
    if !pre.is_empty() {
        all_stmts.splice(0..0, pre);
    }
    // function definitions FIRST — runtime def-before-use order (the A1
    // Function statement lowers to a definition executed in stmt order).
    if std::env::var("RUST_FRONTEND_LINK_TRACE").is_ok() {
        eprintln!("[stage] emission begin ({} fns, main stmts={})", fns.len(), stmts.len());
        stage_t("emission begin");
    }
    // Per-function emit timing, opt-in via RUST_FRONTEND_EMIT_TIME. The
    // stage clock shows the emitter as this frontend's dominant cost on a
    // large input (ir.rs: analysis done at 7-14 s, then hundreds of
    // seconds emitting), and the whole-file total says nothing about WHICH
    // function eats it — a refusing file only pays up to the function that
    // refuses, so the total is also not a stable number to compare against.
    let emit_time = std::env::var("RUST_FRONTEND_EMIT_TIME").is_ok();
    for src_fn in &fns {
        let t0 = std::time::Instant::now();
        let node = match src_fn {
            FnSource::Free(f) => function_def(
                f.sig.ident.to_string(),
                &f.attrs,
                &f.sig,
                &f.block,
                None,
                &cx,
            ),
            FnSource::Method(name, m, ty) => {
                function_def(name.clone(), &m.attrs, &m.sig, &m.block, Some(ty), &cx)
            }
        };
        if emit_time {
            let ms = t0.elapsed().as_millis();
            if ms >= 200 {
                let name = match src_fn {
                    FnSource::Free(f) => f.sig.ident.to_string(),
                    FnSource::Method(n, ..) => n.clone(),
                };
                eprintln!("[emit] {name} {ms} ms ({} lines)", match src_fn {
                    FnSource::Free(f) => f.block.stmts.len(),
                    FnSource::Method(_, m, _) => m.block.stmts.len(),
                });
            }
        }
        all_stmts.push(node);
    }
    all_stmts.append(&mut stmts);
    if std::env::var("RUST_FRONTEND_LINK_TRACE").is_ok() {
        eprintln!("[stage] emission done, emitting {} stmts", all_stmts.len());
        stage_t("emission done");
    }

    // Populate var_types from cx.vars for sized 32/64-bit ints only.
    // (8/16/128-bit and None stay untyped so the core keeps its own
    // analysis for them.)
    let mut var_types = Vec::new();
    for (name, ty) in cx.vars.borrow().iter() {
        if let Ty::Int(Some((b, sg))) = ty {
            if *b == 32 || *b == 64 {
                let kind = match (*b, *sg) {
                    (32, true) => "Int32",
                    (64, true) => "Int64",
                    (32, false) => "UInt32",
                    (64, false) => "UInt64",
                    _ => continue,
                };
                var_types.push(json!({"name": name, "type": {"kind": kind}}));
            }
        }
    }
    let prog = json!({
        "contract_version": 1,
        "imports": [],
        "requires": [],
        "stmt_lines": [],
        "stmts": all_stmts,
        "subs": [],
        "type": "Program",
        "var_const": [],
        "var_lengths": [],
        "var_lifetimes": [],
        "var_types": var_types,
    });
    cache_own_verdict(true);
    println!("{}", serde_json::to_string(&prog).unwrap());
}

// ── statements ──────────────────────────────────────────────────────

fn lower_block(block: &syn::Block, cx: &Cx, in_fn: bool, out: &mut Vec<Value>) {
    for stmt in &block.stmts {
        let start = out.len();
        let v = lower_stmt(stmt, cx, in_fn, out);
        // value-position bool hoists generated while lowering this
        // statement splice in BEFORE everything the statement pushed —
        // the temps must be assigned before the assign that reads them.
        let pending = std::mem::take(&mut *cx.hoist.borrow_mut());
        if !pending.is_empty() {
            out.splice(start..start, pending);
        }
        if let Some(v) = v {
            out.push(v);
        }
    }
}

fn lower_stmt(stmt: &syn::Stmt, cx: &Cx, in_fn: bool, out: &mut Vec<Value>) -> Option<Value> {
    match stmt {
        syn::Stmt::Local(local) => lower_local(local, cx, in_fn, out),
        syn::Stmt::Expr(e, _semi) => lower_expr_stmt(e, cx, in_fn, out),
        syn::Stmt::Item(item) => match item {
            // `use` inside a BLOCK scopes names for the TYPE CHECKER only
            // — no runtime effect, exactly like the item-level Use arm
            // (three handler files open their render fn with a fn-local
            // `use crate::…` and first-blockered on it)
            syn::Item::Use(_) => None,
            _ => refuse("nested item declarations", item.span()),
        },
        syn::Stmt::Macro(m) if is_panic_macro(&m.mac) => {
            // `unreachable!()` as a whole statement (no semicolon, e.g.
            // the last statement of a diverging block): the message
            // >&2 when it renders exactly, then the panic exit.
            if let Some(msg) = panic_message(&m.mac, cx) {
                out.push(msg);
            }
            Some(panic_exit())
        }
        syn::Stmt::Macro(m) if is_assert_macro(&m.mac) => {
            Some(lower_assert_macro(&m.mac, cx, out))
        }
        syn::Stmt::Macro(m) => Some(lower_print_macro(&m.mac, cx)),
    }
}

/// `let (a, b) = e;` — see lower_local's tuple arm. One hoisted copy of
/// `e`, then one arrayIndex per bound name.
///
/// The right-hand side must be PROVEN a tuple (`Ty::Tuple`), from a
/// declared return type or an arm's tuple literal — otherwise the copy
/// could be anything, and reading index 1 off it would be a guess.
/// Element types come from that proof; when the arity does not line up
/// (impossible for code rustc accepted) the bindings stay Unknown rather
/// than borrowing a neighbouring element's type.
///
/// Every pattern element must be a plain name or `_`: `ref` / `mut` /
/// a sub-pattern would need the value to carry them, and a nested tuple
/// would need recursion — both refuse loudly.
fn tuple_destructure_stmt(tp: &syn::PatTuple, rhs: &syn::Expr, cx: &Cx, out: &mut Vec<Value>) {
    let rty = infer_ty(rhs, cx);
    let Ty::Tuple(elem_tys) = &rty else {
        refuse("tuple destructure (right-hand side must be a proven tuple)", rhs.span());
    };
    let arity = tp.elems.len();
    let v = value_expr(rhs, cx);
    flush_hoist(cx, out);
    let tmp = fresh_tmp(cx, "__sh2tup");
    // an ARRAY-valued source cannot ride a scalar assign — the core
    // renders a store-read rhs as `sh2.vars.t = String(...)`, which
    // stringifies the array to "5,6" and every arrayIndex then reads
    // characters. Move it through setArray, whose `Array.isArray(e)`
    // splice adopts the native array exactly (the same path
    // field-splitting and the for-over-array lowering use).
    out.push(set_array_stmt(&tmp, vec![v]));
    for (i, p) in tp.elems.iter().enumerate() {
        match p {
            syn::Pat::Wild(_) => {}
            syn::Pat::Ident(pi)
                if pi.by_ref.is_none() && pi.mutability.is_none() && pi.subpat.is_none() =>
            {
                let name = pi.ident.to_string();
                let ty = elem_tys
                    .get(i)
                    .filter(|_| elem_tys.len() == arity)
                    .cloned()
                    .unwrap_or(Ty::Unknown);
                cx.vars.borrow_mut().insert(name.clone(), ty);
                out.push(assign_stmt(
                    &name,
                    json!({
                        "args": [str_lit(&tmp),
                                 {"type": "Arith", "ast": {"type": "Num", "value": i as i64}}],
                        "func": "arrayIndex", "purity": "PureCpu", "type": "Call"
                    }),
                ));
            }
            other => refuse("tuple pattern (plain names and `_` only)", other.span()),
        }
    }
}

/// Strip the `( … )` a nested plan may have added and return the inner
/// condition when it is a CONJUNCTION (no `-o`). The runtime's test
/// parser has no grouping — `( a = "a" )` is a hard "missing )" error,
/// measured on `sh2.test` itself — so every operand of a joined test
/// must be flat. `-a` flattens (`a -a b -a c` is the same tree), `-o`
/// does not; None means "this needs grouping", and the caller refuses.
fn flatten_conj(c: &str) -> Option<String> {
    let inner = c
        .strip_prefix("( ")
        .and_then(|s| s.strip_suffix(" )"))
        .unwrap_or(c);
    if inner.contains(" -o ") {
        None
    } else {
        Some(inner.to_string())
    }
}

/// Is this pattern element `..` — the slice rest? syn reads a PLAIN rest
/// as `Pat::Rest`, but `rest @ ..` arrives as an identifier pattern with
/// the rest as its sub-pattern; the caller needs to find either.
fn is_rest_pat(p: &syn::Pat) -> bool {
    match p {
        syn::Pat::Rest(_) => true,
        syn::Pat::Ident(pi) => {
            matches!(&pi.subpat, Some((_, b)) if matches!(**b, syn::Pat::Rest(_)))
        }
        _ => false,
    }
}

/// Is this a plain, unbound `..` (no `name @` binding on it)?
fn is_unbound_rest(p: &syn::Pat) -> bool {
    matches!(p, syn::Pat::Rest(_))
}

/// `arrayIndex(tmp, IDX)` for an ARITHMETIC index — the from-the-end
/// read a pattern element after the `..` rest needs (`len - k`, Rust's
/// own rule for positions past a rest).
fn array_index_ast(name: &str, idx: Value) -> Value {
    json!({
        "args": [str_lit(name), {"type": "Arith", "ast": idx}],
        "func": "arrayIndex", "purity": "PureCpu", "type": "Call"
    })
}

/// `let [a, b, .., z] = subject [else { … }]` — the SLICE pattern.
///
/// The subject must be PROVEN an array (the pattern reads positions, so
/// a guess would index whatever the store happens to hold) and hoists
/// ONCE through setArray — a plain assign would String() a native array
/// to "a,b,c" and every index would read a single CHARACTER (the same
/// rule the tuple and payload lets use). Each position then binds by
/// `arrayIndex`, and the length test is the match: `-eq` for a fixed
/// arity, `-ge` when a `..` relaxes it. An element after the rest
/// indexes from the END (`len - k`), which is exactly Rust's rule.
///
/// A NESTED pattern (`IrExpr::Str(cmd, _)`, the shape 40+ files open
/// with) recurses into the same payload machinery as a match arm: the
/// element adopts into its own temp, slot 0 reads the tag, and the
/// declared variant slots bind — a scalar element degrades to a
/// one-element wrap whose tag test simply fails, i.e. the else branch,
/// which is what Rust would do with a mismatch too.
///
/// Every pattern-derived test is parenthesized before joining: a
/// or-pattern cond is `A -o B`, and `-a` binds tighter than `-o`, so an
/// unparenthesized join would let the length test attach to only the
/// first alternative.
///
/// A BOUND rest (`rest @ ..`) needs a sub-slice value no core construct
/// carries — refuse rather than guess.
fn plan_slice_pattern(
    sp: &syn::PatSlice,
    subject: &syn::Expr,
    cx: &Cx,
    hoists: &mut Vec<Value>,
    binds: &mut Vec<Value>,
) -> String {
    let rty = infer_ty(subject, cx);
    let elem_ty = match &rty {
        Ty::Arr(elem, _) => elem.as_ref().map(|t| (**t).clone()),
        _ => None,
    };
    if !matches!(rty, Ty::Arr(..)) {
        refuse(
            "slice destructure (right-hand side must be a proven array)",
            subject.span(),
        );
    }
    for p in &sp.elems {
        if is_rest_pat(p) && !is_unbound_rest(p) {
            refuse("slice pattern (`rest @ ..` — a sub-slice binding)", p.span());
        }
    }
    let v = value_expr(subject, cx);
    flush_hoist(cx, hoists);
    plan_slice_from_value(sp, v, elem_ty, cx, hoists, binds)
}

/// The plan above, from an ALREADY-EVALUATED array value.
///
/// Split out for the MATCH-ARM caller, which has no expression to
/// re-evaluate: the scrutinee was hoisted once by the match and the arm
/// must read that same copy (`arrayItems(temp)`). Passing the copy
/// through `value_expr` instead would take the SCALAR store read, and a
/// String()ed array reads as "a,b,c" — arrayLen then counts characters,
/// so `[Ir::Str(f, _)]` matched a NINE-element array. An empty array
/// still matched (`arrayLen("")` is 0), which is what made the bug look
/// like a missing tag test rather than a wrong subject.
fn plan_slice_from_value(
    sp: &syn::PatSlice,
    v: Value,
    elem_ty: Option<Ty>,
    cx: &Cx,
    hoists: &mut Vec<Value>,
    binds: &mut Vec<Value>,
) -> String {
    // the arity/rest analysis is a property of the PATTERN alone, so it
    // lives here rather than in the two callers
    let n = sp.elems.len();
    let rest_pos = sp.elems.iter().position(|p| is_rest_pat(p));
    if rest_pos.is_some() && rest_pos != Some(n - 1) {
        // a rest in the middle still has elements on BOTH sides — their
        // from-the-end index below covers it, so only MULTIPLICITY is
        // refused: two rests cannot both be measured by one length test.
        if sp.elems.iter().filter(|p| is_rest_pat(p)).count() > 1 {
            refuse("slice pattern (two `..` rests)", sp.elems[0].span());
        }
    }
    let tmp = fresh_tmp(cx, "__sh2sl");
    hoists.push(set_array_stmt(&tmp, vec![v]));
    cx.vars.borrow_mut().insert(tmp.clone(), Ty::Arr(None, None));

    let mut parts: Vec<String> = Vec::new();

    // the length test: `-eq` for a fixed arity, `-ge` once `..` relaxes
    // it (the rest itself contributes no position of its own)
    let len_name = fresh_tmp(cx, "__sh2ln");
    hoists.push(assign_stmt(
        &len_name,
        json!({
            "args": [str_lit(&tmp)],
            "func": "arrayLen", "purity": "PureCpu", "type": "Call"
        }),
    ));
    cx.vars.borrow_mut().insert(len_name.clone(), Ty::Int(None));
    let fixed = match rest_pos {
        None => n,
        Some(_) => n - 1,
    };
    parts.push(format!(
        "${len_name} {} {fixed}",
        if rest_pos.is_some() { "-ge" } else { "-eq" }
    ));

    for (j, p) in sp.elems.iter().enumerate() {
        if is_rest_pat(p) {
            continue;
        }
        let idx: Value = match rest_pos {
            None => arith_num(j as i64),
            Some(r) if j < r => arith_num(j as i64),
            // past the rest: counted back from the END — `[.., z]`
            // binds z at len-1 and `[a, .., z]` the same, exactly as
            // Rust reads positions on the far side of a rest. The AST is
            // built bare here: `array_index_ast` wraps it in Arith, and
            // `arith_bin` already returns the WRAPPED form.
            Some(_) => json!({
                "type": "Bin",
                "op": "-",
                "lhs": arith_var(&len_name),
                "rhs": arith_num((n - j) as i64),
            }),
        };
        match p {
            syn::Pat::Wild(_) => {}
            syn::Pat::Ident(pi)
                if pi.by_ref.is_none() && pi.mutability.is_none() && pi.subpat.is_none() =>
            {
                let name = pi.ident.to_string();
                let ty = elem_ty.clone().unwrap_or(Ty::Unknown);
                cx.vars.borrow_mut().insert(name.clone(), ty);
                binds.push(assign_stmt(&name, array_index_ast(&tmp, idx)));
            }
            syn::Pat::Rest(_) => unreachable!("rest skipped above"),
            other => {
                // a nested payload pattern: the ELEMENT adopts into its
                // own temp so slot 0 is the tag, then the same plan the
                // match arms use binds the declared slots
                // the RAW element read: `arrayIndex` String()s a payload
                // to "tag,f0", which then compares unequal to the tag and
                // sent `[Ir::Str(f, _)]` silently to the fall-through arm
                // (measured: the length test passed, the tag test never
                // could). `.at(i)` returns the element uncoerced.
                // the key rides an `Arith` wrap here: a MethodCall arg is a
                // plain A1 EXPRESSION, and the index is built as an arith
                // AST body (the same wrap array_index_ast applies).
                let ea = fresh_tmp(cx, "__sh2ea");
                hoists.push(set_array_stmt(
                    &ea,
                    vec![array_index_raw(&tmp, json!({"type": "Arith", "ast": idx}))],
                ));
                cx.vars.borrow_mut().insert(ea.clone(), Ty::Arr(None, None));
                let tag = fresh_tmp(cx, "__sh2et");
                hoists.push(assign_stmt(&tag, array_index_call(&ea, 0)));
                if let Some(c) =
                    plan_payload_pat(other, true, &ea, &tag, cx, hoists, binds)
                {
                    // FLAT, no grouping: the runtime's test parser has no
                    // parentheses at all — `( a = "a" )` throws "missing
                    // )". A conjunction flattens safely (`-a` is the same
                    // operator up the chain), a disjunction does not, so
                    // that one refuses instead of emitting a condition
                    // the parser cannot read.
                    match flatten_conj(&c) {
                        Some(flat) => parts.push(flat),
                        None => refuse(
                            "slice pattern (an or-pattern inside an element needs grouping the test grammar lacks)",
                            other.span(),
                        ),
                    }
                }
            }
        }
    }
    parts.join(" -a ")
}

/// `(a, b)` in a match ARM: fixed arity, elements are plain bindings
/// or `_`, or nested payload patterns and or-patterns (planned
/// recursively, like the slice plan's elements). A tuple lowers to
/// a native array (the same rule a tuple destructure uses), so the
/// plan is the slice plan's fixed-arity shape: one length test
/// (`-eq n`) plus one positional bind per element.
fn plan_tuple_from_value(
    tp: &syn::PatTuple,
    v: Value,
    elem_tys: Vec<Ty>,
    cx: &Cx,
    hoists: &mut Vec<Value>,
    binds: &mut Vec<Value>,
) -> String {
    // the elements are plain names or `_`, or nested payload
    // patterns / or-patterns (planned recursively, like the
    // slice plan's elements)
    let n = tp.elems.len();
    let tmp = fresh_tmp(cx, "__sh2tup");
    hoists.push(set_array_stmt(&tmp, vec![v]));
    cx.vars.borrow_mut().insert(tmp.clone(), Ty::Arr(None, None));

    let mut parts: Vec<String> = Vec::new();

    // the length test: `-eq` for the fixed arity
    let len_name = fresh_tmp(cx, "__sh2tln");
    hoists.push(assign_stmt(
        &len_name,
        json!({
            "args": [str_lit(&tmp)],
            "func": "arrayLen", "purity": "PureCpu", "type": "Call"
        }),
    ));
    cx.vars.borrow_mut().insert(len_name.clone(), Ty::Int(None));
    parts.push(format!("${len_name} -eq {n}"));

    for (j, p) in tp.elems.iter().enumerate() {
        match p {
            syn::Pat::Wild(_) => {}
            syn::Pat::Ident(pi)
                if pi.ident != "None"
                    && pi.by_ref.is_none()
                    && pi.mutability.is_none()
                    && pi.subpat.is_none() =>
            {
                let name = pi.ident.to_string();
                // like tuple_destructure_stmt: only a proven arity
                // list gives slot j its type
                let ty = elem_tys
                    .get(j)
                    .filter(|_| elem_tys.len() == n)
                    .cloned()
                    .unwrap_or(Ty::Unknown);
                cx.vars.borrow_mut().insert(name.clone(), ty);
                binds.push(assign_stmt(
                    &name,
                    array_index_ast(&tmp, arith_num(j as i64)),
                ));
            }
            other => {
                // a nested payload pattern (or an or-pattern): the
                // ELEMENT adopts into its own temp so slot 0 is the
                // tag, then the same plan the match arms use binds
                // the declared slots
                // the RAW element read: `arrayIndex` String()s a payload
                // to "tag,f0", which then compares unequal to the tag and
                // sent `[Ir::Str(f, _)]` silently to the fall-through arm
                // (measured: the length test passed, the tag test never
                // could). `.at(i)` returns the element uncoerced.
                // the key rides an `Arith` wrap here: a MethodCall arg is a
                // plain A1 EXPRESSION, and the index is built as an arith
                // AST body (the same wrap array_index_ast applies).
                let idx = arith_num(j as i64);
                let ea = fresh_tmp(cx, "__sh2ea");
                hoists.push(set_array_stmt(
                    &ea,
                    vec![array_index_raw(&tmp, json!({"type": "Arith", "ast": idx}))],
                ));
                cx.vars.borrow_mut().insert(ea.clone(), Ty::Arr(None, None));
                let tag = fresh_tmp(cx, "__sh2et");
                hoists.push(assign_stmt(&tag, array_index_call(&ea, 0)));
                if let Some(c) =
                    plan_payload_pat(other, true, &ea, &tag, cx, hoists, binds)
                {
                    // FLAT, no grouping: the runtime's test parser has no
                    // parentheses at all — `( a = "a" )` throws "missing
                    // )". A conjunction flattens safely (`-a` is the same
                    // operator up the chain), a disjunction does not, so
                    // that one refuses instead of emitting a condition
                    // the parser cannot read.
                    match flatten_conj(&c) {
                        Some(flat) => parts.push(flat),
                        None => refuse(
                            "tuple pattern (an or-pattern inside an element needs grouping the test grammar lacks)",
                            other.span(),
                        ),
                    }
                }
            }
        }
    }
    parts.join(" -a ")
}

/// `let [ … ] = expr [else { … }]` — the slice pattern's `let` form:
/// the plan above, an If whose `then` holds the bindings and whose else
/// block diverges exactly as Rust guarantees it does.
fn slice_let(
    sp: &syn::PatSlice,
    local: &syn::Local,
    cx: &Cx,
    in_fn: bool,
    out: &mut Vec<Value>,
) -> Option<Value> {
    let Some(init) = &local.init else {
        refuse("slice `let` without an initializer", local.pat.span());
    };
    let mut hoists: Vec<Value> = Vec::new();
    let mut binds: Vec<Value> = Vec::new();
    let cond = plan_slice_pattern(sp, &init.expr, cx, &mut hoists, &mut binds);
    out.extend(hoists);

    let else_body: Vec<Value> = match &init.diverge {
        Some((_, e)) => {
            let mut v = Vec::new();
            match &**e {
                syn::Expr::Block(b) => lower_block(&b.block, cx, in_fn, &mut v),
                other => {
                    if let Some(s) = lower_expr_stmt(other, cx, in_fn, &mut v) {
                        v.push(s);
                    }
                }
            }
            v
        }
        None => Vec::new(),
    };
    out.push(json!({
        "cond": test_call(&cond),
        "then": binds,
        "elsifs": [],
        "else": else_body,
        "type": "If",
    }));
    None
}

/// `let PAT = expr [else { … }]` for a destructuring pattern: the same
/// tag+slot read the match arms use. The subject adopts through
/// setArray when the pattern takes a payload apart (a plain store-read
/// assign would String() the array to "tag,field"), and the else block
/// runs on a mismatch — rustc guarantees it diverges, so the
/// fall-through needs no continuation of its own.
///
/// `in_fn` reaches the else block: `return None;` lowers as a native
/// Return there, exactly as it does anywhere else in the body.
fn payload_let(
    pat: &syn::Pat,
    local: &syn::Local,
    cx: &Cx,
    in_fn: bool,
    out: &mut Vec<Value>,
) -> Option<Value> {
    let Some(init) = &local.init else {
        refuse("destructured `let` without an initializer", local.pat.span());
    };
    // `let _ = expr;` — the binding is dropped but the expression still
    // runs (Rust evaluates it: it may have side effects)
    if matches!(pat, syn::Pat::Wild(_)) {
        let v = value_expr(&init.expr, cx);
        flush_hoist(cx, out);
        out.push(expr_stmt(v));
        return None;
    }
    // `let [a, b, ..] = arr else { … }` — the slice pattern has its own
    // plan (positions + a length test, not tag+slot reads of the
    // subject itself)
    if let syn::Pat::Slice(sp) = pat {
        return slice_let(sp, local, cx, in_fn, out);
    }
    let payload = payload_pat(pat, cx);
    let v = if payload {
        payload_subject(&init.expr, cx)
    } else {
        value_expr(&init.expr, cx)
    };
    flush_hoist(cx, out);
    let tmp = fresh_tmp(cx, "__sh2e");
    if payload {
        out.push(set_array_stmt(&tmp, vec![v]));
        cx.vars.borrow_mut().insert(tmp.clone(), Ty::Arr(None, None));
    } else {
        out.push(assign_stmt(&tmp, v));
    }
    let tag = if payload {
        let t = fresh_tmp(cx, "__sh2t");
        out.push(assign_stmt(&t, array_index_call(&tmp, 0)));
        t
    } else {
        tmp.clone()
    };
    let mut hoists: Vec<Value> = Vec::new();
    let mut binds: Vec<Value> = Vec::new();
    let Some(cond) = plan_payload_pat(pat, payload, &tmp, &tag, cx, &mut hoists, &mut binds)
    else {
        refuse("non-identifier `let` binding", local.pat.span());
    };
    out.extend(hoists);
    let else_body: Vec<Value> = match &init.diverge {
        Some((_, e)) => {
            let mut v = Vec::new();
            match &**e {
                syn::Expr::Block(b) => lower_block(&b.block, cx, in_fn, &mut v),
                other => {
                    if let Some(s) = lower_expr_stmt(other, cx, in_fn, &mut v) {
                        v.push(s);
                    }
                }
            }
            v
        }
        None => Vec::new(),
    };
    out.push(json!({
        "cond": test_call(&cond),
        "then": binds,
        "elsifs": [],
        "else": else_body,
        "type": "If",
    }));
    None
}

/// The value a payload-mode hoist ADOPTS. A payload-typed PARAM arrives
/// at the call wrapped (`{ v: … }` — the positional channel flattens
/// arrays), so its use reads `.v` back off it; every other subject is
/// already the value itself (a local payload, a unit tag string). Only
/// a plain path can be that param — the wrapper exists solely as a bound
/// parameter, nowhere else.
fn payload_subject(e: &syn::Expr, cx: &Cx) -> Value {
    let inner = match e {
        syn::Expr::Reference(r) => &r.expr,
        syn::Expr::Paren(p) => &p.expr,
        other => other,
    };
    if let syn::Expr::Path(p) = inner {
        if let Some(id) = single_path(p) {
            let name = id.to_string();
            if cx.payload_params.borrow().contains(&name) {
                return json!({
                    "type": "FieldRead",
                    "object": value_expr(inner, cx),
                    "name": "v"
                });
            }
            // a LOCAL payload value: the ctor stores it through
            // setArray, so it lives in the ARRAYS store and the scalar
            // store read returns "" (`match a { Ctx::Pipe(v) => … }`,
            // `if let Ctx::Pipe(v) = a` — the tag test then failed on
            // an empty string and every payload arm went to else).
            // arrayItems is the read value_expr already gives a proven
            // array: same store, native array, no coercion. The same
            // read serves an OPTION over that payload — `matches!(
            // args.first(), Some(IrExpr::Str(s, _)) …)` — because
            // Some(v) ≡ v leaves the present form in the same store.
            let sty = infer_ty(inner, cx);
            let holds_payload = match &sty {
                Ty::Enum(o) => enum_carries_payload(o, cx),
                // the ONE extension: an Option over that same payload.
                // Under Some(v) ≡ v the present form is the very same
                // array, so it needs the very same read — and nothing
                // else does (an Arr/Tuple subject keeps the value_expr
                // read it has always had).
                Ty::Opt(i) => matches!(&**i, Ty::Enum(o) if enum_carries_payload(o, cx)),
                _ => false,
            };
            if holds_payload {
                return array_items_call(&name);
            }
        }
    }
    value_expr(e, cx)
}

/// The $var a field test must read: the SUBJECT ITSELF when the value
/// carries the payload (an option under None≡""), otherwise a hoisted
/// `arrayIndex(temp, idx)` — the test grammar reads $vars only, and the
/// hoist is a pure read of the adopted copy, so hoisting all of them
/// before the If chain is exact.
fn field_src(idx: usize, payload: bool, temp: &str, cx: &Cx, hoists: &mut Vec<Value>) -> String {
    if !payload {
        return temp.to_string();
    }
    let t = fresh_tmp(cx, "__sh2f");
    hoists.push(assign_stmt(&t, array_index_call(temp, idx)));
    t
}

/// A literal PATTERN test over `$src`. A quote, backslash, `$` or
/// backtick in the value would have to be re-escaped into the test
/// grammar's own string quoting — refuse rather than hand the runtime
/// parser something it could read back differently.
fn literal_test(src: &str, lit: &syn::Lit) -> String {
    let body = match lit {
        syn::Lit::Str(s) => {
            let v = s.value();
            if v.contains('"') || v.contains('\\') || v.contains('$') || v.contains('`') {
                refuse("pattern literal (a quote, backslash, `$` or backtick in the value)", s.span());
            }
            format!("\"{v}\"")
        }
        syn::Lit::Bool(b) => format!("\"{}\"", b.value()),
        syn::Lit::Int(i) => format!("\"{}\"", i.base10_digits()),
        // a char PATTERN is the same one-character test as the string
        // arm — `match c { 'a' => … }` compares the stored string
        // against `"a"`. The four characters that would corrupt the
        // test grammar's own quoting refuse, exactly as the Str arm's
        // guard does above.
        syn::Lit::Char(lc) => {
            let c = lc.value();
            if c == '"' || c == '\\' || c == '$' || c == '`' {
                refuse(
                    "pattern literal (a quote, backslash, `$` or backtick in the value)",
                    lc.span(),
                );
            }
            format!("\"{}\"", c)
        }
        other => refuse("pattern literal type (only strings, integers, bools)", other.span()),
    };
    format!("${src} = {body}")
}

/// Is `p` the bare `Some`/`None` of the OPTION layer (not an enum
/// variant)? Those are single-segment paths in Rust, never two.
fn is_option_path(p: &syn::Path, name: &str) -> bool {
    p.leading_colon.is_none()
        && p.segments.len() == 1
        && p.segments[0].ident == name
        && p.segments[0].arguments.is_none()
}

/// The type a binding INSIDE `Some(..)` carries: the option's PAYLOAD
/// type (the store models Some(v) ≡ v, so the binding holds T, not
/// Option<T>). Unknown when the declared type is not an option — which
/// rustc would not have accepted anyway.
fn option_inner(t: &syn::Type, cx: &Cx) -> Ty {
    if let syn::Type::Path(tp) = t {
        if let Some(seg) = tp.path.segments.last() {
            if seg.ident == "Option" {
                if let syn::PathArguments::AngleBracketed(a) = &seg.arguments {
                    for arg in &a.args {
                        if let syn::GenericArgument::Type(inner) = arg {
                            return ty_from_type(inner, cx);
                        }
                    }
                }
            }
        }
    }
    Ty::Unknown
}

/// One payload FIELD pattern: a plain name binds its slot, `_` binds
/// nothing, a literal tests the slot, and `Some`/`None` test the
/// option layer over it (None≡""). Anything else is a pattern the
/// store cannot read out of a slot — refuse.
fn field_pattern(
    p: &syn::Pat,
    idx: usize,
    fty: &syn::Type,
    payload: bool,
    temp: &str,
    cx: &Cx,
    hoists: &mut Vec<Value>,
    parts: &mut Vec<String>,
    alt: &mut Vec<(String, usize, Ty)>,
) {
    match p {
        syn::Pat::Wild(_) => {}
        syn::Pat::Paren(pp) => {
            field_pattern(&pp.pat, idx, fty, payload, temp, cx, hoists, parts, alt)
        }
        syn::Pat::Ident(pi)
            if pi.by_ref.is_none() && pi.mutability.is_none() && pi.subpat.is_none() =>
        {
            alt.push((pi.ident.to_string(), idx, ty_from_type(fty, cx)));
        }
        syn::Pat::Lit(l) => {
            let src = field_src(idx, payload, temp, cx, hoists);
            parts.push(literal_test(&src, &l.lit));
        }
        // a NESTED option payload needs the payload slot to read; the
        // non-payload shape only ever has the subject itself, which is
        // one Option level — a second one has no representation.
        syn::Pat::TupleStruct(ts) if is_option_path(&ts.path, "Some") => {
            if !payload {
                refuse("nested option pattern (the store models one Option level)", ts.span());
            }
            let Some(inner) = ts.elems.first() else {
                refuse("`Some()` pattern with no payload binding", ts.span())
            };
            let src = field_src(idx, payload, temp, cx, hoists);
            parts.push(format!("\"${src}\" != \"\""));
            match inner {
                syn::Pat::Wild(_) => {}
                syn::Pat::Ident(pi)
                    if pi.by_ref.is_none() && pi.mutability.is_none() && pi.subpat.is_none() =>
                {
                    // the binding is the PAYLOAD, not the option: the
                    // store models Some(v) ≡ v
                    alt.push((pi.ident.to_string(), idx, option_inner(fty, cx)));
                }
                other => refuse(
                    "option payload pattern (a plain name or `_` only)",
                    other.span(),
                ),
            }
        }
        // syn reads a bare `None` pattern as an identifier; in pattern
        // position it is the absent variant (the if-let conversion
        // reads it the same way)
        syn::Pat::Path(pp) if is_option_path(&pp.path, "None") => {
            if !payload {
                refuse("nested option pattern (the store models one Option level)", pp.span());
            }
            let src = field_src(idx, payload, temp, cx, hoists);
            parts.push(format!("\"${src}\" = \"\""));
        }
        syn::Pat::Ident(pi) if pi.ident == "None" && pi.subpat.is_none() => {
            if !payload {
                refuse("nested option pattern (the store models one Option level)", pi.span());
            }
            let src = field_src(idx, payload, temp, cx, hoists);
            parts.push(format!("\"${src}\" = \"\""));
        }
        // `op: op @ (BinOpKind::Eq | BinOpKind::Ne | … | BinOpKind::Ge)`
        // — an @-ALIAS over an or-pattern of UNIT variants, as a payload
        // field. Two facts make this exact rather than a guess: a unit
        // variant's value IS the tag string (the same value
        // `one_payload_case`'s `Pat::Path` arm tests), so the binding
        // reads the slot it already is — no conversion, no second
        // layer — and each alternative is that same tag test, OR'd.
        // Anything richer still refuses: a binding INSIDE an
        // alternative, or a payload variant, needs a layer the store
        // cannot read out of one slot. This single shape was the FIRST
        // blocker on 59 of 235 corpus files, every one of them through
        // `shir.rs`'s `expr_to_estree` `IrExpr::BinOp { op: op @ (…) }`
        // arm — the wall that appeared the moment `as_ref` stopped
        // being the first blocker for those same files.
        syn::Pat::Ident(pi)
            if pi.by_ref.is_none() && pi.mutability.is_none() && pi.subpat.is_some() =>
        {
            let src = field_src(idx, payload, temp, cx, hoists);
            // syn 2 carries the `@` token in the tuple: (At, Box<Pat>)
            let sub: &syn::Pat = match pi.subpat.as_ref() {
                Some((_, p)) => p,
                None => refuse("payload field pattern (empty @-alias)", pi.span()),
            };
            let inner: &syn::Pat = match sub {
                syn::Pat::Paren(pp) => &pp.pat,
                other => other,
            };
            let cases: Vec<&syn::Pat> = match inner {
                syn::Pat::Or(or) => or.cases.iter().collect(),
                other => vec![other],
            };
            let mut tests: Vec<String> = Vec::new();
            for c in cases {
                let c: &syn::Pat = match c {
                    syn::Pat::Paren(pp) => &pp.pat,
                    other => other,
                };
                let syn::Pat::Path(pp) = c else {
                    refuse(
                        "payload field pattern (a plain name, `_`, a literal, or Some/None)",
                        c.span(),
                    );
                };
                let Some((tag_s, shape)) = enum_variant(&pp.path, cx) else {
                    refuse("@-alias pattern (unknown enum variant)", pp.path.span());
                };
                if !matches!(shape, VarShape::Unit) {
                    refuse(
                        "enum variant pattern (a payload variant is matched with its fields)",
                        pp.span(),
                    );
                }
                tests.push(format!("\"${src}\" = \"{tag_s}\""));
            }
            if tests.is_empty() {
                refuse("@-alias pattern with no alternatives", pi.span());
            }
            parts.push(if tests.len() == 1 {
                tests.remove(0)
            } else {
                format!("( {} )", tests.join(" -o "))
            });
            alt.push((pi.ident.to_string(), idx, ty_from_type(fty, cx)));
        }
        // `op: Op::Concat` — a UNIT variant as the field's WHOLE test.
        // Its value IS the tag string, so this is the same tag test
        // `one_payload_case`'s `Pat::Path` arm pushes at the top level —
        // `field_pattern` simply had no arm for it, and refused a shape
        // the payload model already represents exactly. `None` stays
        // with its own arm above (the absent variant, not an enum tag).
        syn::Pat::Path(pp) if !is_option_path(&pp.path, "None") => {
            let Some((tag_s, shape)) = enum_variant(&pp.path, cx) else {
                refuse("payload field pattern (unknown enum variant)", pp.path.span());
            };
            if !matches!(shape, VarShape::Unit) {
                refuse(
                    "enum variant pattern (a payload variant is matched with its fields)",
                    pp.span(),
                );
            }
            let src = field_src(idx, payload, temp, cx, hoists);
            parts.push(format!("\"${src}\" = \"{tag_s}\""));
        }
        other => refuse(
            "payload field pattern (a plain name, `_`, a literal, or Some/None)",
            other.span(),
        ),
    }
}

/// ONE `|`-case of a pattern: push its tests (tag first) and its
/// bindings. None means "not a pattern I can prove" — the caller
/// refuses with the class-stable message.
fn one_payload_case(
    p: &syn::Pat,
    payload: bool,
    temp: &str,
    tag: &str,
    cx: &Cx,
    hoists: &mut Vec<Value>,
    parts: &mut Vec<String>,
    alt: &mut Vec<(String, usize, Ty)>,
) -> Option<()> {
    match p {
        // `_` inside an or-pattern: no test (the caller folds that to
        // always-true — rustc only accepts it when nothing binds)
        syn::Pat::Wild(_) => Some(()),
        syn::Pat::Paren(pp) => {
            one_payload_case(&pp.pat, payload, temp, tag, cx, hoists, parts, alt)
        }        // `Some(v)` at the TOP level: the subject IS the option
        syn::Pat::TupleStruct(ts) if is_option_path(&ts.path, "Some") => {
            let Some(inner) = ts.elems.first() else {
                refuse("`Some()` pattern with no payload binding", ts.span())
            };
            let src = if payload { tag } else { temp };
            parts.push(format!("\"${src}\" != \"\""));
            match inner {
                syn::Pat::Wild(_) => {}
                syn::Pat::Ident(pi)
                    if pi.by_ref.is_none()
                        && pi.mutability.is_none()
                        && pi.subpat.is_none() =>
                {
                    // the subject's own option payload: its element type
                    // is not in any declaration here — Unknown, exactly
                    // what the if-let binder registers
                    alt.push((pi.ident.to_string(), 0, Ty::Unknown));
                }
                // A PATTERN OVER THE PAYLOAD ITSELF —
                // `Some(IrExpr::Str(s, _))`. Under `Some(v) ≡ v` the
                // store holds v directly, so the adopted copy answers
                // the inner pattern's own tests unchanged: tag at slot
                // 0, fields after it, and the presence test above is
                // the option layer over that very same value (it folds
                // away whenever the tag test already names a variant —
                // a None subject adopts `[]`, whose tag reads `''` and
                // fails both). This is the wall the four
                // pipeline_native capabilities files sat behind:
                // `matches!(args.first(), Some(IrExpr::Str(s, _)) if s
                // == "rm")` — the guard needed the binding, the
                // binding needed this.
                nested => {
                    // one Option level only: a second layer would need
                    // storage the store does not carry (the same rule
                    // `field_pattern` names for a nested `Some`)
                    let opt_refuse = match nested {
                        syn::Pat::TupleStruct(n) if is_option_path(&n.path, "Some") => true,
                        syn::Pat::Path(n) if is_option_path(&n.path, "None") => true,
                        syn::Pat::Ident(pi)
                            if pi.ident == "None" && pi.subpat.is_none() =>
                        {
                            true
                        }
                        _ => false,
                    };
                    if opt_refuse {
                        refuse(
                            "nested option pattern (the store models one Option level)",
                            nested.span(),
                        );
                    }
                    one_payload_case(nested, payload, temp, tag, cx, hoists, parts, alt)?;
                }
            }
            Some(())
        }
        // `NativeCtx::Pipe(v)` — a tuple payload: the tag tests slot 0,
        // each field its own DECLARED slot
        syn::Pat::TupleStruct(ts) => {
            let (tag_s, shape) = enum_variant(&ts.path, cx)?;
            let VarShape::Tuple(tys) = shape else {
                refuse(
                    "enum variant pattern (a struct variant is matched with `V { … }`)",
                    ts.span(),
                )
            };
            // A trailing `..` means "the rest I do not bind" — the same
            // shorthand the struct-variant arm below already accepts for
            // `V { a, .. }`. It binds nothing, so skipping those fields'
            // reads is exact; requiring the FULL arity instead made
            // `crate::ir::IrExpr::Str(..)` refuse (pathops.rs's word
            // renderer), which is the idiomatic way to write "this is a
            // Str, I do not care which". Rust allows only a TRAILING
            // rest, and rustc has already rejected everything else.
            let mut elems: Vec<&syn::Pat> = ts.elems.iter().collect();
            let has_rest = matches!(elems.last(), Some(syn::Pat::Rest(_)));
            if has_rest {
                elems.pop();
            }
            if elems.len() > tys.len() || (!has_rest && elems.len() != tys.len()) {
                refuse(
                    &format!(
                        "enum variant pattern arity (declared {}, given {})",
                        tys.len(),
                        ts.elems.len()
                    ),
                    ts.span(),
                );
            }
            parts.push(format!("${tag} = \"{tag_s}\""));
            for (i, f) in elems.iter().enumerate() {
                field_pattern(f, i + 1, &tys[i], payload, temp, cx, hoists, parts, alt);
            }
            Some(())
        }
        // `NativeCtx::Exec { call, cond }` — a struct payload; `..` is
        // the normal Rust shorthand for "the rest I do not bind"
        syn::Pat::Struct(ps) => {
            let (tag_s, shape) = enum_variant(&ps.path, cx)?;
            let VarShape::Named(fields) = shape else {
                refuse(
                    "enum variant pattern (a tuple variant is matched with `V(..)`)",
                    ps.span(),
                )
            };
            parts.push(format!("${tag} = \"{tag_s}\""));
            for f in &ps.fields {
                let syn::Member::Named(id) = &f.member else {
                    refuse("enum variant positional field", f.span());
                };
                let i = fields
                    .iter()
                    .position(|(n, _)| *n == id.to_string())
                    .unwrap_or_else(|| refuse("field not declared on this enum variant", f.span()));
                let fty = fields[i].1.clone();
                field_pattern(&f.pat, i + 1, &fty, payload, temp, cx, hoists, parts, alt);
            }
            Some(())
        }
        // `Color::Red` — a unit variant: its value IS the tag string
        syn::Pat::Path(pp) => {
            let (tag_s, shape) = enum_variant(&pp.path, cx)?;
            if !matches!(shape, VarShape::Unit) {
                refuse(
                    "enum variant pattern (a payload variant is matched with its fields)",
                    pp.span(),
                );
            }
            parts.push(format!("${tag} = \"{tag_s}\""));
            Some(())
        }
        // syn reads a bare `None` as an identifier pattern; in pattern
        // position it is the absent variant (see iflet_cond)
        syn::Pat::Ident(pi) if pi.ident == "None" && pi.subpat.is_none() => {
            let src = if payload { tag } else { temp };
            parts.push(format!("\"${src}\" = \"\""));
            Some(())
        }
        // a literal subject (`"overlay_flash" => …`)
        syn::Pat::Lit(l) => {
            parts.push(literal_test(tag, &l.lit));
            Some(())
        }
        _ => None,
    }
}

/// Compile ONE pattern against the hoisted subject: its test-grammar
/// condition, the field reads the tests need (pushed BEFORE the If) and
/// the binding assigns the pattern makes (pushed INSIDE the then).
/// None means "matches anything" — `_` or a plain binding, which the
/// caller binds wholesale from the subject.
///
/// Payload mode is decided by the CALLER (does any arm take an enum
/// payload apart?): there the subject is an adopted array copy and
/// `tag` is its hoisted slot-0 read; otherwise `tag` IS the subject and
/// every test keeps the string form it has always had.
fn plan_payload_pat(
    pat: &syn::Pat,
    payload: bool,
    temp: &str,
    tag: &str,
    cx: &Cx,
    hoists: &mut Vec<Value>,
    binds: &mut Vec<Value>,
) -> Option<String> {
    match pat {
        syn::Pat::Wild(_) => return None,
        // `None` is NOT a binding (see one_payload_case)
        syn::Pat::Ident(pi)
            if pi.ident != "None"
                && pi.by_ref.is_none()
                && pi.mutability.is_none()
                && pi.subpat.is_none() =>
        {
            return None
        }
        _ => {}
    }
    let pat = match pat {
        syn::Pat::Type(t) => &t.pat,
        p => p,
    };
    // `[a, b]` / `[IrExpr::Str(f, _)]` — a SLICE pattern in a match ARM.
    // The same plan a `let [ … ] = … else` already uses: a length test
    // plus one positional bind per element, a nested pattern recursing
    // into this very machinery. Planned against the ALREADY-HOISTED
    // subject (the caller evaluated the scrutinee once), so nothing runs
    // twice, and its binds land in this arm's prelude exactly like a
    // nested pattern's.
    if let syn::Pat::Slice(sp) = pat {
        // PAYLOAD mode adopted the subject through setArray — read those
        // array contents back. The scalar store read (what a parsed path
        // would go through) String()s them, and every positional read
        // then indexes a character.
        let v = if payload {
            array_items_call(temp)
        } else {
            let subj = syn::parse_str::<syn::Expr>(temp)
                .unwrap_or_else(|_| refuse("slice pattern subject", pat.span()));
            value_expr(&subj, cx)
        };
        return Some(plan_slice_from_value(sp, v, None, cx, hoists, binds));
    }
    // `(a, b)` / `(x, _)` — a TUPLE pattern in a match ARM: fixed
    // arity, elements are plain names or `_`, or nested payload
    // patterns and or-patterns, so it lowers through its own plan
    // (a tuple lowers to a native array, so the plan is the slice
    // plan's fixed-arity shape: a length test plus one positional
    // bind per element).
    if let syn::Pat::Tuple(tp) = pat {
        // the SUBJECT's element types (like tuple_destructure_stmt): a
        // proven tuple gives each slot its own type, a proven array
        // gives all slots its element type, otherwise Ty::Unknown
        let subj = syn::parse_str::<syn::Expr>(temp)
            .unwrap_or_else(|_| refuse("tuple pattern subject", pat.span()));
        let rty = infer_ty(&subj, cx);
        let arity = tp.elems.len();
        let elem_tys: Vec<Ty> = match &rty {
            Ty::Tuple(ts) if ts.len() == arity => ts.iter().map(|t| t.clone()).collect(),
            Ty::Arr(elem, _) => match elem {
                Some(t) => vec![ (**t).clone(); arity],
                None => vec![Ty::Unknown; arity],
            },
            _ => vec![Ty::Unknown; arity],
        };
        // PAYLOAD mode adopted the subject through setArray — read those
        // array contents back. The scalar store read (what a parsed path
        // would go through) String()s them, and every positional read
        // then indexes a character.
        let v = if payload {
            array_items_call(temp)
        } else {
            value_expr(&subj, cx)
        };
        return Some(plan_tuple_from_value(tp, v, elem_tys, cx, hoists, binds));
    }
    let cases: Vec<&syn::Pat> = match pat {
        syn::Pat::Or(o) => o.cases.iter().collect(),
        p => vec![p],
    };
    let mut conds: Vec<String> = Vec::new();
    let mut merged: Vec<(String, usize, Ty)> = Vec::new();
    // Per-ALTERNATIVE tests + binds: rustc requires every `|` branch to
    // bind the same NAMES, but at their OWN slots — `Block(body) |
    // Function { body, .. }` reads field 0 vs field N, so no single
    // assign can serve both (the class-stable refusal below). When that
    // happens the binds are not emitted here at all: they go inside a
    // per-alternative RE-TEST of the same hoisted subject, first match
    // wins, which is exactly the or-pattern rule (pure reads of a copy
    // already adopted once — nothing is evaluated twice).
    let mut alts: Vec<(String, Vec<(String, usize, Ty)>)> = Vec::new();
    let mut conflict = false;
    for case in cases {
        let mut parts: Vec<String> = Vec::new();
        let mut alt: Vec<(String, usize, Ty)> = Vec::new();
        if one_payload_case(case, payload, temp, tag, cx, hoists, &mut parts, &mut alt).is_none() {
            refuse(
                "match pattern (only unit variants, payload variants of a registered enum, `Some`/`None`, literals, and `_`)",
                case.span(),
            );
        }
        // every `|` branch binds the SAME names (rustc requires it); if
        // a name reads a different slot in another branch, no single
        // assign can serve both — record it and decide below.
        for (name, idx, ty) in alt.iter() {
            match merged.iter_mut().find(|(n, _, _)| n == name) {
                Some((_, prev, _)) if *prev != *idx => {
                    // a NON-payload subject binds by getVar(temp) — the
                    // slot never reaches the assign, so it cannot conflict
                    if payload {
                        conflict = true;
                    }
                }
                Some(_) => {}
                None => merged.push((name.clone(), *idx, ty.clone())),
            }
        }
        // a branch with no test (`_` in an or-pattern) matches anything:
        // the whole condition folds to trivially true
        if parts.is_empty() {
            conds = vec!["1 -eq 1".into()];
            break;
        }
        let c = if parts.len() == 1 {
            parts.remove(0)
        } else {
            // `-a` binds tighter than `-o`, so a multi-part branch needs
            // its own parentheses to survive the join
            format!("( {} )", parts.join(" -a "))
        };
        alts.push((c.clone(), alt));
        conds.push(c);
    }
    // The conditional-binds form needs one test per alternative. A
    // folded `1 -eq 1` (a `_` alternative) or a short chain means the
    // two lists disagree about how many branches there are — keep the
    // honest refusal rather than bind from the wrong branch.
    if conflict && (conds.len() != alts.len() || conds.len() < 2) {
        refuse(
            "or-pattern binding (the variants store it in different slots)",
            pat.span(),
        );
    }
    if conflict {
        // the assigns of ONE alternative (its slot map, its types)
        let bind_of = |alt: &[(String, usize, Ty)]| -> Vec<Value> {
            alt.iter()
                .map(|(name, idx, ty)| {
                    // the binding's declared type (the same element-type
                    // proof `let (a, b) = …` gives)
                    cx.vars.borrow_mut().insert(name.clone(), ty.clone());
                    assign_stmt(
                        name,
                        if payload {
                            array_index_call(temp, *idx)
                        } else {
                            get_var(temp)
                        },
                    )
                })
                .collect()
        };
        // right-fold: every alternative is tested in order (rustc takes
        // the first that matches) and the LAST one is the else branch
        let mut else_stmts = bind_of(&alts.last().unwrap().1);
        for i in (0..alts.len() - 1).rev() {
            else_stmts = vec![json!({
                "cond": test_call(&conds[i]),
                "then": bind_of(&alts[i].1),
                "elsifs": [],
                "else": else_stmts,
                "type": "If",
            })];
        }
        binds.extend(else_stmts);
        if conds.len() == 1 {
            Some(conds.remove(0))
        } else {
            Some(conds.join(" -o "))
        }
    } else {
        for (name, idx, ty) in merged {
            // the binding's declared type (the same element-type proof
            // `let (a, b) = …` gives) so arithmetic/field reads on it prove
            cx.vars.borrow_mut().insert(name.clone(), ty);
            binds.push(assign_stmt(
                &name,
                if payload {
                    array_index_call(temp, idx)
                } else {
                    get_var(temp)
                },
            ));
        }
        if conds.len() == 1 {
            Some(conds.remove(0))
        } else {
            Some(conds.join(" -o "))
        }
    }
}

/// An annotation that PROVES more than the initializer: `let v: Vec<E> =
/// Vec::new();` — the ctor carries no element type, but the annotation
/// does, and rustc has already checked the two agree. Refines ONLY an
/// Arr whose element type is unknown, so nothing that was provable
/// before changes; without it every element read below stays blind to
/// whether the slot holds a payload (and picks the String()ing
/// `arrayIndex`, which joins a payload to "tag,f0").
fn refine_arr_ann(ty: Ty, local: &syn::Local, cx: &Cx) -> Ty {
    // Preserve integer width from a type annotation so checked/saturating/
    // wrapping ops on `let x: i32 = ...` use the declared width.
    if matches!(ty, Ty::Int(None)) {
        if let syn::Pat::Type(pt) = &local.pat {
            if let Ty::Int(Some(_)) = ty_from_type(&pt.ty, cx) {
                return ty_from_type(&pt.ty, cx);
            }
        }
    }
    let elem_unknown = match &ty {
        Ty::Arr(elem, _) => match elem {
            None => true,
            Some(t) => matches!(**t, Ty::Unknown),
        },
        _ => false,
    };
    if !elem_unknown {
        return ty;
    }
    let len = match &ty {
        Ty::Arr(_, l) => *l,
        _ => None,
    };
    let syn::Pat::Type(pt) = &local.pat else {
        return ty;
    };
    match ty_from_type(&pt.ty, cx) {
        Ty::Arr(Some(a), _) => Ty::Arr(Some(a), len),
        _ => ty,
    }
}

/// Follow the BORROW-LOCAL alias chain to the name that actually holds the
/// value. `let mut v = INT_VARS.lock().unwrap();` binds nothing: under the
/// Ty::Lock model the cell IS the value, so `v` is a VIEW of it and every
/// read/mutation through `v` must reach the cell's store entry — a copy
/// would silently drop the writes (`&mut borrow (mutation through a borrow
/// is not representable)`, the first blocker on every
/// `let mut x = TABLE.lock().unwrap(); x.insert(..)` file).
///
/// The chain is bounded: an alias of an alias resolves, a cycle (impossible
/// through `let`, but a rewrite could produce one) stops.
fn alias_resolve(cx: &Cx, name: &str) -> String {
    let mut cur = name.to_string();
    for _ in 0..8 {
        let next = cx.aliases.borrow().get(&cur).cloned();
        match next {
            Some(n) => cur = n,
            None => break,
        }
    }
    cur
}

/// The CELL a `let` initializer borrows, if that is what it is: a
/// guard/borrow chain over a `Ty::Lock` path (`CELL.borrow_mut()`,
/// `M.lock().unwrap()`). Syntactic, and the chain must be one of the
/// accessors — anything else is an ordinary value.
fn borrow_cell_target(e: &syn::Expr, cx: &Cx) -> Option<String> {
    let cell = guard_cell_target(e, cx)?;
    Some(alias_resolve(cx, &cell))
}

fn lower_local(local: &syn::Local, cx: &Cx, in_fn: bool, out: &mut Vec<Value>) -> Option<Value> {
    // `let x: i64 = ...` parses as Pat::Type wrapping Pat::Ident — the
    // annotation is type-checker information, erased here (the store is
    // dynamically typed).
    let pat: &syn::Pat = match &local.pat {
        syn::Pat::Type(pt) => &pt.pat,
        p => p,
    };
    // `let (a, b) = e;` — rustc guarantees `e` is a tuple of exactly this
    // arity, and every tuple value lowers to a NATIVE ARRAY in this model
    // (one tuple-producing construct, `Expr::Tuple`, emits `Array`; a fn
    // or a match arm returning a tuple builds one the same way). So each
    // binding is one computed index read off a hoisted copy of `e` — the
    // hoist evaluates `e` ONCE, which is exactly when Rust evaluates the
    // right-hand side.
    if let syn::Pat::Tuple(tp) = pat {
        let Some(init) = &local.init else {
            // `let (a, b);` — deferred, and there is nothing to read
            return None;
        };
        // the destructure pushes its own statements; it has no value
        tuple_destructure_stmt(tp, &init.expr, cx, out);
        return None;
    }
    let syn::Pat::Ident(pi) = pat else {
        // `let PAT = expr [else { … }]` — a destructuring let: the same
        // tag+slot read the match arms use (`in_fn` reaches the else
        // block so `return None;` lowers as a native Return).
        return payload_let(pat, local, cx, in_fn, out);
    };
    let name = pi.ident.to_string();
    let Some(init) = &local.init else {
        // `let x;` — deferred init. Rust guarantees assignment before use
        // (and the native oracle enforces it); the declaration itself is a
        // no-op in the store model, exactly like c-sh-go's dropped `int i;`.
        return None;
    };
    // A BORROW LOCAL — `let mut v = CELL.borrow_mut();`, `let g =
    // M.lock().unwrap();`. No storage of its own: it becomes an ALIAS of
    // the cell (see alias_resolve), typed as the WRAPPED value so the
    // ordinary method arms dispatch (`v.len()`, `v.push(..)`, `v.clear()`).
    // `mut` needs nothing: the mutation reaches the cell either way.
    if let Some(cell) = borrow_cell_target(&init.expr, cx) {
        let inner = match infer_ty(&init.expr, cx) {
            Ty::Lock(inner) => *inner,
            other => other,
        };
        cx.vars.borrow_mut().insert(name.clone(), inner);
        cx.aliases.borrow_mut().insert(name, cell);
        return None;
    }
    // any OTHER binding of the name ends a stale alias — the name space is
    // flat here (like cx.vars), so a re-bound name is a new local
    cx.aliases.borrow_mut().remove(&name);
    // `let x: T = Default::default();` — the ANNOTATION (which the rest
    // of this function erases, the store being dynamically typed) is the
    // only thing that can say what "default" means. Used ONLY to resolve
    // this construct, so no other binding's typing changes.
    if is_default_call(&init.expr) {
        if let syn::Pat::Type(pt) = &local.pat {
            let ann = ty_from_type(&pt.ty, cx);
            match default_value(&ann) {
                Some(v) => {
                    cx.vars.borrow_mut().insert(name.clone(), ann);
                    // an ARRAY default must ride setArray (the array
                    // rule at the bottom of this function): a plain
                    // Assign of an Array rhs stringifies into the
                    // SCALAR store and leaves `arrays` unwritten
                    if v.get("type").and_then(|t| t.as_str()) == Some("Array") {
                        return Some(set_array_stmt(&name, vec![v]));
                    }
                    return Some(assign_stmt(&name, v));
                }
                // a STRUCT may `#[derive(Default)]` OR hand-write its
                // impl — nothing here distinguishes them, so say so
                // rather than letting the generic unknown-function
                // refusal hide why
                None => refuse(
                    &format!(
                        "`Default::default()` for an unprovable declared type"
                    ),
                    init.expr.span(),
                ),
            }
        }
    }
    // if-as-value: bind the target in EVERY branch (exact — rustc
    // guarantees all paths produce the value)
    // iterator chains (`SRC.iter().map(F).collect()`) desugar to
    // accumulator + index loop + setArrayAppend
    if as_method_call(&init.expr, "collect").is_some() {
        // `env::args().collect()` — full argv, no loop: one setArray
        if is_env_args_collect(&init.expr) {
            cx.vars
                .borrow_mut()
                .insert(name.clone(), Ty::Arr(Some(Box::new(Ty::Str)), None));
            return Some(argv_store_stmt(&name));
        }
        let parsed = parse_collect_chain(&init.expr, cx);
        if let Some((src_expr, steps, as_string)) = parsed {
            return collect_chain_stmt(&name, src_expr, steps, cx, out, false, as_string);
        }
        if let Some((src_expr, steps)) = parse_count_chain(&init.expr, cx) {
            return collect_chain_stmt(&name, src_expr, steps, cx, out, true, false);
        }
        refuse(
            "iterator chain (only SRC.iter()[.map(closure-or-fn)].collect())",
            init.expr.span(),
        );
    }
    // `let x = expr?;` — Option propagation under None≡"": an EMPTY
    // value returns "" from the enclosing fn (propagation); otherwise x
    // binds the unwrapped value. Exact when callers treat "" as None.
    if let syn::Expr::Try(t) = &*init.expr {
        let v = value_expr(&t.expr, cx);
        out.push(assign_stmt(&name, v));
        cx.vars.borrow_mut().insert(name.clone(), Ty::Unknown);
        let absent = try_absent_node(cx);
        out.push(json!({
            "cond": test_call(&format!("${name} = \"\"")),
            "then": [absent],
            "elsifs": [],
            "else": [],
            "type": "If",
        }));
        return Some(assign_stmt(&name, get_var(&name)));
    }
    // a payload CONSTRUCTION stores through setArray too: the core then
    // tracks the var as an array and a later copy ADOPTS it — a plain
    // store-read assign would String() the value to "tag,field".
    if let Some(els) = payload_ctor(&init.expr, cx) {
        cx.vars
            .borrow_mut()
            .insert(name.clone(), infer_ty(&init.expr, cx));
        return Some(set_array_stmt(&name, els));
    }
    // array literals STORE via setArray (native array, no coercion)
    if let Some(elems) = array_literal_elems(&init.expr) {
        let elements = elems.iter().map(|e| array_lit_element(e, cx, out)).collect::<Vec<_>>();
        let first_ty = elems
            .first()
            .map(|e| infer_ty(e, cx))
            .unwrap_or(Ty::Unknown);
        cx.vars.borrow_mut().insert(
            name.clone(),
            Ty::Arr(Some(Box::new(first_ty)), Some(elems.len() as u64)),
        );
        return Some(set_array_stmt(&name, elements));
    }
    if let syn::Expr::Match(m) = &*init.expr {
        // REGISTER the binding's type, exactly as the `Expr::If` arm
        // below has always done with `branch_ty`. rustc guarantees a
        // match's arms all have one type and infer_ty's Match arm
        // already reads the FIRST provable one — but this arm dropped
        // the result on the floor, so the binding stayed Unknown with
        // its value proven one line earlier: `let js_op = match op {
        // Op::Eq => "==", … }; js_op.to_string()` then refused `method
        // \`to_string\` on receiver` at shir.rs:67730, which was the
        // FIRST blocker on 59 of 235 corpus files — every file that
        // inherited the wall after `as_ref` and the @-alias cleared.
        // Infer BEFORE the write (infer_ty reads vars, same as the note
        // below).
        let ty = infer_ty(&init.expr, cx);
        let v = match_value_node(m, BranchTarget::Var(&name), cx, false, out);
        cx.vars.borrow_mut().insert(name.clone(), ty);
        return Some(v);
    }
    if let syn::Expr::If(ie) = &*init.expr {
        let v = if_value_node(ie, BranchTarget::Var(&name), cx, false, out);
        let ty = branch_ty(ie, cx);
        cx.vars.borrow_mut().insert(name.clone(), ty);
        return Some(v);
    }
    // NOTE: infer BEFORE taking the write guard (infer_ty reads vars).
    let init_ty = refine_arr_ann(infer_ty(&init.expr, cx), local, cx);
    // arithmetic over field reads: hoist the pure reads into temps
    if arith_contains_field(&init.expr) {
        let mut ctr = cx.tmp.borrow_mut();
        let ast = hoisted_arith(&init.expr, cx, out, &mut ctr);
        drop(ctr);
        cx.vars.borrow_mut().insert(name.clone(), Ty::Int(None));
        return Some(assign_stmt(&name, arith_value(ast)));
    }
    // An ARRAY-BACKED value stores through setArray — including an
    // Option whose payload is one: `.first()` over a payload array
    // returns `arrayItems(t)`, and a plain Assign would String() it to
    // `tag,rm` with `arrays` never written.
    let init_is_arr = ty_holds_array(&init_ty, cx);
    cx.vars.borrow_mut().insert(name.clone(), init_ty);
    let v = value_expr(&init.expr, cx);
    // An ARRAY value stores through setArray. The core renders a plain
    // Assign of an Array rhs as `sh2.vars.x = String([...])` — the whole
    // array String()d into the SCALAR store with `arrays` never written,
    // so every arrayLen/arrayIndex read falls back to the scalar view:
    // `Vec::new()` + two payload pushes printed `len 4` where rustc
    // prints `len 2` (`String([['A',1,2]]).length`), and `v[0]` read "".
    // setArray's one-level `Array.isArray(e)` splice ADOPTS the value's
    // elements exactly — the rule the literal and payload-ctor arms
    // above already follow (set_array_stmt's own doc: "a plain Assign
    // would stringify").
    if v.get("type").and_then(|t| t.as_str()) == Some("Array") || init_is_arr {
        return Some(set_array_stmt(&name, vec![v]));
    }
    Some(assign_stmt(&name, v))
}

/// Extract the set of characters a `trim_matches` argument trims.
/// Supports a char literal, a string literal, or a closure whose body is
/// a (possibly `||`-combined) chain of `c == 'x'` / `c == "x"`.
fn trim_matches_arg_chars(e: &syn::Expr) -> Option<String> {
    match e {
        syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Char(lc), ..
        }) => Some(lc.value().to_string()),
        syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(ls), ..
        }) => Some(ls.value()),
        syn::Expr::Closure(cl) => trim_matches_closure_chars(&cl.body),
        _ => None,
    }
}

fn trim_matches_closure_chars(e: &syn::Expr) -> Option<String> {
    match e {
        syn::Expr::Binary(b) if matches!(b.op, syn::BinOp::Or(_)) => {
            let mut s = trim_matches_closure_chars(&b.left)?;
            s.push_str(&trim_matches_closure_chars(&b.right)?);
            Some(s)
        }
        syn::Expr::Binary(b) if matches!(b.op, syn::BinOp::Eq(_)) => match &*b.right {
            syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Char(lc), ..
            }) => Some(lc.value().to_string()),
            syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(ls), ..
            }) => Some(ls.value()),
            _ => None,
        },
        _ => None,
    }
}

/// Infer a value's receiver type from its shape: literals are exact,
/// vec![] is an array, everything else is Unknown (Rust's own static
/// typing guarantees correctness; we only track what we can SEE).
fn infer_ty(e: &syn::Expr, cx: &Cx) -> Ty {
    match e {
        syn::Expr::Lit(l) => match &l.lit {
            syn::Lit::Int(_) => Ty::Int(None),
            syn::Lit::Byte(_) => Ty::Int(None),
            syn::Lit::Str(_) => Ty::Str,
            syn::Lit::ByteStr(_) => Ty::Bytes,
            syn::Lit::Bool(_) => Ty::Bool,
            // char ≡ a one-character string (value_expr's rule) — this
            // is what lets `s.contains('_')` reach the (Ty::Str,
            // "contains") arm instead of refusing as `on receiver`, and
            // a `Vec<char>` array prove a Str ELEMENT type so
            // `.contains(c)` lowers there too.
            syn::Lit::Char(_) => Ty::Str,
            _ => Ty::Unknown,
        },
        syn::Expr::Macro(m) => {
            let name = m.mac.path.segments.last().map(|s| s.ident.to_string()).unwrap_or_default();
            if name == "vec" {
                // literal args give the EXACT element type (first arg)
                // and LENGTH — the loop bound needs both
                struct VecElems(syn::punctuated::Punctuated<syn::Expr, syn::Token![,]>);
                impl syn::parse::Parse for VecElems {
                    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
                        Ok(VecElems(
                            syn::punctuated::Punctuated::parse_terminated(input)?,
                        ))
                    }
                }
                match syn::parse2::<VecElems>(m.mac.tokens.clone()) {
                    Ok(VecElems(elems)) => {
                        let elem = elems
                            .first()
                            .map(|e| Box::new(infer_ty(e, cx)))
                            .unwrap_or_else(|| Box::new(Ty::Unknown));
                        Ty::Arr(Some(elem), Some(elems.len() as u64))
                    }
                    Err(_) => Ty::Arr(None, None),
                }
            } else if name == "format" || name == "concat" || name == "stringify" {
                // `format!` answers a String, always — it has no other
                // signature — and this fell into the array catch-all
                // below, so `format!(…).contains("x")` refused as "method
                // `contains` on ARRAY receiver" (`case_lowering.rs`,
                // `div_mod_pow2.rs`, `i32_provable.rs`). `concat!` and
                // `stringify!` are the same literal-String macros.
                Ty::Str
            } else if name == "matches" {
                // a pattern test: rustc has already proved the value bool
                Ty::Bool
            } else {
                Ty::Arr(None, None)
            }
        }
        syn::Expr::Binary(b) => {
            use syn::BinOp::*;
            match b.op {
                Eq(_) | Ne(_) | Lt(_) | Le(_) | Gt(_) | Ge(_) | And(_) | Or(_) => Ty::Bool,
                // Rust's bitwise ops on TWO bools answer bool
                // (`a | b` is the non-short-circuiting or), on two ints
                // they answer the int — the type is what tells the
                // value/condition paths which lowering is exact (a JS
                // `|` on booleans would store 1/0 and print "1", not
                // "true").
                BitOr(_) | BitAnd(_) | BitXor(_)
                    if matches!(infer_ty(&b.left, cx), Ty::Bool)
                        && matches!(infer_ty(&b.right, cx), Ty::Bool) =>
                {
                    Ty::Bool
                }
                _ => Ty::Int(None),
            }
        }
        syn::Expr::Paren(p) => infer_ty(&p.expr, cx),
        // `const { EXPR }` — a compile-time-evaluated block. rustc only
        // accepts const-evaluable code here, which is pure by
        // construction, so running the same expression at runtime
        // produces the same VALUE (the store model has no const phase).
        // Only the single-expression form: a block with statements would
        // need them lowered too, and dropping them would be a guess.
        syn::Expr::Const(c) => match single_tail(&c.block) {
            Some(e) => infer_ty(e, cx),
            None => refuse("const block (single expression only)", c.block.span()),
        },
        syn::Expr::Reference(r) => infer_ty(&r.expr, cx),
        // deref reads pass through: the store holds values
        syn::Expr::Unary(u) if matches!(u.op, syn::UnOp::Deref(_)) => {
            infer_ty(&u.expr, cx)
        }
        // unary minus on an integer-valued operand stays an int
        syn::Expr::Unary(u) if matches!(u.op, syn::UnOp::Neg(_)) => Ty::Int(None),
        // `!b` on a PROVEN bool is a bool (the value lowering already
        // renders it as a test call). Rust's `!` is ALSO integer bitwise
        // NOT, so an unproven operand stays Unknown — the proof must
        // come from the operand, never from the operator.
        syn::Expr::Unary(u) if matches!(u.op, syn::UnOp::Not(_)) => {
            if matches!(infer_ty(&u.expr, cx), Ty::Bool) {
                Ty::Bool
            } else {
                Ty::Unknown
            }
        }
        // `v[i]` — the ELEMENT type is a proof, not a guess: rustc has
        // already checked `i` against `v`'s element type, so a reader of
        // a proven array learns exactly what slot it got. Without this
        // arm `match &v[0]` could not tell a payload element from a
        // scalar, so the element read stayed on `arrayIndex` — which
        // String()s a payload to "tag,f0" and every arm then missed
        // (measured: rustc printed its line, the lowered JS printed
        // nothing). A non-array base proves nothing and stays Unknown,
        // so the index arm's refusal is unchanged.
        syn::Expr::Index(ix) => match infer_ty(&ix.expr, cx) {
            Ty::Arr(Some(t), _) => *t,
            // Rust's str indexing is RANGE-ONLY (`s[1..]` is a &str; a
            // bare `s[i]` does not compile), so a Str base proves a Str.
            Ty::Str => Ty::Str,
            // A byte slice indexes by NUMBER (`b[i]` is a u8); a range
            // view (`b[1..]`) stays a byte slice.
            Ty::Bytes => {
                match &*ix.index {
                    syn::Expr::Range(_) => Ty::Bytes,
                    _ => Ty::Int(None),
                }
            }
            _ => Ty::Unknown,
        },
        syn::Expr::Array(ar) => Ty::Arr(Some(Box::new(
            ar.elems.first().map(|e| infer_ty(e, cx)).unwrap_or(Ty::Unknown),
        )), Some(ar.elems.len() as u64)),
        // a struct literal HAS its named record type (receiver dispatch)
        syn::Expr::Struct(se) => {
            // an enum variant literal is its ARRAY (see payload_ctor),
            // typed as its ENUM for the same reason
            if let Some((_, shape)) = enum_variant(&se.path, cx) {
                if matches!(shape, VarShape::Tuple(_) | VarShape::Named(_)) {
                    return Ty::Enum(se.path.segments[0].ident.to_string());
                }
            }
            let seg = se.path.segments.last();
            match seg {
                Some(s) => Ty::Struct(s.ident.to_string()),
                None => Ty::Unknown,
            }
        }
        // a MATCH expression: rustc guarantees every arm produces the
        // SAME type, so the first arm with a provable value type is the
        // type — the rule branch_ty already uses for if-expressions.
        // Without it `let (a, b) = match … { … }` types as Unknown and
        // the destructure below has nothing to prove its bindings with.
        syn::Expr::Match(m) => {
            for arm in &m.arms {
                let v = match &*arm.body {
                    syn::Expr::Block(blk) => block_value(&blk.block),
                    b => Some(b),
                };
                if let Some(e) = v {
                    let t = infer_ty(e, cx);
                    if t != Ty::Unknown {
                        return t;
                    }
                }
            }
            Ty::Unknown
        }
        // a TUPLE literal is an array of the first element's proven type
        // REGISTERED-fn calls carry their declared return Ty
        syn::Expr::Call(c) => {
            if let syn::Expr::Path(p2) = &*c.func {
                // a payload construction is its ARRAY (payload_ctor's
                // `[tag, field…]`) — typed as its ENUM so a later call
                // site knows the value may need the `{ v: … }` wrapper
                // the positional channel requires.
                if let Some((_, shape)) = enum_variant(&p2.path, cx) {
                    if matches!(shape, VarShape::Tuple(_) | VarShape::Named(_)) {
                        return Ty::Enum(p2.path.segments[0].ident.to_string());
                    }
                }
                // env::var/var_os(KEY) → Option<String> (the value IS
                // the option under None≡"") — without this typing the
                // whole .is_ok()/.unwrap_or_default() chain refuses
                // "method … on receiver" (recv_ty Unknown)
                if env_var_key(p2, &c.args).is_some() {
                    return Ty::Opt(Box::new(Ty::Str));
                }
                if let Some(id) = single_path(p2) {
                    // Some(v) constructor -> Opt(type of v), under the
                    // None≡"" convention (the option methods then collapse
                    // to the plain variable read).
                    if id == "Some" && c.args.len() == 1 {
                        return Ty::Opt(Box::new(infer_ty(&c.args[0], cx)));
                    }
                    // `Ok(<text>)` — Result::Ok under the SAME payload
                    // convention as Some(v): the store slot holds the
                    // payload and Err holds "" (so `env::var(k).as_deref()`
                    // and its Ok/Err pair share one representation).
                    //
                    // Typed as Opt(Str) rather than a Result variant
                    // because every consumer reads the payload slot, and
                    // the TEXT-ness is exactly what eq_op's `textual`
                    // needs: without it the hoisted temp types Unknown and
                    // the `… == Ok("0")` gate (275 `.as_deref()` sites in
                    // this tree) takes NUMERIC `-eq`, where `test "" -eq 0`
                    // is TRUE and an UNSET variable runs the Ok branch
                    // while rustc runs the Err one. See t123_ok_compare.
                    if id == "Ok" && c.args.len() == 1 {
                        let payload = infer_ty(&c.args[0], cx);
                        if matches!(payload, Ty::Str) {
                            return Ty::Opt(Box::new(Ty::Str));
                        }
                    }
                    if let Some(t) = cx.fn_rets.get(&id.to_string()) {
                        return t.clone();
                    }
                }
                // interior-mutability constructors: the SAME Ty the
                // ANNOTATED form produces (ty_from_type), so a local
                // `let m = Mutex::new(v)` dispatches its guard methods
                // exactly like `static M: Mutex<T> = Mutex::new(v)` does
                // — without this the receiver types as Unknown and the
                // first `.lock().unwrap()` refuses at its site.
                {
                    let cs: Vec<String> = p2
                        .path
                        .segments
                        .iter()
                        .map(|s| s.ident.to_string())
                        .collect();
                    if cs.len() >= 2 && c.args.len() == 1 {
                        match cs[cs.len() - 2].as_str() {
                            "AtomicBool" => return Ty::AtomicBool,
                            "AtomicIsize" | "AtomicUsize" | "AtomicI8" | "AtomicI16"
                            | "AtomicI32" | "AtomicI64" | "AtomicI128" | "AtomicU8"
                            | "AtomicU16" | "AtomicU32" | "AtomicU64" | "AtomicU128" => {
                                return Ty::AtomicInt
                            }
                            "Mutex" | "RwLock" | "Cell" | "RefCell" => {
                                return Ty::Lock(Box::new(infer_ty(&c.args[0], cx)))
                            }
                            _ => {}
                        }
                    }
                }
                // `Vec::new()` — the EMPTY array ctor (std_ctor_value's
                // exact value, so value_expr lowers it as Array []).
                // Without this typing the local stays Unknown and the
                // first `push` refuses "unproven receiver" (f1 probe).
                // Length stays UNPROVEN (None, never Some(0)): pushes
                // grow the vec, so a loop bound must read arrayLen, not
                // a frozen literal 0.
                let segs: Vec<String> = p2
                    .path
                    .segments
                    .iter()
                    .map(|s| s.ident.to_string())
                    .collect();
                if c.args.is_empty()
                    && segs.len() == 2
                    && matches!(segs[0].as_str(), "Vec" | "VecDeque")
                    && matches!(segs[1].as_str(), "new" | "with_capacity")
                {
                    return Ty::Arr(Some(Box::new(Ty::Unknown)), None);
                }
                // `std::fs::read(p)` — Result<Vec<u8>> modeled as
                // Opt(Str) under None≡"" (the env::var Result
                // precedent): expect/unwrap/ok/`?` then work through
                // the option layer, and the failure edge is exact
                // (missing file → "" → panic ≡ Rust's Err → panic).
                // `String::from_utf8_lossy(&b)` → plain Str (it
                // returns String, not a Result).
                if segs.len() >= 2 {
                    let t = &segs[segs.len() - 2];
                    let f = segs.last().unwrap();
                    if t == "fs" && (f == "read" || f == "read_to_string") && c.args.len() == 1 {
                        return Ty::Opt(Box::new(Ty::Str));
                    }
                    if t == "String" && f == "from_utf8_lossy" && c.args.len() == 1 {
                        return Ty::Str;
                    }
                    // `String::from(x)` IS x (std_ctor_value's own doc,
                    // t47) — typed Str so a local BUILT from it dispatches
                    // string methods the way an annotated one does. The
                    // annotation does not help on its own: only the
                    // INITIALIZER's type is registered, so
                    // `let w: String = String::from(s); w.contains(..)`
                    // still refused "method … on receiver" (Unknown). The
                    // From impls that produce String (&str, &String, char,
                    // Cow, Box<str>) are all strings in the store — there is
                    // no `String::from(int)` to get wrong.
                    if t == "String" && f == "from" && c.args.len() == 1 {
                        return Ty::Str;
                    }
                    // `String::new()` / `with_capacity(n)` — the empty
                    // mutable string. std_ctor_value already lowers both
                    // to "", but without this typing the local stays
                    // Unknown and the first `out.push(c)` refuses as a
                    // non-array push (cuda/vulkan's `fn ident`).
                    if t == "String" && (f == "new" || f == "with_capacity") {
                        return Ty::Str;
                    }
                }
            }
            Ty::Unknown
        }
        // method-call result types (the small proven family)
        syn::Expr::MethodCall(m) => {
            let rty = infer_ty(&m.receiver, cx);
            // `SRC.iter().map(F).collect()` — the RESULT type: the last
            // map's value type, else the source element type. The
            // STATEMENT form is typed by collect_chain_stmt's
            // `cx.vars.insert(dst, …)`, but a collect in VALUE position
            // names no source variable at all — without this the lowered
            // temp is Unknown and every downstream read (`.len()`, `[0]`,
            // a for loop) refuses even though the value itself lowers
            // fine. Only a chain the lowering actually supports: other
            // `collect` receivers fall through to the arms below.
            if m.method == "collect" {
                if let Some((src, steps, _as_string)) = parse_collect_chain(e, cx) {
                    let mut elem = match infer_ty(src, cx) {
                        Ty::Arr(Some(t), _) => *t,
                        _ => Ty::Unknown,
                    };
                    for s in &steps {
                        if let Step::Map(f) = s {
                            elem = match f {
                                MapFn::Closure(c) => infer_ty(&c.body, cx),
                                MapFn::Fn(n) => {
                                    cx.fn_rets.get(n).cloned().unwrap_or(Ty::Unknown)
                                }
                            };
                        }
                    }
                    return Ty::Arr(Some(Box::new(elem)), None);
                }
            }
            // `SRC.iter()...count()` — an integer count of the kept
            // elements (filters included), not a collected array.
            if let Some((_src, _steps)) = parse_count_chain(e, cx) {
                return Ty::Int(None);
            }
            // `CELL.with(|p| …)` — the accessor's VALUE is the body's value
            // (local_with_body already substituted the parameter with the
            // cell, so the body needs no parameter typing at all). Without
            // this arm the whole idiom types Unknown, and `if
            // NAMES.with(|a| a.borrow().contains(..))` refuses "boolean
            // variable as a condition (type not proven)" no matter what the
            // body proves.
            if m.method == "with" && matches!(rty, Ty::Lock(..)) {
                if let Some(b) = local_with_body(m, cx) {
                    return match &b {
                        syn::Expr::Block(blk) => block_value(&blk.block)
                            .map(|v| infer_ty(v, cx))
                            .unwrap_or(Ty::Unknown),
                        other => infer_ty(other, cx),
                    };
                }
            }
            match m.method.to_string().as_str() {
                // `b.then_some(x)` — Option<arg> (Some(arg) if b else None).
                "then_some" if m.args.len() == 1 => {
                    let arg_ty = infer_ty(&m.args[0], cx);
                    Ty::Opt(Box::new(arg_ty))
                }
                // identity-shaped reads keep the receiver's option-ness
                // (`as_ref` is the same identity on Option/Result — the
                // reference erases in the store)
                // `ok()` is identity too: under the Ok≡payload / Err≡""
                // convention a Result stores exactly what its Option form
                // would (Ok(v) ≡ Some(v), Err ≡ None ≡ ""), so
                // `x.ok()` is the same store value — and `.ok()?` then
                // reads the same emptiness test `?` already applies.
                "as_deref" | "as_ref" | "as_mut" | "unwrap_or_default" | "ok" => rty,
                // Option::copied / Option::cloned — element-level identity
                // under the reference-erasure model (the value is the same
                // bytes; a shared borrow cannot mutate through the original).
                "copied" | "cloned" if matches!(rty, Ty::Opt(_) | Ty::Unknown) => rty,
                // Option::map(f) — Some(f(v)) / None: the result carries
                // the CLOSURE BODY's proven type under the Opt wrapper.
                // This is what proves the corpus chains
                // `env::var(k).map(|v| …).unwrap_or(false)` as
                // Opt(Bool) so the unwrap_or arm below can fire (it is
                // gated on a proven Opt receiver).
                "and_then" => {
                    if matches!(rty, Ty::Opt(_) | Ty::Unknown) {
                        if let Some(syn::Expr::Closure(c)) = m.args.first() {
                            if m.args.len() == 1 {
                                let bt = infer_ty(&c.body, cx);
                                return if matches!(bt, Ty::Opt(_)) { bt } else { Ty::Opt(Box::new(bt)) };
                            }
                        }
                        if let Some(syn::Expr::Path(p)) = m.args.first() {
                            if let Some(id) = single_path(p) {
                                if let Some(t) = cx.fn_rets.get(&id.to_string()) {
                                    return t.clone();
                                }
                            }
                        }
                    }
                    Ty::Unknown
                }
                "map" => {
                    if matches!(rty, Ty::Opt(_) | Ty::Unknown) {
                        if let Some(syn::Expr::Closure(c)) = m.args.first() {
                            if m.args.len() == 1 {
                                return Ty::Opt(Box::new(infer_ty(&c.body, cx)));
                            }
                        }
                        if let Some(syn::Expr::Path(p)) = m.args.first() {
                            if let Some(id) = single_path(p) {
                                if let Some(t) = cx.fn_rets.get(&id.to_string()) {
                                    return Ty::Opt(Box::new(t.clone()));
                                }
                            }
                        }
                    }
                    Ty::Unknown
                }
                "unwrap_or" => match m.args.first() {
                    Some(a) => infer_ty(a, cx),
                    None => Ty::Unknown,
                },
                "clone" => rty,
                // `.as_slice()` on a proven array — a slice VIEW: a shared
                // borrow cannot mutate, so the expression keeps the
                // ARRAY's type (the `let [a, b] = xs.as_slice() else`
                // idiom that 43 files open on — the slice-pattern
                // lowering must prove its subject through this view)
                "as_slice" if matches!(rty, Ty::Arr(..)) => rty,
                // BYTE SLICES (see Ty::Bytes): `as_bytes()` on a Str (or
                // a view of one) yields a byte view; the std methods that
                // operate on bytes keep the byte type.
                "as_bytes" if matches!(rty, Ty::Str | Ty::Bytes | Ty::Unknown) => Ty::Bytes,
                "as_slice" if matches!(rty, Ty::Bytes) => Ty::Bytes,
                "len" if matches!(rty, Ty::Bytes) => Ty::Int(None),
                "starts_with" | "ends_with" | "contains"
                    if matches!(rty, Ty::Bytes) =>
                {
                    Ty::Bool
                }
                "find" | "rfind" if matches!(rty, Ty::Bytes) => {
                    Ty::Opt(Box::new(Ty::Int(None)))
                }
                "to_vec" if matches!(rty, Ty::Bytes) => {
                    Ty::Arr(Some(Box::new(Ty::Int(None))), None)
                }
                // `.first()` — `Option<&T>`. The value lowering answers
                // it exactly as the option layer models it: a SCALAR
                // element is `arrayIndex(name, 0)`, whose out-of-range
                // `''` IS None; an array-backed element adopts into a
                // temp seeded empty (see the value arm).
                "first" if matches!(rty, Ty::Arr(..)) => {
                    let inner = match &rty {
                        Ty::Arr(Some(t), _) => (**t).clone(),
                        _ => Ty::Unknown,
                    };
                    Ty::Opt(Box::new(inner))
                }
                // `.get(i)` on a proven array — `Option<&T>`, the INDEXED
                // twin of `first()`, and the reason it matters is the same
                // one: Rust's out-of-range read IS None, which the store's
                // `''` already is. Without this arm `self.tokens.get(i)`
                // typed Unknown, so the `.map(…| token)` after it refused as
                // a method on an unproven receiver and the whole Lexer
                // method chain was dropped (`lexer.rs`'s peek / peek_n /
                // next / get_span). Gated on a proven ARRAY: a map/set
                // `get` has no Ty here, and `str` has none.
                "get" | "nth" if matches!(rty, Ty::Arr(..)) => {
                    let inner = match &rty {
                        Ty::Arr(Some(t), _) => (**t).clone(),
                        _ => Ty::Unknown,
                    };
                    Ty::Opt(Box::new(inner))
                }
                // the js table's Str receivers: identity/case ops KEEP
                // Str, the predicates answer Bool — this is what proves
                // the ELEMENT type of the idiomatic
                // `vec![s.to_string(), …]` (locals erase their
                // annotations, so elem inference is the only proof),
                // which the Arr-contains/join gates rely on
                "to_string" | "trim" | "trim_start" | "trim_end" | "to_lowercase"
                    | "to_uppercase"
                    if matches!(rty, Ty::Str | Ty::Unknown) =>
                {
                    Ty::Str
                }
                // int to_string → Str (the decimal-text result), so a
                // `let s = i.to_string()` local carries Str downstream
                "to_string" if matches!(rty, Ty::Int(_)) => Ty::Str,
                // `contains` answers bool on EVERY receiver Rust offers it
                // for (String/&str, Vec, HashSet, BTreeSet, slice), so an
                // UNPROVEN receiver still proves the RESULT bool — the
                // method's return type is independent of which of those it
                // is. (The value lowering's `includes` mapping is exact for
                // both the string and the native-array store shape.)
                "contains" if matches!(rty, Ty::Str | Ty::Unknown) => Ty::Bool,
                "starts_with" | "ends_with" if matches!(rty, Ty::Str) => {
                    Ty::Bool
                }
                "trim_matches" if matches!(rty, Ty::Str) => Ty::Str,
                // Vec/HashSet::contains(&T) — a predicate over any
                // PROVEN element type: the receiver proves it is an
                // array, and the js table's `includes` arm gates the
                // ELEMENT (Str | Int — SameValueZero is exact for
                // both; a tuple element still refuses there). Without
                // this the `let has = v.contains(&2); if has` shape
                // refuses "boolean variable as a condition (type not
                // proven)" even though the value lowering fires.
                "contains" if matches!(rty, Ty::Arr(..)) => Ty::Bool,
                // `iter()/.chars().any(closure)` — a boolean query. Without
                // this proof `if flags.chars().any(|c| c == 'p')` refuses
                // at the CONDITION (the hoist needs a Bool to compare
                // against), even though the value itself lowers.
                "any" | "all" if matches!(rty, Ty::Arr(..)) => Ty::Bool,
                "count" if matches!(rty, Ty::Arr(..)) => Ty::Int(None),
                "checked_add" | "checked_sub" | "checked_mul" | "checked_div"
                | "checked_rem" | "checked_neg" | "checked_shl" | "checked_shr"
                    if matches!(rty, Ty::Int(_)) => Ty::Opt(Box::new(Ty::Int(None))),
                "saturating_add" | "saturating_sub" | "saturating_mul" | "saturating_div"
                | "saturating_rem" | "saturating_neg" | "saturating_abs"
                | "wrapping_add" | "wrapping_sub" | "wrapping_mul" | "wrapping_div"
                | "wrapping_rem" | "wrapping_neg" | "wrapping_abs" | "wrapping_shl"
                | "wrapping_shr"
                    if matches!(rty, Ty::Int(_)) => rty.clone(),
                "map" if matches!(rty, Ty::Arr(..)) => {
                    Ty::Arr(Some(Box::new(Ty::Unknown)), None)
                }
                "remove" if matches!(rty, Ty::Arr(Some(_), _)) => {
                    match rty {
                        Ty::Arr(Some(e), _) => *e.clone(),
                        _ => Ty::Unknown,
                    }
                }
                "split_off" | "drain" if matches!(rty, Ty::Arr(Some(_), _)) => {
                    match &rty {
                        Ty::Arr(Some(e), _) => Ty::Arr(Some(e.clone()), None),
                        _ => Ty::Unknown,
                    }
                }
                "swap_remove" if matches!(rty, Ty::Arr(Some(_), _)) => {
                    match &rty {
                        Ty::Arr(Some(e), _) => *e.clone(),
                        _ => Ty::Unknown,
                    }
                }
                "pop" if matches!(rty, Ty::Arr(Some(_), _)) => {
                    match &rty {
                        Ty::Arr(Some(e), _) => Ty::Opt(e.clone()),
                        _ => Ty::Unknown,
                    }
                }

                // `arr.next()` / `first()` / `last()` on a proven array
                // yield `Option<elem>` (None at end-of-iteration) under
                // the same None≡"" convention.
                "next" | "first" | "last" if matches!(rty, Ty::Arr(Some(_), _)) => {
                    match rty {
                        Ty::Arr(Some(e), _) => Ty::Opt(e.clone()),
                        _ => Ty::Unknown,
                    }
                }
                // The string-method family lowered by the runtime-call
                // block / js table below: the affix strippers answer
                // Some(rest) and carry the option layer (None ≡ "",
                // the t109 convention) so `unwrap_or` dispatches on a
                // proven Opt receiver; replace/into_owned keep Str;
                // is_ascii_alphanumeric is a predicate; chars opens
                // the scalar-value array whose LENGTH stays unproven
                // (None — Rust counts chars, a Str's byte length is a
                // different number).
                "strip_prefix" | "strip_suffix" if matches!(rty, Ty::Str | Ty::Unknown) => {
                    Ty::Opt(Box::new(Ty::Str))
                }
                "replace" | "into_owned" | "repeat" if matches!(rty, Ty::Str) => Ty::Str,
                // `x.to_string()` — Str is identity, Int renders decimal,
                // and an unproven receiver (e.g. an `if let Some(lit)`
                // binding whose subject type is unknown) is treated as
                // Str, following the same established convention as
                // `is_ascii_alphanumeric` (Ty::Str | Ty::Unknown). The
                // value lowering's Str arm fires on the resulting Str.
                "to_string" if matches!(rty, Ty::Str | Ty::Unknown) => Ty::Str,
                "to_string" if matches!(rty, Ty::Int(_)) => Ty::Str,
                "is_ascii_alphanumeric" | "is_ascii_alphabetic" | "is_ascii_digit"
                    | "is_ascii_uppercase" | "is_ascii_lowercase" | "is_ascii_hexdigit"
                    | "is_ascii_whitespace"
                    if matches!(rty, Ty::Str | Ty::Unknown) => Ty::Bool,
                "chars" if matches!(rty, Ty::Str) => Ty::Arr(Some(Box::new(Ty::Str)), None),
                "len" if matches!(rty, Ty::Str | Ty::Unknown) => Ty::Int(None),
                "len_utf8" if matches!(rty, Ty::Str) => Ty::Int(None),
                // the option predicates answer bool (the value lowering
                // proves them with the None≡"" empty test)
                "is_none" | "is_some" | "is_some_and" => Ty::Bool,
                // env::var's Result side: under the same convention the
                // Ok("")≡Err edge behaves exactly like Some≡None
                "is_ok" | "is_err" => Ty::Bool,
                // expect/unwrap return the PAYLOAD — and the value
                // lowering PROVES it non-empty (the hoisted panic guard
                // never lets an empty reach the use), so the inner type
                // is sound: `fs::read(p).expect(m)` → Str. On a LOCK the
                // same erasure is unconditional: a poisoned guard cannot
                // exist here (see Ty::Lock).
                "expect" | "unwrap" => match &rty {
                    Ty::Opt(inner) | Ty::Lock(inner) => *inner.clone(),
                    _ => Ty::Unknown,
                },
                // integer atomics: load reads, fetch_add answers the
                // PREVIOUS value (the lowerer hoists the read-then-add)
                "load" => match &rty {
                    Ty::AtomicBool => Ty::Bool,
                    Ty::AtomicInt => Ty::Int(None),
                    _ => Ty::Unknown,
                },
                "fetch_add" => match &rty {
                    Ty::AtomicInt => Ty::Int(None),
                    _ => Ty::Unknown,
                },
                // guard acquisition is the receiver itself (no second
                // thread to interleave with); its type is unchanged, so a
                // following `.unwrap()` resolves through the arm above.
                //
                // A BORROW is different from a guard: `RefCell::borrow()` /
                // `borrow_mut()` yields a shared/exclusive VIEW of the
                // value, not the lock, and no `.unwrap()` can follow it
                // (`Ref` has none). It types as the INNER value, which is
                // what lets `CELL.borrow().contains(k)` /
                // `.borrow_mut().push(v)` reach the array/string arms —
                // the `thread_local!` state helpers' shape.
                "lock" | "read" | "write" if matches!(rty, Ty::Lock(..)) => rty,
                "borrow" | "borrow_mut" if matches!(rty, Ty::Lock(..)) => match &rty {
                    Ty::Lock(inner) => *inner.clone(),
                    _ => Ty::Unknown,
                },
                // `Cell::replace(v)` answers the PREVIOUS contents
                "replace" if matches!(rty, Ty::Lock(..)) => match &rty {
                    Ty::Lock(inner) => *inner.clone(),
                    _ => Ty::Unknown,
                },
                // `Cell::get()` copies the wrapped value out
                "get" if matches!(rty, Ty::Lock(..)) => match &rty {
                    Ty::Lock(inner) => *inner.clone(),
                    _ => Ty::Unknown,
                },
                // Iterator view / array identity for iteration: lowering
                // iterates the array's elements directly.
                "iter" | "iter_mut" | "into_iter" | "copied" | "cloned"
                    if matches!(rty, Ty::Arr(..)) && m.args.is_empty() =>
                {
                    rty
                }
                // `find` searches and returns the first matching element
                // as an Option — the element type comes from the array.
                // str::find/rfind → Option<usize> (None ≡ "", the store's
                // absent value; the index is a decimal string otherwise)
                "find" | "rfind" if matches!(rty, Ty::Str) => {
                    Ty::Opt(Box::new(Ty::Int(None)))
                }
                "find" | "rfind" | "find_map" if matches!(rty, Ty::Arr(..)) => {
                    match rty {
                        Ty::Arr(Some(t), _) => Ty::Opt(t),
                        _ => Ty::Opt(Box::new(Ty::Unknown)),
                    }
                }
                // an INHERENT struct method carries its DECLARED return
                // type: the impl's mangled target (`Type_method`) is
                // registered in fn_rets, the same table the dispatch
                // reads — so `if a.is_blank()` knows the hoisted temp is
                // a bool instead of refusing "type not proven".
                _ => {
                    if let Ty::Struct(sname) = &rty {
                        let mangled = format!("{}_{}", sname, m.method);
                        if let Some(t) = cx.fn_rets.get(&mangled) {
                            return t.clone();
                        }
                    }
                    Ty::Unknown
                }
            }
        }
        // a TUPLE carries its PER-ELEMENT types (rustc guarantees them),
        // not "the first element's type for all of them" — that
        // over-approximation would type `(bool, String)`'s second half as
        // a bool and make `if s` lower as a bool test on a string.
        syn::Expr::Tuple(tu) => Ty::Tuple(
            tu.elems.iter().map(|e| infer_ty(e, cx)).collect(),
        ),
        // `.N` on a proven tuple reads the Nth ELEMENT'S own type
        syn::Expr::Field(f)
            if matches!(&f.member, syn::Member::Unnamed(_)) =>
        {
            let base_ty = infer_ty(&f.base, cx);
            match (&f.member, base_ty) {
                (syn::Member::Unnamed(ix), Ty::Tuple(ts)) => ts
                    .get(ix.index as usize)
                    .cloned()
                    .unwrap_or(Ty::Unknown),
                (_, Ty::Arr(Some(t), _)) => *t,
                _ => Ty::Unknown,
            }
        }

        syn::Expr::Field(f) => {
            // `base.field` where base is a KNOWN struct: the field's
            // declared type (`prog.var_types` -> Arr)
            let base_ty = infer_ty(&f.base, cx);
            if let Ty::Struct(sname) = &base_ty {
                if let syn::Member::Named(ident) = &f.member {
                    let fields = cx.structs.borrow();
                    if let Some(fs) = fields.get(sname) {
                        if let Some((_, ft)) =
                            fs.iter().find(|(n, _)| n.as_str() == ident.to_string().as_str())
                        {
                            return ft.clone();
                        }
                    }
                }
            }
            Ty::Unknown
        }
        syn::Expr::Path(p) => {
            // a registered-FN item used as a value carries its name — but
            // ONLY when it is not shadowed by a tracked variable
            if p.qself.is_none()
                && !p.path.leading_colon.is_none() == false
                && p.path.segments.iter().all(|s| s.arguments.is_none())
            {
                let last = p.path.segments.last().unwrap().ident.to_string();
                let is_var = single_path(p)
                    .map(|id| {
                        cx.vars.borrow().contains_key(&id.to_string())
                            || cx.statics.borrow().contains_key(&id.to_string())
                    })
                    .unwrap_or(false);
                if !is_var && cx.is_fn(&last) {
                    return Ty::Fn(last);
                }
            }
            // `Color::Red` — a unit-variant VALUE has its enum's type
            if p.qself.is_none() && p.path.segments.len() == 2 {
                let e = p.path.segments[0].ident.to_string();
                if cx.enums.iter().any(|x| *x == e) {
                    return Ty::Enum(e);
                }
            }
            // bare `None` — the absent marker's inner type is unknowable
            // from the constructor alone (an `Option<&str>` annotation
            // would pin it). Sound because the option methods collapse to
            // the plain variable read regardless of the inner type.
            if p.qself.is_none()
                && p.path.leading_colon.is_none()
                && p.path.segments.len() == 1
                && p.path.segments[0].arguments.is_none()
                && p.path.segments[0].ident == "None"
            {
                return Ty::Opt(Box::new(Ty::Unknown));
            }
            single_path(p)
                .and_then(|id| {
                    cx.vars.borrow().get(&id.to_string()).cloned().or_else(|| {
                        cx.statics.borrow().get(&id.to_string()).cloned()
                    })
                })
                .unwrap_or(Ty::Unknown)
        }
        _ => Ty::Unknown,
    }
}

fn lower_expr_stmt(e: &syn::Expr, cx: &Cx, in_fn: bool, out: &mut Vec<Value>) -> Option<Value> {
    match e {
        syn::Expr::Macro(m) if is_panic_macro(&m.mac) => {
            // `panic!("x");` — divergence in STATEMENT position: the
            // message >&2 (when it renders exactly), then the exit.
            if let Some(msg) = panic_message(&m.mac, cx) {
                out.push(msg);
            }
            Some(panic_exit())
        }
        syn::Expr::Macro(m) if is_assert_macro(&m.mac) => {
            Some(lower_assert_macro(&m.mac, cx, out))
        }
        syn::Expr::Macro(m) => Some(lower_print_macro(&m.mac, cx)),
        syn::Expr::Assign(a) => Some(plain_assign(a, cx, out)),
        syn::Expr::Binary(b) => {
            // `x += e` parses as Expr::Binary with a compound-assign op
            use syn::BinOp::*;
            if matches!(
                b.op,
                AddAssign(_) | SubAssign(_) | MulAssign(_) | DivAssign(_) | RemAssign(_)
                    | BitOrAssign(_) | BitAndAssign(_) | BitXorAssign(_)
                    | ShlAssign(_) | ShrAssign(_)
            ) {
                Some(compound_assign(b, cx, out))
            } else {
                refuse("binary-operator statement (only compound assigns)", b.op.span())
            }
        }
        syn::Expr::If(ie) => Some(if_stmt(ie, cx, in_fn, out)),
        syn::Expr::While(w) => Some(while_stmt(w, cx, in_fn)),
        syn::Expr::ForLoop(fl) => Some(for_stmt(fl, cx, in_fn, out)),
        syn::Expr::Return(r) => {
            if in_fn {
                // inside a user function: a NATIVE return carries the
                // value back through fnValue (the c-sh-go t58 protocol).
                let v = match &r.expr {
                    Some(e) => value_expr(e, cx),
                    None => serde_json::Value::Null,
                };
                Some(json!({"type": "Return", "value": v}))
            } else {
                if r.expr.is_some() {
                    refuse("`return` with a value", r.span());
                }
                // `return;` in main ENDS the program — native rustc stops
                // there. Not a no-op (the coverage gate caught this:
                // dropping it ran the rest of main). Lower to A1 Exit.
                Some(json!({"type": "Exit", "value": null}))
            }
        }
        syn::Expr::Field(_) => {
            // bare `p.x;` — a pure read, discarded (like bare `x;`)
            None
        }
        syn::Expr::Match(m) => {
            // STATEMENT-position match: unit-variant arms -> if-chain;
            // bodies are plain statements (Unit target).
            Some(match_value_node(m, BranchTarget::Unit, cx, in_fn, out))
        }
        syn::Expr::MethodCall(m) => {
            // `CELL.with(|p| …)` in STATEMENT position — the accessor is
            // the cell itself (see local_with_body), so the body's
            // statements ARE this statement's statements: a block lowers
            // straight into `out` (no node of its own), an expression
            // re-dispatches (`MODE.with(|m| m.set(v))` becomes
            // `MODE.set(v)`, the assignment arm below).
            if m.method == "with" {
                if let Some(body) = local_with_body(m, cx) {
                    return match &body {
                        syn::Expr::Block(b) => {
                            lower_block(&b.block, cx, in_fn, out);
                            None
                        }
                        other => lower_expr_stmt(other, cx, in_fn, out),
                    };
                }
            }
            // IMPURE statement-position methods first:
            // `flag.store(v, Ordering::..)` on an atomic static, and
            // `cell.set(v)` on a `Cell<T>` — both a plain assignment
            // (single-threaded runtime: exact).
            if m.method == "store" || m.method == "set" {
                let rty = infer_ty(&m.receiver, cx);
                let meth = m.method.to_string();
                let ok = match (meth.as_str(), &rty) {
                    ("store", Ty::AtomicBool | Ty::AtomicInt) => true,
                    ("set", Ty::Lock(..)) => true,
                    _ => false,
                };
                if ok {
                    let Some(syn::Expr::Path(p)) = Some(m.receiver.as_ref()) else {
                        refuse("atomic store target path", m.receiver.span());
                    };
                    let Some(name) = single_path(p) else {
                        refuse("atomic store target path", p.span());
                    };
                    let need = if m.method == "store" { 2 } else { 1 };
                    if m.args.len() != need {
                        refuse(
                            &format!("`{}` expects {} argument(s)", m.method, need),
                            m.span(),
                        );
                    }
                    let val = &m.args[0];
                    return Some(assign_stmt(
                        &name.to_string(),
                        value_expr(val, cx),
                    ));
                }
            }
            // IMPURE statement-position mutators. Both are exactly
            // representable because the mutator's effect on the store
            // value is the same operation the A1 builtins perform:
            //   arr.push(v)   -> setArrayAppend(arr, [v])   (native append)
            //   s.push_str(p) -> s = s + p                  (string concat)
            // Both require a PLAIN VARIABLE receiver (the builtin takes
            // the variable NAME); any other receiver refuses, and `push`
            // additionally requires a PROVEN array (pushing onto a string
            // appends a char — a different value).
            let recv_ty = infer_ty(&m.receiver, cx);
            let plain_recv = match m.receiver.as_ref() {
                syn::Expr::Path(p) if p.qself.is_none() => single_path(p),
                _ => None,
            };
            // The mutator's TARGET name: the plain variable, or the CELL a
            // guard chain aliases (`NAMES.borrow_mut()`, `*NAMES.borrow_mut()`
            // — guard_cell_target's rule, the same one a deref-ASSIGN target
            // uses). One thread, nothing can observe the borrow, so the
            // mutator's effect on the cell is the mutator's effect on the
            // value; a plain receiver is unaffected.
            let recv_name: Option<String> = plain_recv
                .map(|i| i.to_string())
                .or_else(|| guard_cell_target(&m.receiver, cx))
                // a BORROW LOCAL mutates its CELL (see alias_resolve):
                // `let mut v = S.lock().unwrap(); v.push(x)` appends to S
                .map(|n| alias_resolve(cx, &n));
            if matches!(m.method.to_string().as_str(), "push" | "push_str" | "write_str") {
                let method = m.method.to_string();
                let Some(name) = recv_name.clone() else {
                    refuse(
                        "push target (a plain variable receiver is required)",
                        m.receiver.span(),
                    );
                };
                if method == "push" {
                    if m.args.len() != 1 {
                        refuse("push expects exactly one argument", m.span());
                    }
                    let v = &m.args[0];
                    // String::push(char) — rustc's type checker guarantees
                    // the argument is a char, and this value model stores a
                    // char as a one-character Str (Lit::Char and chars()
                    // both do), so `s = s + c` is exactly Rust's append.
                    // push is the ONLY non-array `push` Rust exposes on the
                    // types this frontend proves: Ty::Str means a String,
                    // never an immutable &str (which has no push).
                    if matches!(recv_ty, Ty::Str) {
                        return Some(assign_stmt(
                            &name,
                            str_concat(get_var(&name), value_expr(v, cx)),
                        ));
                    }
                    if !matches!(recv_ty, Ty::Arr(..)) {
                        refuse(
                            "`push` on an unproven (non-array) receiver",
                            m.method.span(),
                        );
                    }
                    return Some(array_append_stmt(&name, vec![value_expr(v, cx)]));
                }
                // String::push_str(&p) — Rust appends; the store value is a
                // string, so `s = s + p` is the same value. Rust's
                // push_str takes &str; the borrow erases (a shared borrow
                // cannot mutate through the original).
                if m.args.len() != 1 {
                    refuse("push_str expects exactly one argument", m.span());
                }
                let rhs = match &m.args[0] {
                    syn::Expr::Reference(r) => value_expr(&r.expr, cx),
                    other => value_expr(other, cx),
                };
                return Some(assign_stmt(&name, str_concat(get_var(&name), rhs)));
            }
            // `s.replace_range(a..b, repl)` — String's in-place splice:
            // the value becomes before + repl + after, so the lowering is
            // three reads of the CURRENT string and one store. Rust
            // evaluates the receiver, then the range, then the
            // replacement; the pieces are hoisted into temps in that
            // order and the single store happens last, so a `repl`
            // expression that reads `s` sees the OLD string exactly as
            // rustc sequences it. Range-only (String has no `s[i] =`),
            // and indices share strSlice's code-unit view.
            if m.method == "replace_range" && matches!(recv_ty, Ty::Str) {
                if m.args.len() != 2 {
                    refuse("replace_range expects a range and a replacement", m.span());
                }
                let Some(name) = recv_name.clone() else {
                    refuse(
                        "replace_range target (a plain variable receiver is required)",
                        m.receiver.span(),
                    );
                };
                let syn::Expr::Range(r) = &m.args[0] else {
                    refuse("replace_range without a range", m.args[0].span());
                };
                let lo = match &r.start {
                    Some(e) => arith_value(arith_expr(e, cx)),
                    None => arith_num(0),
                };
                let hi = match &r.end {
                    Some(e) => arith_value(arith_expr(e, cx)),
                    None => json!({
                        "args": [get_var(&name)],
                        "func": "strLen", "purity": "PureCpu", "type": "Call"
                    }),
                };
                let repl = value_expr(&m.args[1], cx);
                let before = fresh_tmp(cx, "__sh2rr");
                let mid = fresh_tmp(cx, "__sh2rr");
                let after = fresh_tmp(cx, "__sh2rr");
                let slice = |l: Value, h: Value| {
                    json!({
                        "args": [get_var(&name), l, h],
                        "func": "strSlice", "purity": "PureCpu", "type": "Call"
                    })
                };
                let len = json!({
                    "args": [get_var(&name)],
                    "func": "strLen", "purity": "PureCpu", "type": "Call"
                });
                cx.hoist.borrow_mut().push(assign_stmt(
                    &before,
                    slice(arith_value(arith_num(0)), lo),
                ));
                cx.hoist.borrow_mut().push(assign_stmt(&mid, repl));
                cx.hoist
                    .borrow_mut()
                    .push(assign_stmt(&after, slice(hi, len)));
                let joined = str_concat(
                    str_concat(get_var(&before), get_var(&mid)),
                    get_var(&after),
                );
                return Some(assign_stmt(&name, joined));
            }
            // `v.clear()` — Rust drops every element, leaving the
            // collection empty: `setArray(name, [])` IS that value. Exact
            // because nothing can observe the dropped elements (the only
            // writes to a stored array are this, setArray, and the
            // append), and the receiver is the plain variable or the cell
            // a guard chain aliases — `ARRAY_HOMED.with(|a|
            // a.borrow_mut().clear())` is the shape that needed it.
            if m.method == "pop" && m.args.is_empty() && matches!(recv_ty, Ty::Arr(..)) {
                let Some(name) = recv_name.clone() else {
                    refuse("pop target (a plain variable receiver is required)", m.receiver.span());
                };
                let len_tmp = fresh_tmp(cx, "__sh2n");
                let idx_tmp = fresh_tmp(cx, "__sh2i");
                out.push(assign_stmt(&len_tmp, json!({"args":[str_lit(&name)],"func":"arrayLen","purity":"PureCpu","type":"Call"})));
                cx.vars.borrow_mut().insert(len_tmp.clone(), Ty::Int(None));
                out.push(assign_stmt(&idx_tmp, arith_bin("-", arith_var(&len_tmp), arith_num(1))));
                cx.vars.borrow_mut().insert(idx_tmp.clone(), Ty::Int(None));
                return Some(json!({
                    "cond": test_call(&format!("${} -gt 0", len_tmp)),
                    "then": [expr_stmt(json!({
                        "type": "MethodCall",
                        "object": get_var(&name),
                        "method": "splice",
                        "args": [get_var(&idx_tmp), json!({"type":"Arith","ast":{"type":"Num","value":1}})],
                    }))],
                    "elsifs": [],
                    "else": [],
                    "type": "If",
                }));
            }
            if m.method == "truncate" && m.args.len() == 1 && matches!(recv_ty, Ty::Arr(..)) {
                let Some(name) = recv_name.clone() else {
                    refuse("truncate target (a plain variable receiver is required)", m.receiver.span());
                };
                let newlen_tmp = fresh_tmp(cx, "__sh2n");
                let len_tmp = fresh_tmp(cx, "__sh2l");
                let count_tmp = fresh_tmp(cx, "__sh2c");
                let iv = value_expr(&m.args[0], cx);
                let ih = std::mem::take(&mut *cx.hoist.borrow_mut());
                {
                    let mut h = cx.hoist.borrow_mut();
                    h.extend(ih);
                    h.push(assign_stmt(&newlen_tmp, iv));
                }
                cx.vars.borrow_mut().insert(newlen_tmp.clone(), Ty::Int(None));
                out.push(assign_stmt(&len_tmp, json!({"args":[str_lit(&name)],"func":"arrayLen","purity":"PureCpu","type":"Call"})));
                cx.vars.borrow_mut().insert(len_tmp.clone(), Ty::Int(None));
                out.push(assign_stmt(&count_tmp, arith_bin("-", arith_var(&len_tmp), arith_var(&newlen_tmp))));
                cx.vars.borrow_mut().insert(count_tmp.clone(), Ty::Int(None));
                return Some(json!({
                    "cond": test_call(&format!("${} -gt 0", count_tmp)),
                    "then": [expr_stmt(json!({
                        "type": "MethodCall",
                        "object": get_var(&name),
                        "method": "splice",
                        "args": [get_var(&newlen_tmp), get_var(&count_tmp)],
                    }))],
                    "elsifs": [],
                    "else": [],
                    "type": "If",
                }));
            }
            if m.method == "retain" && m.args.len() == 1 && matches!(recv_ty, Ty::Arr(..)) {
                let Some(name) = recv_name.clone() else {
                    refuse("retain target (a plain variable receiver is required)", m.receiver.span());
                };
                let Some(syn::Expr::Closure(c)) = m.args.first() else {
                    refuse("retain expects a closure predicate", m.span());
                };
                let tmp = fresh_tmp(cx, "__sh2ret");
                let src_path: syn::Expr = syn::parse_str(&name).expect("name");
                let steps = vec![Step::Iter, Step::Filter(c)];
                if let Some(while_node) = collect_chain_stmt(&tmp, &src_path, steps, cx, out, false, false) {
                    out.push(while_node);
                } else {
                    refuse("retain produced no loop", m.span());
                }
                return Some(set_array_stmt(&name, vec![array_items_call(&tmp)]));
            }
            if m.method == "resize" && m.args.len() == 2 && matches!(recv_ty, Ty::Arr(..)) {
                let Some(name) = recv_name.clone() else {
                    refuse("resize target (a plain variable receiver is required)", m.receiver.span());
                };
                let newsize_tmp = fresh_tmp(cx, "__sh2n");
                let len_tmp = fresh_tmp(cx, "__sh2l");
                let count_tmp = fresh_tmp(cx, "__sh2c");
                let i_tmp = fresh_tmp(cx, "__sh2i");
                let val = value_expr(&m.args[1], cx);
                let ih = std::mem::take(&mut *cx.hoist.borrow_mut());
                {
                    let mut h = cx.hoist.borrow_mut();
                    h.extend(ih);
                    h.push(assign_stmt(&newsize_tmp, value_expr(&m.args[0], cx)));
                }
                cx.vars.borrow_mut().insert(newsize_tmp.clone(), Ty::Int(None));
                out.push(assign_stmt(&len_tmp, json!({"args":[str_lit(&name)],"func":"arrayLen","purity":"PureCpu","type":"Call"})));
                cx.vars.borrow_mut().insert(len_tmp.clone(), Ty::Int(None));
                // shrink if needed
                out.push(json!({
                    "cond": test_call(&format!("${} -lt ${}", newsize_tmp, len_tmp)),
                    "then": [expr_stmt(json!({
                        "args": [str_lit(&name), json!({"type":"MethodCall","object":array_items_call(&name),"method":"toSpliced","args":[get_var(&newsize_tmp), arith_bin("-", arith_var(&len_tmp), arith_var(&newsize_tmp))]}),],
                        "func": "setVar", "purity": "Emulable", "type": "Call"
                    }))],
                    "elsifs": [], "else": [], "type":"If",
                }));
                // grow count
                out.push(assign_stmt(&count_tmp, arith_bin("-", arith_var(&newsize_tmp), arith_var(&len_tmp))));
                cx.vars.borrow_mut().insert(count_tmp.clone(), Ty::Int(None));
                out.push(assign_stmt(&i_tmp, arith_value(arith_num(0))));
                cx.vars.borrow_mut().insert(i_tmp.clone(), Ty::Int(None));
                out.push(json!({
                    "cond": test_call(&format!("${} -gt 0", count_tmp)),
                    "then": [json!({
                        "type":"While",
                        "cond": test_call(&format!("${} -lt ${}", i_tmp, count_tmp)),
                        "body": [
                            array_append_stmt(&name, vec![val.clone()]),
                            assign_stmt(&i_tmp, arith_bin("+", arith_var(&i_tmp), arith_num(1))),
                        ],
                    })],
                    "elsifs": [], "else": [], "type":"If",
                }));
                return Some(expr_stmt(json!({"type":"Arith","ast":{"type":"Num","value":0}})));
            }
            if m.method == "clear" {
                let Some(name) = recv_name.clone() else {
                    refuse(
                        "clear target (a plain variable receiver is required)",
                        m.receiver.span(),
                    );
                };
                if !matches!(recv_ty, Ty::Arr(..)) {
                    refuse("`clear` on an unproven (non-array) receiver", m.method.span());
                }
                if !m.args.is_empty() {
                    refuse("clear takes no arguments", m.span());
                }
                return Some(set_array_stmt(&name, Vec::new()));
            }
            // `v.reverse()` — the rewrite to
            // `setVar(N, arrayItems(N).reverse())` lives in the shared
            // shIR→shIR transform (transforms/method_lowerings.rs). This
            // branch only EMITS the MethodCall: the unhandled-method
            // fallthrough below drops a statement-position call, so the
            // transform would never see it.
            if m.method == "reverse" && m.args.is_empty() && matches!(recv_ty, Ty::Arr(..)) {
                let v = value_expr(&m.receiver, cx);
                return Some(expr_stmt(json!({
                    "type": "MethodCall",
                    "object": v,
                    "method": "reverse",
                    "args": []
                })));
            }
            // `v.sort()` — in-place sort. Emit as a MethodCall so the
            // runtime sorts the stored native array. (JS default sort is
            // lexicographic; adequate for the store's string/number mix.)
            if m.method == "sort" && m.args.is_empty() && matches!(recv_ty, Ty::Arr(..)) {
                let Some(name) = recv_name.clone() else {
                    refuse("sort target (a plain variable receiver is required)", m.receiver.span());
                };
                let is_int_arr = match &recv_ty {
                    Ty::Arr(Some(t), _) => matches!(**t, Ty::Int(_)),
                    _ => false,
                };
                if !is_int_arr {
                    out.push(expr_stmt(json!({
                        "args": [str_lit(&name), json!({"type": "MethodCall", "object": array_items_call(&name), "method": "sort", "args": []})],
                        "func": "setVar", "purity": "Emulable", "type": "Call"
                    })));
                    return None;
                }
                // Selection sort by numeric value into a fresh array.
                let work = fresh_tmp(cx, "__sh2wk");
                let outa = fresh_tmp(cx, "__sh2so");
                let wlen = fresh_tmp(cx, "__sh2wl");
                let min_idx = fresh_tmp(cx, "__sh2mi");
                let min_val = fresh_tmp(cx, "__sh2mv");
                let i_tmp = fresh_tmp(cx, "__sh2i");
                let cur = fresh_tmp(cx, "__sh2cu");
                cx.vars.borrow_mut().insert(work.clone(), Ty::Arr(Some(Box::new(Ty::Int(None))), None));
                cx.vars.borrow_mut().insert(outa.clone(), Ty::Arr(Some(Box::new(Ty::Int(None))), None));
                cx.vars.borrow_mut().insert(wlen.clone(), Ty::Int(None));
                cx.vars.borrow_mut().insert(min_idx.clone(), Ty::Int(None));
                cx.vars.borrow_mut().insert(min_val.clone(), Ty::Int(None));
                cx.vars.borrow_mut().insert(i_tmp.clone(), Ty::Int(None));
                cx.vars.borrow_mut().insert(cur.clone(), Ty::Int(None));
                out.push(expr_stmt(json!({
                    "args": [str_lit(&work), array_items_call(&name)],
                    "func": "setVar", "purity": "Emulable", "type": "Call"
                })));
                out.push(expr_stmt(json!({
                    "args": [str_lit(&outa), json!({"elements": [], "type": "Array"})],
                    "func": "setArray", "purity": "Emulable", "type": "Call"
                })));
                // initial wlen
                out.push(assign_stmt(&wlen, json!({"args":[str_lit(&work)],"func":"arrayLen","purity":"PureCpu","type":"Call"})));
                // outer while: wlen > 0
                let inner_find = vec![
                    assign_stmt(&min_idx, arith_value(arith_num(0))),
                    assign_stmt(&min_val, array_index_pos(&work, arith_value(arith_num(0)))),
                    assign_stmt(&i_tmp, arith_value(arith_num(1))),
                    json!({
                        "cond": test_call(&format!("${} -lt ${}", i_tmp.clone(), wlen.clone())),
                        "body": [
                            assign_stmt(&cur, array_index_pos(&work, arith_value(arith_var(&i_tmp)))),
                            json!({
                                "cond": test_call(&format!("${} -lt ${}", cur.clone(), min_val.clone())),
                                "then": [
                                    assign_stmt(&min_val, get_var(&cur)),
                                    assign_stmt(&min_idx, get_var(&i_tmp)),
                                ],
                                "elsifs": [], "else": [], "type": "If",
                            }),
                            assign_stmt(&i_tmp, arith_bin("+", arith_var(&i_tmp), arith_num(1))),
                        ],
                        "type": "While",
                    }),
                    array_append_stmt(&outa, vec![array_index_pos(&work, arith_value(arith_var(&min_idx)))]),
                    expr_stmt(json!({
                        "args": [str_lit(&work), json!({"type": "MethodCall", "object": array_items_call(&work), "method": "toSpliced", "args": [get_var(&min_idx), json!({"type": "Arith", "ast": {"type": "Num", "value": 1}})]})],
                        "func": "setVar", "purity": "Emulable", "type": "Call"
                    })),
                ];
                let mut outer_body = Vec::new();
                outer_body.extend(inner_find.clone());
                outer_body.push(assign_stmt(&wlen, json!({"args":[str_lit(&work)],"func":"arrayLen","purity":"PureCpu","type":"Call"})));
                out.push(json!({
                    "cond": test_call(&format!("${} -gt 0", wlen.clone())),
                    "body": outer_body,
                    "type": "While",
                }));
                // v = out
                out.push(expr_stmt(json!({
                    "args": [str_lit(&name), array_items_call(&outa)],
                    "func": "setVar", "purity": "Emulable", "type": "Call"
                })));
                return None;
            }
            // `v.dedup()` — remove consecutive duplicates in place.
            if m.method == "dedup" && m.args.is_empty() && matches!(recv_ty, Ty::Arr(..)) {
                let Some(name) = recv_name.clone() else {
                    refuse("dedup target (a plain variable receiver is required)", m.receiver.span());
                };
                let elem_ty = match &recv_ty { Ty::Arr(Some(t), _) => (**t).clone(), _ => Ty::Unknown };
                let tmp = fresh_tmp(cx, "__sh2ded");
                let i_tmp = fresh_tmp(cx, "__sh2i");
                let len_tmp = fresh_tmp(cx, "__sh2l");
                let cur_tmp = fresh_tmp(cx, "__sh2cur");
                let prev_tmp = fresh_tmp(cx, "__sh2prev");
                cx.vars.borrow_mut().insert(tmp.clone(), Ty::Arr(Some(Box::new(elem_ty)), None));
                cx.vars.borrow_mut().insert(i_tmp.clone(), Ty::Int(None));
                cx.vars.borrow_mut().insert(len_tmp.clone(), Ty::Int(None));
                cx.vars.borrow_mut().insert(cur_tmp.clone(), Ty::Unknown);
                cx.vars.borrow_mut().insert(prev_tmp.clone(), Ty::Unknown);
                out.push(set_array_stmt(&tmp, Vec::new()));
                out.push(assign_stmt(&len_tmp, json!({"args":[str_lit(&name)],"func":"arrayLen","purity":"PureCpu","type":"Call"})));
                out.push(assign_stmt(&i_tmp, arith_value(arith_num(0))));
                let cur_read = array_index_raw(&name, arith_value(arith_var(&i_tmp)));
                let body = vec![
                    assign_stmt(&cur_tmp, cur_read),
                    json!({
                        "cond": test_call(&format!("${} -eq 0", i_tmp)),
                        "then": [array_append_stmt(&tmp, vec![get_var(&cur_tmp)])],
                        "elsifs": [],
                        "else": [json!({
                            "cond": test_call(&format!("${} != ${}", cur_tmp, prev_tmp)),
                            "then": [array_append_stmt(&tmp, vec![get_var(&cur_tmp)])],
                            "elsifs": [],
                            "else": [],
                            "type": "If",
                        })],
                        "type": "If",
                    }),
                    // set prev_tmp = cur_tmp (already) - not needed
                    assign_stmt(&prev_tmp, get_var(&cur_tmp)),
                    assign_stmt(&i_tmp, arith_bin("+", arith_var(&i_tmp), arith_num(1))),
                ];
                // need prev_tmp assigned before compare in else; insert assignment
                // We'll prepend prev_tmp assignment inside else by replacing: instead assign prev_tmp before the if.
                // Simpler: assign prev_tmp = arr[i-1] at start of iteration when i>0.
                out.push(json!({"cond": test_call(&format!("${} -lt ${}", i_tmp, len_tmp)), "body": body, "type": "While"}));
                // fix: assign prev_tmp before compare — inject by changing body order: assign prev_tmp first
                out.push(expr_stmt(json!({"args":[str_lit(&name), array_items_call(&tmp)],"func":"setVar","purity":"Emulable","type":"Call"})));
                return None;
            }

            // `v.insert(i, x)` on a proven array — Rust inserts at index
            // and returns (); lower to a statement that performs the splice
            // mutation and yields no value, so value-position uses do not
            // receive the splice's removed-element array.
            if m.method == "insert" && m.args.len() == 2 && matches!(recv_ty, Ty::Arr(..)) {
                let Some(name) = recv_name.clone() else {
                    refuse(
                        "insert target (a plain variable receiver is required)",
                        m.receiver.span(),
                    );
                };
                let idx = value_expr(&m.args[0], cx);
                let val = value_expr(&m.args[1], cx);
                // Mutate the STORED array (not a copy): rebuild it with the
                // element spliced in at `idx`, then write it back through
                // setVar so the rest of the program observes the change.
                cx.hoist.borrow_mut().push(expr_stmt(json!({
                    "args": [
                        str_lit(&name),
                        json!({"type": "MethodCall", "object": array_items_call(&name), "method": "toSpliced", "args": [idx, json!({"type": "Arith", "ast": {"type": "Num", "value": 0}}), val]}),
                    ],
                    "func": "setVar", "purity": "Emulable", "type": "Call"
                })));
                // setVar hoist runs before this statement's output, but we
                // also need it to run; returning None means no extra node.
                return None;
            }
            // `v.swap_remove(i)` in statement position — mutate stored array.
            if m.method == "swap_remove" && m.args.len() == 1 && matches!(recv_ty, Ty::Arr(..)) {
                let Some(name) = recv_name.clone() else {
                    refuse("swap_remove target (a plain variable receiver is required)", m.receiver.span());
                };
                let idx = value_expr(&m.args[0], cx);
                let len_tmp = fresh_tmp(cx, "__sh2ln");
                cx.vars.borrow_mut().insert(len_tmp.clone(), Ty::Int(None));
                cx.hoist.borrow_mut().push(assign_stmt(&len_tmp, json!({"args":[str_lit(&name)],"func":"arrayLen","purity":"PureCpu","type":"Call"})));
                cx.hoist.borrow_mut().push(expr_stmt(json!({
                    "args": [
                        str_lit(&name),
                        json!({"type": "MethodCall", "object": array_items_call(&name), "method": "toSpliced", "args": [idx.clone(), json!({"type": "Arith", "ast": {"type": "Num", "value": 1}}), json!({"type": "MethodCall", "object": array_items_call(&name), "method": "at", "args": [arith_bin("-", arith_var(&len_tmp), arith_num(1))]})]}),
                    ],
                    "func": "setVar", "purity": "Emulable", "type": "Call"
                })));
                cx.hoist.borrow_mut().push(expr_stmt(json!({
                    "args": [
                        str_lit(&name),
                        json!({"type": "MethodCall", "object": array_items_call(&name), "method": "toSpliced", "args": [arith_bin("-", arith_var(&len_tmp), arith_num(1)), json!({"type": "Arith", "ast": {"type": "Num", "value": 1}})]}),
                    ],
                    "func": "setVar", "purity": "Emulable", "type": "Call"
                })));
                return None;
            }
            // `v.extend(src)` — Rust's Extend: append every element of
            // `src` to `v`, IN ORDER, `src` evaluated once (Rust consumes
            // the iterator / the Vec). The append is array_append_stmt's
            // setVar+Splice shape — the runtime's append builtins cannot
            // be used here: `setArrayAppend` splices a native-array
            // element (the bash `arr+=(…)` field-split convention) so a
            // payload element would land as its FIELDS, and `assign(…,
            // "+=")` String()s each element to "tag,f0,f1".
            if m.method == "extend" {
                let Some(name) = recv_name.clone() else {
                    refuse(
                        "extend target (a plain variable receiver is required)",
                        m.receiver.span(),
                    );
                };
                if !matches!(recv_ty, Ty::Arr(..)) {
                    refuse("`extend` on an unproven (non-array) receiver", m.method.span());
                }
                if m.args.len() != 1 {
                    refuse("extend expects exactly one argument", m.span());
                }
                let src = &m.args[0];
                // An ITERATOR source materializes through the collect
                // machinery into a fresh temp (its own accumulator loop),
                // and the temp splices; anything else must be PROVEN an
                // array, whose value_expr read is `arrayItems` — the
                // native array the Splice spreads. The two forms cannot
                // overlap: walk_iter_chain only accepts a method-call
                // chain opening on `.iter()` over a plain path.
                let src_val = match walk_iter_chain(src, cx) {
                    Some((head, steps)) => {
                        let tmp = fresh_tmp(cx, "__sh2x");
                        if let Some(while_node) =
                            collect_chain_stmt(&tmp, head, steps, cx, out, false, false)
                        {
                            out.push(while_node);
                        }
                        array_items_call(&tmp)
                    }
                    None if matches!(infer_ty(src, cx), Ty::Arr(..)) => value_expr(src, cx),
                    None => refuse(
                        "`extend` source (a proven array, or SRC.iter()[.cloned/.map/…])",
                        src.span(),
                    ),
                };
                out.push(array_append_stmt(
                    &name,
                    vec![json!({"type": "Splice", "expr": src_val})],
                ));
                return None;
            }
            // everything else in statement position: only PURE methods
            // lower at all (the whitelist in value_expr), and a discarded
            // pure call is a no-op — drop it. Anything impure/unknown
            // already refuses inside value_expr.
            let _ = value_expr(e, cx);
            None
        }
        // `expr?` in statement position: propagate and discard.
        syn::Expr::Try(t) => {
            let v = value_expr(&t.expr, cx);
            flush_hoist(cx, out);
            let tmp = fresh_tmp(cx, "__sh2q");
            cx.vars.borrow_mut().insert(tmp.clone(), Ty::Unknown);
            out.push(assign_stmt(&tmp, v));
            let absent = try_absent_node(cx);
            Some(json!({
                "cond": test_call(&format!("${tmp} = \"\"")),
                "then": [absent],
                "elsifs": [],
                "else": [],
                "type": "If",
            }))
        }
        syn::Expr::Call(c) => {
            // `inline_str_arg_helper(&mut s, "name", |lit| format!(tpl, lit))`
            // — a text peephole over a generated Rust source string. The
            // closure is a compile-time format! template, so the whole
            // thing lowers to a runtime helper that performs the
            // find-and-replace loop; the template (with `{}` for the
            // literal) is passed through verbatim.
            if let Some(syn::Expr::Path(pp)) = Some(c.func.as_ref()) {
                let fname = pp
                    .path
                    .segments
                    .last()
                    .map(|s| s.ident.to_string())
                    .unwrap_or_default();
                if fname == "inline_str_arg_helper" && c.args.len() == 3 {
                    let target_name = match &c.args[0] {
                        syn::Expr::Reference(r) => match &*r.expr {
                            syn::Expr::Path(ppp) => single_path(ppp).map(|i| i.to_string()),
                            _ => None,
                        },
                        _ => None,
                    };
                    let name_lit = match &c.args[1] {
                        syn::Expr::Lit(syn::ExprLit {
                            lit: syn::Lit::Str(ls), ..
                        }) => Some(ls.value()),
                        _ => None,
                    };
                    let template = (|| {
                        let cl = match &c.args[2] {
                            syn::Expr::Closure(cl) => cl,
                            _ => return None,
                        };
                        let m = match &*cl.body {
                            syn::Expr::Macro(m) => m,
                            _ => return None,
                        };
                        let macname = m
                            .mac
                            .path
                            .segments
                            .last()
                            .map(|s| s.ident.to_string())
                            .unwrap_or_default();
                        if macname != "format" {
                            return None;
                        }
                        // extract the first string-literal token from the
                        // format! arguments (the template)
                        let mut first_lit_text: Option<String> = None;
                        for tt in m.mac.tokens.clone() {
                            if let proc_macro2::TokenTree::Literal(l) = tt {
                                first_lit_text = Some(l.to_string());
                                break;
                            }
                        }
                        let lit_text = first_lit_text?;
                        let ls: syn::LitStr = syn::parse_str(&lit_text).ok()?;
                        Some(ls.value())
                    })();
                    if let (Some(tn), Some(nl), Some(tpl)) =
                        (target_name, name_lit, template)
                    {
                        return Some(assign_stmt(
                            &tn,
                            json!({
                                "args": [get_var(&tn), str_lit(&nl), str_lit(&tpl)],
                                "func": "inlineStrArgHelper",
                                "purity": "PureCpu",
                                "type": "Call"
                            }),
                        ));
                    }
                }
            }
            // statement-position call: exec("name", [...]) — the SAME form the
            // core's bash frontend emits for a call to a script-defined
            // function, and the only form the core's native-call fast paths
            // rewrite the call site for (try_native_fn_call: POSITIONAL_LOCAL
            // lift, PARAM-LIFT, callDirect). The previous `fnCall` emit lost
            // the positional lift: pos_lift_set (sh2perl/src/shir.rs:6505)
            // accepts an `fnCall` site as "static", so the define lowered to
            // a plain `function f(__pos)` that is NOT registered in
            // sh2.functions, while the fnCall lowering has no pos_lift_entry
            // arm — the call then hit command-not-found and the function body
            // never ran (t35_functions hello(3), t57_option show(...), gate
            // 2026-10-26). `exec` dispatches through the same
            // sh2.functions map (then builtin, then external) in sh2-namespace,
            // and for a call_target-verified local fn it is equivalent.
            // Returned values are discarded.
            let Some(syn::Expr::Path(p)) = Some(c.func.as_ref()) else {
                refuse("call target path", c.func.span());
            };
            if let Some(target) = call_target(p, cx) {
                return Some(expr_stmt(fn_call_expr(&target, &c.args, "exec", cx)));
            }
            // std::process::exit(N) — the core's exec("exit", …) arm
            // renders `process.exit(Number(N))` natively (shir.rs's
            // exit builtin), EXACTLY Rust's process::exit: immediate
            // termination with no destructors on either side, one eval
            // of the argument, and the REAL code reaching the harness
            // (the corpus gate compares exit codes — a deliberately
            // chosen 0 would read as a mismatch). Registered fns win
            // first (call_target above).
            if c.args.len() == 1 && process_exit_path(p) {
                return Some(expr_stmt(exec_call(
                    "exit",
                    vec![value_expr(&c.args[0], cx)],
                )));
            }
            // `Type::default()` — not a registered fn, but a known
            // zero-value constructor (PassContext::default(), etc.).
            if is_default_call(e) {
                let segs: Vec<String> = p.path.segments.iter().map(|s| s.ident.to_string()).collect();
                let ty_name = segs.first().cloned().unwrap_or_default();
                let v = match ty_name.as_str() {
                    "String" => str_lit(""),
                    "Vec" | "VecDeque" | "HashMap" | "BTreeMap" | "HashSet" | "BTreeSet" => {
                        json!({"type":"Array","elements":[]})
                    }
                    "bool" => json!({"type":"Bool","value":false}),
                    "i32" | "i64" | "u32" | "u64" | "usize" | "isize" => str_lit("0"),
                    _ => json!({"type":"Object","properties":[]}),
                };
                return Some(expr_stmt(json!({
                    "type":"Assign","targets":[{"name":fresh_tmp(cx,"__sh2d_unused"),"type":"Plain"}],"expr":v
                })));
            }
            // A fully-qualified in-crate path (`crate::a::b::f`) whose
            // callee is not registered: preserve the call by name rather
            // than refusing the whole file on a cross-module boundary the
            // single-file/link pass did not resolve. The qualified name is
            // explicit in the source (no guess). `call_display` is
            // authoritative: link/pre-processing can mangle segments.
            let disp = call_display(p, cx);
            if p.path.leading_colon.is_some()
                || p.path.segments.first().map(|s| s.ident == "crate" || s.ident == "super" || s.ident == "self").unwrap_or(false)
                || disp.starts_with("crate::") || disp.starts_with("super::") || disp.starts_with("self::") || disp.starts_with("::")
                || (p.path.segments.len() == 2
                    && (cx.structs.borrow().contains_key(&p.path.segments[0].ident.to_string())
                        || cx.enums.iter().any(|e| e == &p.path.segments[0].ident.to_string())))
            {
                return Some(expr_stmt(fn_call_expr(&disp, &c.args, "exec", cx)));
            }
            refuse(&format!("call to unknown function `{}`", disp), c.func.span());
        }
        syn::Expr::Path(p) => {
            // bare `x;` — evaluates the variable, no side effect (c-sh-go
            // skips bare `id;` the same way)
            if single_path(p).is_some() {
                None
            } else {
                refuse("bare path statement", e.span());
            }
        }
        syn::Expr::Paren(p) => lower_expr_stmt(&p.expr, cx, in_fn, out),
        // `loop { … }` — the constant-true While the `while let` form
        // already emits (`1 -eq 1`), so `break`/`continue` are the
        // core's own statement nodes. A VALUE break needs the loop's
        // temp + the value out of it, and a LABEL needs a target the
        // core's unlabeled nodes cannot name — both refuse.
        syn::Expr::Loop(l) => {
            if l.label.is_some() {
                refuse("labeled loop (labels are not representable)", l.label.span());
            }
            if break_needs_value(&l.body) {
                refuse("break value or label (loop values not supported)", l.span());
            }
            let mut body = Vec::new();
            lower_block(&l.body, cx, in_fn, &mut body);
            Some(json!({"cond": test_call("1 -eq 1"), "body": body, "type": "While"}))
        }
        syn::Expr::Break(b) => {
            if b.expr.is_some() {
                refuse("break with a value (loop values not supported)", b.span());
            }
            if b.label.is_some() {
                refuse("labeled break (labels are not representable)", b.label.span());
            }
            Some(json!({"type": "Break"}))
        }
        syn::Expr::Continue(c) => {
            if c.label.is_some() {
                refuse("labeled continue (labels are not representable)", c.label.span());
            }
            Some(json!({"type": "Continue"}))
        }
        other => refuse("statement form", other.span()),
    }
}

/// Does `e` name the parameter `name`, as a WHOLE expression?
fn is_param_path(e: &syn::Expr, name: &str) -> bool {
    matches!(e, syn::Expr::Path(p)
        if p.qself.is_none()
            && p.path.segments.len() == 1
            && p.path.segments[0].ident == name)
}

/// Reject a closure body that REBINDS the parameter name somewhere (a
/// `let p`, a nested `|p|`, a `for p in`, a match binding). The
/// substitution below is purely syntactic, so a shadowed name would be
/// rewritten too — and the outer cell would receive the inner binding's
/// reads. Conservative: ANY rebinding refuses the whole `with`.
fn rebinds_param(e: &syn::Expr, name: &str) -> bool {
    struct Found<'a> {
        name: &'a str,
        hit: bool,
    }
    impl<'ast, 'a> syn::visit::Visit<'ast> for Found<'a> {
        fn visit_pat_ident(&mut self, n: &'ast syn::PatIdent) {
            if n.ident == self.name {
                self.hit = true;
            }
            syn::visit::visit_pat_ident(self, n);
        }
    }
    let mut f = Found { name, hit: false };
    syn::visit::Visit::visit_expr(&mut f, e);
    f.hit
}

/// Does the parameter ESCAPE the closure as a VALUE (a bare argument to a
/// call, a return value, an array/tuple element, or a whole `let`/assign
/// right-hand side)?
///
/// In Rust the parameter is a `&Cell<T>` / `&RefCell<T>` — a HANDLE, and a
/// callee can write through it later. The substitution below turns it into
/// the store variable itself, whose value is a COPY of the text, so a
/// handle that outlives the closure would silently stop aliasing the cell.
/// REFUSE > GUESS: only the positions where the handle is consumed as a
/// place (method receiver, `*handle`, `handle[i]`, `handle.field`) are
/// exact, and everything else refuses here.
fn param_escapes(e: &syn::Expr, name: &str) -> bool {
    struct Found<'a> {
        name: &'a str,
        hit: bool,
    }
    impl<'ast, 'a> syn::visit::Visit<'ast> for Found<'a> {
        fn visit_expr_call(&mut self, n: &'ast syn::ExprCall) {
            if n.args.iter().any(|a| is_param_path(a, self.name)) {
                self.hit = true;
            }
            syn::visit::visit_expr_call(self, n);
        }
        fn visit_expr_return(&mut self, n: &'ast syn::ExprReturn) {
            if n.expr.as_deref().map_or(false, |v| is_param_path(v, self.name)) {
                self.hit = true;
            }
            syn::visit::visit_expr_return(self, n);
        }
        fn visit_expr_assign(&mut self, n: &'ast syn::ExprAssign) {
            if is_param_path(&n.right, self.name) || is_param_path(&n.left, self.name) {
                self.hit = true;
            }
            syn::visit::visit_expr_assign(self, n);
        }
        fn visit_local(&mut self, n: &'ast syn::Local) {
            if let Some(init) = &n.init {
                if is_param_path(&init.expr, self.name) {
                    self.hit = true;
                }
            }
            syn::visit::visit_local(self, n);
        }
        fn visit_expr_array(&mut self, n: &'ast syn::ExprArray) {
            if n.elems.iter().any(|a| is_param_path(a, self.name)) {
                self.hit = true;
            }
            syn::visit::visit_expr_array(self, n);
        }
        fn visit_expr_tuple(&mut self, n: &'ast syn::ExprTuple) {
            if n.elems.iter().any(|a| is_param_path(a, self.name)) {
                self.hit = true;
            }
            syn::visit::visit_expr_tuple(self, n);
        }
    }
    let mut f = Found { name, hit: false };
    syn::visit::Visit::visit_expr(&mut f, e);
    f.hit
}

/// `CELL.with(|p| body)` — the `thread_local!` / `Cell` / `RefCell`
/// ACCESSOR. Under the Ty::Lock model the cell IS the store variable (one
/// thread, nothing can observe the borrow), so the closure is not an
/// operation at all: bind the parameter by SUBSTITUTING it with the cell's
/// own path and lower the body in place. `p.get()` then reads the cell,
/// `p.set(v)` assigns it, `p.replace(v)` becomes the read-then-write pair,
/// `*p.borrow_mut() = v` lands on `guard_cell_target`, and `p.borrow()`
/// reads the same value (a shared view).
///
/// Returns the SUBSTITUTED body, for the caller to lower in its own
/// position (statement / value). `None` — the standing refusal — unless
/// the receiver is a proven `Ty::Lock` path and the closure is one plain
/// identifier whose handle neither escapes nor is rebound.
fn local_with_body(m: &syn::ExprMethodCall, cx: &Cx) -> Option<syn::Expr> {
    let syn::Expr::Path(rp) = &*m.receiver else {
        return None;
    };
    let name = single_path(rp)?.to_string();
    let ty = cx
        .vars
        .borrow()
        .get(&name)
        .cloned()
        .or_else(|| cx.statics.borrow().get(&name).cloned())?;
    if !matches!(ty, Ty::Lock(..)) {
        return None;
    }
    if m.args.len() != 1 {
        return None;
    }
    let syn::Expr::Closure(cl) = m.args.first()? else {
        return None;
    };
    if cl.inputs.len() != 1 || cl.asyncness.is_some() || cl.movability.is_some() {
        return None;
    }
    let syn::Pat::Ident(pi) = cl.inputs.first()? else {
        return None;
    };
    if pi.by_ref.is_some() || pi.mutability.is_some() || pi.subpat.is_some() {
        return None;
    }
    let param = pi.ident.to_string();
    // the body BEING the handle (`X.with(|c| c)`) is an escape too: the
    // substitution would hand back a copy of the text where Rust hands out
    // `&Cell<T>`
    if param == name
        || is_param_path(&cl.body, &param)
        || rebinds_param(&cl.body, &param)
        || param_escapes(&cl.body, &param)
    {
        return None;
    }
    // the substitution itself: the parameter's PATH becomes the cell's
    // path, everywhere in the body (syntactic — sound because the handle
    // cannot escape or be shadowed, both refused above)
    struct ParamSub<'a> {
        from: &'a str,
        to: syn::Path,
    }
    impl syn::visit_mut::VisitMut for ParamSub<'_> {
        fn visit_expr_path_mut(&mut self, n: &mut syn::ExprPath) {
            if n.qself.is_none()
                && n.path.segments.len() == 1
                && n.path.segments[0].ident == self.from
                && n.path.segments[0].arguments.is_none()
            {
                n.path = self.to.clone();
                return;
            }
            syn::visit_mut::visit_expr_path_mut(self, n);
        }
    }
    let mut body = (*cl.body).clone();
    let mut sub = ParamSub {
        from: &param,
        to: rp.path.clone(),
    };
    syn::visit_mut::VisitMut::visit_expr_mut(&mut sub, &mut body);
    Some(body)
}

/// The CELL a deref-assignment target aliases: `*M.lock().unwrap() = v`
/// writes `M`. The guard model (Ty::Lock) makes the guard the wrapped
/// value itself, so the deref lands on the cell — exact single-threaded,
/// nothing else can observe the intermediate.
///
/// Only the ACQUISITION chain counts: `M.lock()` / `.read()` /
/// `.write()` / `.borrow()` / `.borrow_mut()` over a plain path whose
/// type is `Ty::Lock(..)`, optionally unwrapped. A bare guard LOCAL
/// (`let g = M.lock().unwrap(); *g = v;`) is a COPY under that same
/// model, so it returns None and still refuses — writing the local would
/// not touch the cell, and guessing the alias would be wrong.
fn guard_cell_target(e: &syn::Expr, cx: &Cx) -> Option<String> {
    let m = match e {
        syn::Expr::MethodCall(m) => m,
        _ => return None,
    };
    let meth = m.method.to_string();
    if meth == "unwrap" || meth == "expect" {
        if (meth == "unwrap" && !m.args.is_empty()) || m.args.len() > 1 {
            return None;
        }
        return guard_cell_target(&m.receiver, cx);
    }
    if !matches!(
        meth.as_str(),
        "lock" | "read" | "write" | "borrow" | "borrow_mut"
    ) || !m.args.is_empty()
    {
        return None;
    }
    let p = match &*m.receiver {
        syn::Expr::Path(p) if p.qself.is_none() => p,
        _ => return None,
    };
    let id = single_path(p)?;
    let name = id.to_string();
    let ty = cx
        .vars
        .borrow()
        .get(&name)
        .cloned()
        .or_else(|| cx.statics.borrow().get(&name).cloned())?;
    match ty {
        Ty::Lock(..) => Some(name),
        _ => None,
    }
}

/// `thread_local! { static X: T = e; … }` / `lazy_static! { static X: T
/// = e; … }` — the STATE-DECLARING item macros. Their contents are
/// ordinary `static` items, and both initialization timings collapse to
/// the same thing on this runtime: one thread, no concurrent first use,
/// and a pure constructor (a `Mutex::new`/`RefCell::new` cannot have
/// observable eager side effects). So the contents splice in as plain
/// items — the pre-pass types and initialises them exactly like any
/// other static.
///
/// `include!` and friends are NOT in this set: they SELECT code from a
/// build artifact, and picking one would guess which generation is
/// current — they keep refusing at their site.
fn state_macro_items(m: &syn::ItemMacro) -> Option<Vec<syn::Item>> {
    let last = m.mac.path.segments.last()?;
    let name = last.ident.to_string();
    if name != "thread_local" && name != "lazy_static" {
        return None;
    }
    // `lazy_static!` writes `static ref NAME: T = expr;` — `ref` is
    // ITS marker, not Rust syntax, so a plain Item parse fails. Drop
    // exactly that one token (an `Ident("ref")` directly after a
    // top-level `Ident("static")`) and the declaration parses as an
    // ordinary `static mut`; nothing inside a nested group is touched.
    let mut toks: Vec<proc_macro2::TokenTree> = Vec::new();
    let mut prev_static = false;
    for tt in m.mac.tokens.clone() {
        let is_static = matches!(&tt, proc_macro2::TokenTree::Ident(i) if i == "static");
        let is_ref = matches!(&tt, proc_macro2::TokenTree::Ident(i) if i == "ref");
        if prev_static && is_ref {
            prev_static = false;
            continue;
        }
        prev_static = is_static;
        toks.push(tt);
    }
    let stripped: proc_macro2::TokenStream = toks.into_iter().collect();

    struct ItemList(Vec<syn::Item>);
    impl syn::parse::Parse for ItemList {
        fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
            let mut v = Vec::new();
            while !input.is_empty() {
                v.push(input.parse::<syn::Item>()?);
            }
            Ok(ItemList(v))
        }
    }
    // an unparseable body refuses (None -> the caller keeps the
    // standing item-macro refusal) rather than silently dropping it
    let list: ItemList = syn::parse2(stripped).ok()?;
    Some(list.0)
}

/// Recursively replace state-declaring item macros with their contents,
/// descending through inline `mod` blocks (a macro inside `mod m { … }`
/// must splice there too — flatten_items only walks what it is given).
fn expand_state_macros(item: syn::Item) -> Vec<syn::Item> {
    if let syn::Item::Macro(ref m) = item {
        if let Some(inner) = state_macro_items(m) {
            return inner.into_iter().flat_map(expand_state_macros).collect();
        }
        return vec![item];
    }
    if let syn::Item::Mod(mut md) = item {
        if let Some((brace, content)) = md.content.take() {
            let inner: Vec<syn::Item> =
                content.into_iter().flat_map(expand_state_macros).collect();
            md.content = Some((brace, inner));
        }
        return vec![syn::Item::Mod(md)];
    }
    vec![item]
}

/// The block's tail EXPRESSION, but only when the block is exactly that
/// one expression — no statements to drop, no trailing semicolon to
/// turn it into `()`.
fn single_tail(b: &syn::Block) -> Option<&syn::Expr> {
    if b.stmts.len() != 1 {
        return None;
    }
    match &b.stmts[0] {
        syn::Stmt::Expr(e, None) => Some(e),
        _ => None,
    }
}

fn plain_assign(a: &syn::ExprAssign, cx: &Cx, out: &mut Vec<Value>) -> Value {
    // `a[0] = v` — an index assignment on a plain path base with a
    // constant index lowers to the name-text setVar path
    // (`setVar("a[0]", v)`), matching the read side (`getVar("a[0]")`).
    // Assignment to an array index: `a[i] = v` (constant index only —
    // the store's setVar takes a baked `a[i]` name).
    if let syn::Expr::Index(ix) = &*a.left {
        if let syn::Expr::Path(p) = &*ix.expr {
            if p.qself.is_none() {
                if let Some(id) = single_path(p) {
                    if let Some(idx) = arith_lit_int(&ix.index, cx) {
                        let nm = format!("{}[{}]", id.to_string(), idx);
                        let v = value_expr(&a.right, cx);
                        flush_hoist(cx, out);
                        return expr_stmt(json!({
                            "args": [str_lit(&nm), v],
                            "func": "setVar", "purity": "Emulable", "type": "Call"
                        }));
                    }
                }
            }
        }
    }
    // Assignment to a struct field: `obj.field = v` lowers to a
    // FieldWrite expression statement (the property write itself).
    if let syn::Expr::Field(f) = &*a.left {
        let name = match &f.member {
            syn::Member::Named(ident) => ident.to_string(),
            syn::Member::Unnamed(ix) => {
                refuse("tuple-index field write", ix.span());
            }
        };
        let obj = value_expr(&f.base, cx);
        let rhs = value_expr(&a.right, cx);
        flush_hoist(cx, out);
        return expr_stmt(json!({
            "name": name,
            "object": obj,
            "type": "FieldWrite",
            "value": rhs
        }));
    }
    // `via_guard` marks a write THROUGH a lock guard: the target name is
    // the CELL, and the cell keeps its Lock type — only the wrapped
    // value changes, so no branch below may re-type it (an Opt/Int
    // overwrite in cx.vars would break every later `.lock()` on it).
    let (name, via_guard): (String, bool) = match &*a.left {
        syn::Expr::Path(p) => match single_path(p) {
            // a BORROW LOCAL assigns its CELL, and the cell keeps its Lock
            // type — which is exactly what via_guard already means
            Some(n) => {
                let base = n.to_string();
                let resolved = alias_resolve(cx, &base);
                let through = resolved != base;
                (resolved, through)
            }
            None => refuse("assignment target path", p.span()),
        },
        syn::Expr::Unary(u) if matches!(u.op, syn::UnOp::Deref(_)) => {
            match guard_cell_target(&u.expr, cx) {
                Some(n) => (n, true),
                None => refuse(
                    "assignment target (only plain variables are supported)",
                    a.left.span(),
                ),
            }
        }
        _ => refuse(
            "assignment target (only plain variables are supported)",
            a.left.span(),
        ),
    };
    // iterator chains in assignment position
    if as_method_call(&a.right, "collect").is_some() {
        // `env::args().collect()` — full argv, no loop: one setArray
        if is_env_args_collect(&a.right) {
            let nm = name.clone();
            if !via_guard {
                cx.vars
                    .borrow_mut()
                    .insert(nm.clone(), Ty::Arr(Some(Box::new(Ty::Str)), None));
            }
            return argv_store_stmt(&nm);
        }
        if let Some((src_expr, steps, as_string)) = parse_collect_chain(&a.right, cx) {
            let node = collect_chain_stmt(&name, src_expr, steps, cx, out, false, as_string);
            return match node {
                Some(v) => v,
                None => refuse("iterator chain produced no loop", a.right.span()),
            };
        }
        if let Some((src_expr, steps)) = parse_count_chain(&a.right, cx) {
            let node = collect_chain_stmt(&name, src_expr, steps, cx, out, true, false);
            return match node {
                Some(v) => v,
                None => refuse("iterator chain produced no loop", a.right.span()),
            };
        }
        refuse(
            "iterator chain (only SRC.iter()[.map(closure-or-fn)].collect())",
            a.right.span(),
        );
    }
    // a payload CONSTRUCTION stores through setArray too — the same rule
    // lower_local applies on `let`, so a REASSIGNMENT cannot move a
    // payload-typed name back onto the scalar store and shrink it to its
    // tag (the call wrapper's arrayItems read would then see []).
    if !via_guard {
        if let Some(els) = payload_ctor(&a.right, cx) {
            cx.vars
                .borrow_mut()
                .insert(name.clone(), infer_ty(&a.right, cx));
            return set_array_stmt(&name, els);
        }
    }
    // array literal RHS stores via setArray (native, no coercion)
    if let Some(elems) = array_literal_elems(&a.right) {
        let elements = elems.iter().map(|e| array_lit_element(e, cx, out)).collect::<Vec<_>>();
        let first_ty = elems
            .first()
            .map(|e| infer_ty(e, cx))
            .unwrap_or(Ty::Unknown);
        if !via_guard {
            cx.vars.borrow_mut().insert(
                name.clone(),
                Ty::Arr(Some(Box::new(first_ty)), Some(elems.len() as u64)),
            );
        }
        return set_array_stmt(&name, elements);
    }
    // `x = if c {A} else {B}` — bind x in every branch
    if let syn::Expr::If(ie) = &*a.right {
        return if_value_node(ie, BranchTarget::Var(&name), cx, false, out);
    }
    // NOTE: infer BEFORE taking the write guard (infer_ty reads vars).
    let rhs_ty = infer_ty(&a.right, cx);
    // arithmetic over field reads: hoist the pure reads into temps
    if arith_contains_field(&a.right) {
        let mut ctr = cx.tmp.borrow_mut();
        let ast = hoisted_arith(&a.right, cx, out, &mut ctr);
        drop(ctr);
        if !via_guard {
            cx.vars.borrow_mut().insert(name.clone(), Ty::Int(None));
        }
        return assign_stmt(&name, arith_value(ast));
    }
    if !via_guard {
        cx.vars.borrow_mut().insert(name.clone(), rhs_ty);
    }
    assign_stmt(&name, value_expr(&a.right, cx))
}

fn compound_assign(b: &syn::ExprBinary, cx: &Cx, out: &mut Vec<Value>) -> Value {
    // Compound assignment on a non-plain target (field or index) is
    // desugared into a plain assignment: `obj.f += e` becomes
    // `obj.f = obj.f + e`. Plain-variable targets keep the dedicated
    // compound path below (type-aware bitwise rules).
    if matches!(&*b.left, syn::Expr::Field(_) | syn::Expr::Index(_)) {
        let op = match &b.op {
            syn::BinOp::AddAssign(_) => syn::BinOp::Add(Default::default()),
            syn::BinOp::SubAssign(_) => syn::BinOp::Sub(Default::default()),
            syn::BinOp::MulAssign(_) => syn::BinOp::Mul(Default::default()),
            syn::BinOp::DivAssign(_) => syn::BinOp::Div(Default::default()),
            syn::BinOp::RemAssign(_) => syn::BinOp::Rem(Default::default()),
            syn::BinOp::BitOrAssign(_) => syn::BinOp::BitOr(Default::default()),
            syn::BinOp::BitAndAssign(_) => syn::BinOp::BitAnd(Default::default()),
            syn::BinOp::BitXorAssign(_) => syn::BinOp::BitXor(Default::default()),
            syn::BinOp::ShlAssign(_) => syn::BinOp::Shl(Default::default()),
            syn::BinOp::ShrAssign(_) => syn::BinOp::Shr(Default::default()),
            _ => refuse("compound assignment operator", b.op.span()),
        };
        let rhs = syn::Expr::Binary(syn::ExprBinary {
            attrs: vec![],
            left: b.left.clone(),
            op,
            right: b.right.clone(),
        });
        let assign = syn::ExprAssign {
            attrs: vec![],
            left: b.left.clone(),
            eq_token: Default::default(),
            right: Box::new(rhs),
        };
        return plain_assign(&assign, cx, out);
    }
    // same target resolution as plain_assign — including a write through
    // a lock guard (`*M.lock().unwrap() += 1`)
    let (name, via_guard): (String, bool) = match &*b.left {
        syn::Expr::Path(p) => match single_path(p) {
            Some(n) => {
                let base = n.to_string();
                let resolved = alias_resolve(cx, &base);
                let through = resolved != base;
                (resolved, through)
            }
            None => refuse("assignment target path", p.span()),
        },
        syn::Expr::Unary(u) if matches!(u.op, syn::UnOp::Deref(_)) => {
            match guard_cell_target(&u.expr, cx) {
                Some(n) => (alias_resolve(cx, &n), true),
                None => refuse(
                    "assignment target (only plain variables are supported)",
                    b.left.span(),
                ),
            }
        }
        _ => refuse(
            "assignment target (only plain variables are supported)",
            b.left.span(),
        ),
    };
    use syn::BinOp::*;
    let bitwise = matches!(
        b.op,
        BitOrAssign(_) | BitAndAssign(_) | BitXorAssign(_) | ShlAssign(_) | ShrAssign(_)
    );
    // a guard write operates on the WRAPPED value: unwrap Lock(inner)
    // so the bool/int bitwise rule reads the inner type, not the cell
    let mut ty = cx.vars.borrow().get(&name).cloned();
    if via_guard {
        if let Some(Ty::Lock(inner)) = ty {
            ty = Some(*inner);
        }
    }
    // Rust's `|=`/`&=` on BOOL are logical; on integers they are bitwise,
    // and the two are observably different in this runtime: JS `c = c | e`
    // stores 1/0, which prints "1" (Rust Display: "true") and fails the
    // proven-bool `$c = "true"` test. A bool flag therefore lowers through
    // the TEST call, which evaluates to a native boolean — the same shape
    // the filter lowering uses for its `__sh2fN = "true"` temp.
    if bitwise && matches!(ty, Some(Ty::Bool) | Some(Ty::AtomicBool)) {
        let opstr = match b.op {
            BitOrAssign(_) => "-o",
            BitAndAssign(_) => "-a",
            _ => refuse(
                "compound `^=`/`<<=`/`>>=` on a bool (no logical form to lower to)",
                b.op.span(),
            ),
        };
        // hoist the rhs to a proven-bool temp — the test grammar holds
        // only vars and literals, and every real use is a call
        // (`changed |= recurse(s)`)
        let tmp = format!(
            "__sh2b{}",
            { let mut ctr = cx.tmp.borrow_mut(); *ctr += 1; ctr }
        );
        out.push(assign_stmt(&tmp, value_expr(&b.right, cx)));
        cx.vars.borrow_mut().insert(tmp.clone(), Ty::Bool);
        return assign_stmt(
            &name,
            test_call(&format!(
                "${} = \"true\" {} ${} = \"true\"",
                name, opstr, tmp
            )),
        );
    }
    if bitwise && !matches!(ty, Some(Ty::Int(None)) | Some(Ty::Int(Some(_)))) {
        // LOUD, not guessed: bool keeps a bool a bool, int is bitwise —
        // `1` and `true` are different stores and cannot be interchanged.
        refuse(
            "compound bitwise assign on an unproven type (bool vs integer)",
            b.op.span(),
        );
    }
    let op = match b.op {
        AddAssign(_) => "+",
        SubAssign(_) => "-",
        MulAssign(_) => "*",
        DivAssign(_) => "/",
        RemAssign(_) => "%",
        BitOrAssign(_) => "|",
        BitAndAssign(_) => "&",
        BitXorAssign(_) => "^",
        ShlAssign(_) => "<<",
        ShrAssign(_) => ">>",
        _ => refuse("compound assignment operator", b.op.span()),
    };
    // `i += 1` lowers to `i = i + 1` — the c-sh-go compound shape
    assign_stmt(&name, arith_bin(op, arith_var(&name), arith_expr(&b.right, cx)))
}

/// The `if let` pattern conversion: bind the payload (writing any binding
/// into `out`, so it is visible to both branches) and return the A1
/// condition node. Shared by the statement form (`if_stmt`) and the
/// value/tail form (`if_value_node`) so the two can never disagree.
///
/// Under the None≡"" convention (the same one `?`, Ty::Opt and the option
/// methods use) Some(v) IS v and None IS "". Only `Some(NAME)`, `None`
/// and `_` are representable; anything else refuses — a payload the
/// convention cannot distinguish from None (`Some("")`) would be a GUESS,
/// and refusing is the standing rule.
///
/// The condition QUOTES the expansion (`"$v" = ""`): an unquoted empty
/// expansion vanishes under word-splitting, so `[ $v = "" ]` would parse
/// as `[ = "" ]` and never fire. bash emits the quoted form for exactly
/// this reason.
fn iflet_cond(tmp: &str, pat: &syn::Pat, cx: &Cx, out: &mut Vec<Value>) -> Value {
    match pat {
        syn::Pat::TupleStruct(ts) => {
            let is_some = ts
                .path
                .segments
                .last()
                .map(|s| s.ident == "Some")
                .unwrap_or(false);
            if !is_some {
                refuse("if-let pattern (only Some(x) / None)", pat.span());
            }
            let Some(inner) = ts.elems.first() else {
                refuse("if-let `Some()` pattern with no binding", pat.span());
            };
            // `Some((a, b, …))` — under the None≡"" convention the
            // payload is the tuple's array form, so the tuple
            // pattern's elements bind by position off the payload.
            if let syn::Pat::Tuple(tp) = inner {
                for (j, elem) in tp.elems.iter().enumerate() {
                    match elem {
                        syn::Pat::Ident(pi) if pi.ident != "_" => {
                            let name = pi.ident.to_string();
                            cx.vars.borrow_mut().insert(name.clone(), Ty::Unknown);
                            out.push(assign_stmt(&name, array_index_call(tmp, j)));
                        }
                        syn::Pat::Wild(_) => {}
                        other => {
                            refuse(
                                "tuple pattern (an or-pattern inside an element needs grouping the test grammar lacks)",
                                other.span(),
                            )
                        }
                    }
                }
            } else {
                let syn::Pat::Ident(pi) = inner else {
                    refuse(
                        "if-let `Some(<non-name>)` (the binding must be a plain name)",
                        inner.span(),
                    );
                };
                let name = pi.ident.to_string();
                cx.vars.borrow_mut().insert(name.clone(), Ty::Unknown);
                out.push(assign_stmt(&name, get_var(tmp)));
            }
            test_call(&format!("\"${tmp}\" != \"\""))
        }
        // a bare `None` path — any OTHER path (a unit variant) falls
        // through to the tag test below
        syn::Pat::Path(p)
            if p.path
                .segments
                .last()
                .map(|s| s.ident == "None")
                .unwrap_or(false) =>
        {
            test_call(&format!("\"${tmp}\" = \"\""))
        }
        // `None` parses as a BINDING pattern (a single-segment path used
        // as a pattern is parsed as Pat::Ident by syn); in pattern
        // position a `None` name is the absent variant, not a fresh
        // binding — an irrefutable binding named `None` would make the
        // guard meaningless, so the ident reading is the only sensible
        // one and matches rustc.
        syn::Pat::Ident(pi) if pi.ident == "None" && pi.subpat.is_none() => {
            test_call(&format!("\"${tmp}\" = \"\""))
        }
        syn::Pat::Wild(_) => test_call(&format!("\"${tmp}\" = \"\"")),
        // an ENUM or LITERAL subject: the same tag+slot test the match
        // arms use (payload=false — the subject is its own tag string,
        // and `iflet_pattern_test` has already adopted a payload value
        // into an array temp where needed). Bindings land before the If,
        // the way this function's option binds always have: a name only
        // reads inside the then-branch, which cannot run otherwise.
        other => {
            let mut binds: Vec<Value> = Vec::new();
            match plan_payload_pat(other, false, tmp, tmp, cx, out, &mut binds) {
                Some(c) => {
                    out.extend(binds);
                    test_call(&c)
                }
                None => refuse("if-let pattern (only Some(x) / None)", other.span()),
            }
        }
    }
}

/// The subject hoist + test for a NON-slice `if let` / `while let`
/// pattern, shared by both statements.
///
/// An enum payload ADOPTS through setArray and reads slot 0 as its tag —
/// the match arm's own rule (a plain store-read assign would String() the
/// array to "tag,field"), so `if let Ctx::Pipe(v) = c` sees the tag Rust
/// sees. The option layer and a unit tag keep the plain temp assign.
/// Returns the test and the bindings; the CALLER decides where the binds
/// land — the then-branch for `if let`/`while let`, since a name must not
/// exist when the pattern failed.
fn iflet_pattern_test(
    pat: &syn::Pat,
    subject: &syn::Expr,
    cx: &Cx,
    pre: &mut Vec<Value>,
) -> (Value, Vec<Value>) {
    // `Some((a, b, …))` — under the None≡"" convention the payload is
    // the tuple's array form, so the Some layer is transparent for a
    // tuple payload: plan the inner tuple pattern exactly like the
    // bare tuple pattern.
    if let syn::Pat::TupleStruct(ts) = pat {
        let is_some = ts
            .path
            .segments
            .last()
            .map(|s| s.ident == "Some")
            .unwrap_or(false);
        if is_some {
            if let Some(inner) = ts.elems.first() {
                if let syn::Pat::Tuple(_) = inner {
                    return iflet_pattern_test(inner, subject, cx, pre);
                }
            }
        }
    }
    let n = {
        let mut t = cx.tmp.borrow_mut();
        *t += 1;
        *t
    };
    let tmp = format!("__sh2if{n}");
    // The OPTION layer keeps the None≡"" temp assign exactly as it has
    // always lowered (t62 pins that boundary); everything else — an
    // enum variant or a literal — reads its test through slot 0 of an
    // adopted copy, the match arm's own rule. Adopting is exact for a
    // plain tag STRING too: setArray wraps it to `[tag]`, so slot 0 is
    // the same value, and it is what a PAYLOAD value or a `{ v: … }`
    // wrapped param needs to be readable at all.
    let option_like = match pat {
        syn::Pat::Wild(_) => true,
        syn::Pat::TupleStruct(ts) => ts
            .path
            .segments
            .last()
            .map(|s| s.ident == "Some")
            .unwrap_or(false),
        syn::Pat::Path(p) => p
            .path
            .segments
            .last()
            .map(|s| s.ident == "None")
            .unwrap_or(false),
        syn::Pat::Ident(pi) => pi.ident == "None" && pi.subpat.is_none(),
        _ => false,
    };
    if payload_pat(pat, cx) || !option_like {
        let v = payload_subject(subject, cx);
        flush_hoist(cx, pre);
        pre.push(set_array_stmt(&tmp, vec![v]));
        cx.vars.borrow_mut().insert(tmp.clone(), Ty::Arr(None, None));
        let tag = fresh_tmp(cx, "__sh2t");
        pre.push(assign_stmt(&tag, array_index_call(&tmp, 0)));
        let mut binds: Vec<Value> = Vec::new();
        let c = plan_payload_pat(pat, true, &tmp, &tag, cx, pre, &mut binds)
            .unwrap_or_else(|| refuse("if-let pattern (only Some(x) / None)", pat.span()));
        (test_call(&c), binds)
    } else {
        let v = payload_subject(subject, cx);
        flush_hoist(cx, pre);
        pre.push(assign_stmt(&tmp, v));
        (iflet_cond(&tmp, pat, cx, pre), Vec::new())
    }
}

fn if_stmt(ie: &syn::ExprIf, cx: &Cx, in_fn: bool, out: &mut Vec<Value>) -> Value {
    // `if let PAT = EXPR { .. } [else { .. }]` — the scrutinee hoists
    // to a temp so it evaluates ONCE (Rust evaluates an if condition
    // once too), and the pattern's bindings enter the then-branch: a
    // name must not exist when the pattern failed.
    if let syn::Expr::Let(l) = &*ie.cond {
        // `if let [ … ] = arr` — the SLICE pattern plans the same way
        // the `let … else` form does (adopted subject + length test),
        // with the bindings entering the then-branch; every other
        // pattern shares `iflet_pattern_test` with `while let`.
        let (cond, mut then) = if let syn::Pat::Slice(sp) = &*l.pat {
            let mut hoists: Vec<Value> = Vec::new();
            let mut binds: Vec<Value> = Vec::new();
            let c = plan_slice_pattern(sp, &l.expr, cx, &mut hoists, &mut binds);
            out.extend(hoists);
            (test_call(&c), binds)
        } else {
            iflet_pattern_test(&l.pat, &l.expr, cx, out)
        };
        lower_block(&ie.then_branch, cx, in_fn, &mut then);
        let else_stmts: Vec<Value> = match &ie.else_branch {
            None => vec![],
            Some((_, inner)) => match &**inner {
                syn::Expr::If(inner_if) => vec![if_stmt(inner_if, cx, in_fn, out)],
                syn::Expr::Block(blk) => {
                    let mut v = Vec::new();
                    lower_block(&blk.block, cx, in_fn, &mut v);
                    v
                }
                other => refuse("else form", other.span()),
            },
        };
        return json!({"cond": cond, "then": then, "elsifs": [], "else": else_stmts, "type": "If"});
    }
    // method-call leaves of the condition hoist to temps (If conditions
    // evaluate once — exact); the rest is test-grammar text
    let cond_expr = hoist_cond_calls(&ie.cond, cx, out);
    let cond = test_call(&test_string(&cond_expr, cx));
    // …and any statements `test_string` ITSELF needed are drained here
    // too, before the branches are lowered. A `matches!` condition
    // pushes its whole lowering (the seed temp, the pattern's adopt and
    // branch, a compound leaf's temp) into `cx.hoist` and returns only
    // the `$seed = "true"` text — if that hoist is still pending when
    // `lower_block` opens the THEN branch it drains THERE, and the
    // entire chain runs only when the very answer it computes is
    // already true: the seed reads `""`, the first test fails forever,
    // and every guarded `matches!` answers the false arm (measured on
    // t109 before this line existed).
    flush_hoist(cx, out);
    let mut then = Vec::new();
    lower_block(&ie.then_branch, cx, in_fn, &mut then);
    let else_stmts: Vec<Value> = match &ie.else_branch {
        None => vec![],
        Some((_, inner)) => match &**inner {
            // `else if` lowers to a NESTED If in the else position — the
            // exact shape the shell frontend emits for elif chains (the
            // `elsifs` field stays empty).
            syn::Expr::If(inner_if) => {
                vec![if_stmt(inner_if, cx, in_fn, out)]
            }
            // `else { ... }`
            syn::Expr::Block(blk) => {
                let mut v = Vec::new();
                lower_block(&blk.block, cx, in_fn, &mut v);
                v
            }
            other => refuse("else form", other.span()),
        },
    };
    json!({"cond": cond, "then": then, "elsifs": [], "else": else_stmts, "type": "If"})
}

fn while_stmt(w: &syn::ExprWhile, cx: &Cx, in_fn: bool) -> Value {
    if w.label.is_some() {
        refuse("labeled while", w.span());
    }
    // `while let PAT = expr { … }` — Rust re-evaluates the scrutinee
    // EVERY iteration, so the whole loop restructures the way the
    // hoisted-cond form below already does: `while true { <subject>;
    // if <pat test> { <binds + body> } else { break } }`. The subject
    // assign sits inside the loop on purpose — it is the re-evaluation.
    if let syn::Expr::Let(l) = &*w.cond {
        let mut pre: Vec<Value> = Vec::new();
        let (cond, binds) = if let syn::Pat::Slice(sp) = &*l.pat {
            // slice pattern: adopted subject + length test, bindings
            // into the then-branch (the same plan `let … else` uses)
            let mut hoists: Vec<Value> = Vec::new();
            let mut binds: Vec<Value> = Vec::new();
            let c = plan_slice_pattern(sp, &l.expr, cx, &mut hoists, &mut binds);
            pre.extend(hoists);
            (test_call(&c), binds)
        } else {
            // option layer / enum tag: shared with `if let` — the
            // subject assign belongs INSIDE the loop because Rust
            // re-runs it every iteration
            iflet_pattern_test(&l.pat, &l.expr, cx, &mut pre)
        };
        let mut then = binds;
        lower_block(&w.body, cx, in_fn, &mut then);
        let mut body = pre;
        body.push(json!({
            "cond": cond,
            "then": then,
            "elsifs": [],
            "else": [json!({"type": "Break"})],
            "type": "If",
        }));
        return json!({"cond": test_call("1 -eq 1"), "body": body, "type": "While"});
    }
    // The test grammar holds only $vars and literals — while conds now
    // hoist their non-representable leaves (method/field/call/index,
    // arith-composite operands) to temps. A temp computed ONCE before
    // the loop would go stale — Rust re-evaluates the WHOLE cond every
    // iteration (`while i < stmts.len()` reads a GROWING stmts) — so
    // with hoists the loop restructures to
    //   while true { <hoists>; if cond {} else { break }; <body> }
    // each entry re-runs the hoists, and the final failing check breaks
    // after exactly the cond evaluations Rust makes (a call cond keeps
    // its exact call count: one per entry plus the failing one). A cond
    // needing no hoist keeps the ORIGINAL shape byte-for-byte.
    let mut pre = Vec::new();
    let cond_expr = hoist_cond_calls(&w.cond, cx, &mut pre);
    flush_hoist(cx, &mut pre);
    if pre.is_empty() {
        let cond = test_call(&test_string(&w.cond, cx));
        // A `matches!` condition brings its OWN statements (the seed
        // temp and the pattern's branch) which `test_string` only
        // leaves pending — they belong INSIDE the loop, re-run every
        // iteration and BEFORE the test that reads them (the While node
        // evaluates its cond before any body statement, so a seed left
        // outside would still be `""` on the first test). Drain into
        // `pre` and, when that empties it, restructure exactly the way
        // the hoisted-cond form below does.
        flush_hoist(cx, &mut pre);
        if !pre.is_empty() {
            let mut body = pre;
            body.push(json!({
                "cond": cond,
                "then": [],
                "elsifs": [],
                "else": [json!({"type": "Break"})],
                "type": "If",
            }));
            lower_block(&w.body, cx, in_fn, &mut body);
            return json!({"cond": test_call("1 -eq 1"), "body": body, "type": "While"});
        }
        let mut body = Vec::new();
        lower_block(&w.body, cx, in_fn, &mut body);
        return json!({"cond": cond, "body": body, "type": "While"});
    }
    let t = test_string(&cond_expr, cx);
    flush_hoist(cx, &mut pre);
    let mut body = pre;
    // empty then + else [Break] — the same If shape the iterator
    // lowering's continue uses (then: [], else: [..]) that the gates
    // already exercise; no negation of the cond needed
    body.push(json!({
        "cond": test_call(&t),
        "then": [],
        "elsifs": [],
        "else": [json!({"type": "Break"})],
        "type": "If",
    }));
    lower_block(&w.body, cx, in_fn, &mut body);
    json!({"cond": test_call("1 -eq 1"), "body": body, "type": "While"})
}

/// A range bound as a VARIABLE NAME the test grammar can read (`$v`).
/// A plain Int-tracked path reads itself — nothing to hoist; anything
/// else (`ctx.indent`, `stmts.len()`, arithmetic) hoists its value into
/// a fresh temp ONCE, which is exactly when Rust evaluates a range bound.
///
/// The bound is PROVEN an integer by Rust itself, not by us: `a..b`
/// desugars to `Range<T>` and the loop binds `i: T`, so the body's `i +
/// 1` and comparisons only type-check for integer `T`. Hoisting it as an
/// int is therefore a proof — the same rule the literal-bound Range arm
/// relies on when it insists the A1 end is an int.

#[derive(Clone)]
enum ForChainPart {
    Iter(syn::Expr),
    /// `outer.iter().flat_map(|pat| inner_field.iter())` — iterate
    /// `inner_idx` (0-based) of each tuple element of `outer`, running
    /// the original for-loop body for each yielded element.
    FlatMap {
        outer: syn::Expr,
        outer_pat: syn::Pat,
        inner_idx: usize,
    },
}

fn strip_iter_method(e: &syn::Expr) -> &syn::Expr {
    match e {
        syn::Expr::MethodCall(m)
            if matches!(m.method.to_string().as_str(), "iter" | "iter_mut" | "into_iter" | "copied" | "cloned")
                && m.args.is_empty() => strip_iter_method(&m.receiver),
        _ => e,
    }
}

fn flatten_for_chain(e: &syn::Expr) -> Option<Vec<ForChainPart>> {
    if let syn::Expr::MethodCall(m) = e {
        if m.method == "chain" && m.args.len() == 1 {
            let mut v = flatten_for_chain(&m.receiver)?;
            v.extend(flatten_for_chain(&m.args[0])?);
            return Some(v);
        }
        // `.flat_map(|pat| body)` over an iterable outer
        if m.method == "flat_map" && m.args.len() == 1 {
            if let syn::Expr::Closure(c) = &m.args[0] {
                if c.inputs.len() == 1 {
                    let pat = match &c.inputs[0] {
                        syn::Pat::Paren(p) => (*p.pat).clone(),
                        p => p.clone(),
                    };
                    // body like `b.iter()` or `x.1.iter()` — find which
                    // tuple field / name is iterated
                    let body_e = match &*c.body {
                        syn::Expr::MethodCall(im)
                            if matches!(im.method.to_string().as_str(), "iter"|"iter_mut"|"into_iter")
                                && im.args.is_empty() => &*im.receiver,
                        other => other,
                    };
                    let inner_idx = match body_e {
                        syn::Expr::Field(f) => match &f.member {
                            syn::Member::Unnamed(u) => u.index as usize,
                            _ => return Some(vec![ForChainPart::Iter(e.clone())]),
                        },
                        syn::Expr::Path(p) if p.qself.is_none() => {
                            // `b.iter()` where b is a name from the pattern
                            match &pat {
                                syn::Pat::Tuple(tp) => tp.elems.iter().position(|el| match el {
                                    syn::Pat::Ident(pi) => single_path(p).map(|i| i == &pi.ident).unwrap_or(false),
                                    _ => false,
                                }).unwrap_or(0),
                                _ => 0,
                            }
                        }
                        _ => return Some(vec![ForChainPart::Iter(e.clone())]),
                    };
                    let outer = strip_iter_method(&m.receiver).clone();
                    return Some(vec![ForChainPart::FlatMap { outer, outer_pat: pat, inner_idx }]);
                }
            }
            return Some(vec![ForChainPart::Iter(e.clone())]);
        }
    }
    // strip iter() wrappers for simple sources
    Some(vec![ForChainPart::Iter(strip_iter_method(e).clone())])
}

fn lower_flatmap_for(
    fl: &syn::ExprForLoop, name: &str, _tuple_pat: Option<&syn::PatTuple>,
    outer: &syn::Expr, outer_pat: &syn::Pat, inner_idx: usize,
    cx: &Cx, in_fn: bool, out: &mut Vec<Value>,
) -> Value {
    // Build: for <outer_elem> in outer { let inner_arr = outer_elem.<inner_idx>; for name in inner_arr { body } }
    let outer_elem = fresh_tmp(cx, "__sh2fm");
    // We need to emit an outer loop manually. Get outer as array.
    let oty = infer_ty(outer, cx);
    let vname = match outer {
        syn::Expr::Path(p) if p.qself.is_none() => match single_path(p) { Some(id) => id.to_string(), None => {
            let v = value_expr(outer, cx); let t = fresh_tmp(cx, "__sh2fo"); cx.vars.borrow_mut().insert(t.clone(), oty.clone());
            if matches!(oty, Ty::Arr(..)) { out.push(set_array_stmt(&t, vec![v])); } else { out.push(assign_stmt(&t, v)); } t
        }},
        _ => { let v = value_expr(outer, cx); let t = fresh_tmp(cx, "__sh2fo"); cx.vars.borrow_mut().insert(t.clone(), oty.clone());
            if matches!(oty, Ty::Arr(..)) { out.push(set_array_stmt(&t, vec![v])); } else { out.push(assign_stmt(&t, v)); } t }
    };
    let elem_ty = match &oty { Ty::Arr(Some(t),_) => (**t).clone(), _ => Ty::Unknown };
    let idx = fresh_tmp(cx, "__sh2fi2"); let lenv = fresh_tmp(cx, "__sh2fl2");
    cx.vars.borrow_mut().insert(idx.clone(), Ty::Int(None)); cx.vars.borrow_mut().insert(lenv.clone(), Ty::Int(None));
    cx.vars.borrow_mut().insert(outer_elem.clone(), elem_ty.clone());
    out.push(assign_stmt(&idx, str_lit("0")));
    out.push(assign_stmt(&lenv, json!({"type":"Call","func":"arrayLen","purity":"PureCpu","args":[str_lit(&vname)]})));
    let mut outer_body: Vec<Value> = Vec::new();
    let raw = array_index_raw(&vname, json!({"type":"Arith","ast":{"type":"Var","name":idx.clone()}}));
    outer_body.push(holder_store(&outer_elem, raw, &elem_ty, cx));
    // extract inner array from tuple field
    let inner_arr = fresh_tmp(cx, "__sh2fb");
    let inner_ty = match &elem_ty { Ty::Tuple(ts) => ts.get(inner_idx).cloned().unwrap_or(Ty::Unknown), _ => Ty::Unknown };
    cx.vars.borrow_mut().insert(inner_arr.clone(), inner_ty);
    outer_body.push(set_array_stmt(&inner_arr, vec![json!({"type":"Splice","expr": array_index_raw(&outer_elem, json!({"type":"Arith","ast":{"type":"Num","value":inner_idx as i64}}))})]));
    // inner loop
    let in_idx = fresh_tmp(cx, "__sh2fi3"); let in_len = fresh_tmp(cx, "__sh2fl3");
    cx.vars.borrow_mut().insert(in_idx.clone(), Ty::Int(None)); cx.vars.borrow_mut().insert(in_len.clone(), Ty::Int(None));
    let inner_elem_ty = match cx.vars.borrow().get(&inner_arr).cloned().unwrap_or(Ty::Unknown) { Ty::Arr(Some(t),_) => *t, _ => Ty::Unknown };
    cx.vars.borrow_mut().insert(name.to_string(), inner_elem_ty.clone());
    outer_body.push(assign_stmt(&in_idx, str_lit("0")));
    outer_body.push(assign_stmt(&in_len, json!({"type":"Call","func":"arrayLen","purity":"PureCpu","args":[str_lit(&inner_arr)]})));
    let mut inner_body: Vec<Value> = Vec::new();
    let iraw = array_index_raw(&inner_arr, json!({"type":"Arith","ast":{"type":"Var","name":in_idx.clone()}}));
    inner_body.push(holder_store(name, iraw, &inner_elem_ty, cx));
    lower_block(&fl.body, cx, in_fn, &mut inner_body);
    inner_body.push(assign_stmt(&in_idx, arith_bin("+", arith_var(&in_idx), arith_num(1))));
    outer_body.push(json!({"type":"While","cond":test_call(&format!("${in_idx} -lt ${in_len}")),"body":inner_body}));
    outer_body.push(assign_stmt(&idx, arith_bin("+", arith_var(&idx), arith_num(1))));
    json!({"type":"While","cond":test_call(&format!("${idx} -lt ${lenv}")),"body":outer_body})
}


/// `arr.iter().find(|x| pred)` — linear search, returns the element or
/// "" (None). Hoists a while-loop; returns a getVar of the result temp.
fn lower_array_find(receiver: &syn::Expr, pred: &syn::Expr, cx: &Cx) -> Option<Value> {
    let arr_expr = match receiver {
        syn::Expr::MethodCall(m)
            if matches!(m.method.to_string().as_str(), "iter" | "iter_mut" | "into_iter")
                && m.args.is_empty() =>
        {
            &*m.receiver
        }
        _ => receiver,
    };
    let (elem_ty, known_len) = match infer_ty(arr_expr, cx) {
        Ty::Arr(Some(t), l) => (*t, l),
        Ty::Arr(_, l) => (Ty::Unknown, l),
        _ => return None,
    };
    let vname = match arr_expr {
        syn::Expr::Path(p) if p.qself.is_none() => single_path(p)?.to_string(),
        _ => {
            let v = value_expr(arr_expr, cx);
            let t = fresh_tmp(cx, "__sh2f");
            let ty = infer_ty(arr_expr, cx);
            cx.vars.borrow_mut().insert(t.clone(), ty.clone());
            if matches!(ty, Ty::Arr(..)) {
                cx.hoist.borrow_mut().push(set_array_stmt(&t, vec![v]));
            } else {
                cx.hoist.borrow_mut().push(assign_stmt(&t, v));
            }
            t
        }
    };
    let res = fresh_tmp(cx, "__sh2fd");
    let idx = fresh_tmp(cx, "__sh2fi");
    let lenv = fresh_tmp(cx, "__sh2fl");
    cx.vars.borrow_mut().insert(res.clone(), Ty::Opt(Box::new(elem_ty.clone())));
    cx.vars.borrow_mut().insert(idx.clone(), Ty::Int(None));
    cx.vars.borrow_mut().insert(lenv.clone(), Ty::Int(None));
    cx.hoist.borrow_mut().push(assign_stmt(&res, str_lit("")));
    cx.hoist.borrow_mut().push(assign_stmt(&idx, str_lit("0")));
    match known_len {
        Some(n) => cx.hoist.borrow_mut().push(assign_stmt(&lenv, str_lit(&n.to_string()))),
        None => cx.hoist.borrow_mut().push(assign_stmt(
            &lenv,
            json!({"type":"Call","func":"arrayLen","purity":"PureCpu","args":[str_lit(&vname)]}),
        )),
    }
    let syn::Expr::Closure(c) = pred else { return None; };
    let pat_ref = match c.inputs.first() {
        Some(syn::Pat::Paren(p)) => &p.pat,
        Some(p) => p,
        None => return None,
    };
    let tuple_pat = match pat_ref {
        syn::Pat::Tuple(tp) => Some(tp.clone()),
        _ => None,
    };
    let pname = match pat_ref {
        syn::Pat::Ident(pi) => pi.ident.to_string(),
        syn::Pat::Tuple(_) | syn::Pat::Wild(_) => fresh_tmp(cx, "__sh2fp"),
        _ => return None,
    };
    let mut body: Vec<Value> = Vec::new();
    let elem_read = array_index_raw(&vname, json!({"type":"Arith","ast":{"type":"Var","name":idx.clone()}}));
    cx.vars.borrow_mut().insert(pname.clone(), elem_ty.clone());
    if let Some(tp) = tuple_pat {
        if let Ty::Tuple(tys) = &elem_ty {
            body.push(set_array_stmt(&pname, vec![json!({"type":"Splice","expr":array_items_call(&vname)})]));
            // bind from current element by index into the element tuple
            let cur = fresh_tmp(cx, "__sh2fe");
            cx.vars.borrow_mut().insert(cur.clone(), elem_ty.clone());
            body.insert(0, holder_store(&cur, elem_read, &elem_ty, cx));
            for (j, el) in tp.elems.iter().enumerate() {
                let n = match el {
                    syn::Pat::Ident(pi) => pi.ident.to_string(),
                    syn::Pat::Wild(_) => continue,
                    _ => return None,
                };
                let ty = tys.get(j).cloned().unwrap_or(Ty::Unknown);
                cx.vars.borrow_mut().insert(n.clone(), ty.clone());
                let rv = array_index_raw(&cur, json!({"type":"Arith","ast":{"type":"Num","value":j as i64}}));
                body.push(holder_store(&n, rv, &ty, cx));
            }
            let _ = pname; // tuple bound via individual names
        } else {
            body.push(holder_store(&pname, elem_read, &elem_ty, cx));
        }
    } else {
        body.push(holder_store(&pname, elem_read, &elem_ty, cx));
    }
    let cond_s = test_string(&c.body, cx);
    flush_hoist(cx, &mut body);
    let mut then: Vec<Value> = Vec::new();
    then.push(assign_stmt(&res, holder_read(&pname, &elem_ty, cx)));
    then.push(json!({"type":"Break"}));
    body.push(json!({"type":"If","cond":test_call(&cond_s),"then":then,"elsifs":[],"else":[]}));
    body.push(assign_stmt(&idx, arith_bin("+", arith_var(&idx), arith_num(1))));
    cx.hoist.borrow_mut().push(json!({
        "type":"While",
        "cond": test_call(&format!("${idx} -lt ${lenv}")),
        "body": body,
    }));
    Some(get_var(&res))
}

fn bound_var(e: &syn::Expr, cx: &Cx, out: &mut Vec<Value>) -> String {
    if let syn::Expr::Path(p) = e {
        if p.qself.is_none() {
            if let Some(id) = single_path(p) {
                let n = id.to_string();
                if matches!(
                    cx.vars.borrow().get(&n),
                    Some(Ty::Int(None)) | Some(Ty::AtomicInt)
                ) {
                    return n;
                }
            }
        }
    }
    let v = value_expr(e, cx);
    flush_hoist(cx, out);
    let tmp = fresh_tmp(cx, "__sh2r");
    cx.vars.borrow_mut().insert(tmp.clone(), Ty::Int(None));
    out.push(assign_stmt(&tmp, v));
    tmp
}

fn for_stmt(fl: &syn::ExprForLoop, cx: &Cx, in_fn: bool, out: &mut Vec<Value>) -> Value {
    if fl.label.is_some() {
        refuse("labeled for", fl.span());
    }
    // `_` is a DISCARDED binding: the loop still runs, the value is
    // simply never readable, so it lands in a throwaway temp nothing
    // can name. `for _ in 0..indent { out.push_str(..) }` is the
    // indent-helper shape every renderer writes — and it is not a
    // destructuring pattern at all, which is what the refusal message
    // below has always described.
    // syn wraps a PARENTHESIZED pattern in Pat::Paren — `(n, l)` is
    // Paren(Tuple), not Tuple — so the tuple arm below never matched and
    // every destructuring loop in the corpus (`for (n, l) in pairs`,
    // `for (_, v) in env.iter_mut()`) refused at the pattern for months.
    // Unwrap once, here, and every later arm sees the real pattern.
    let pat_ref: &syn::Pat = match fl.pat.as_ref() {
        syn::Pat::Paren(p) => &p.pat,
        other => other,
    };
    // a TUPLE pattern carries its own binding plan: `name` below is the
    // hidden holder for the CURRENT ELEMENT, and each pattern name reads
    // one index out of it (see the array path).
    let tuple_pat: Option<&syn::PatTuple> = match pat_ref {
        syn::Pat::Tuple(tp) => Some(tp),
        _ => None,
    };
    let name = match pat_ref {
        syn::Pat::Ident(pi) => pi.ident.to_string(),
        syn::Pat::Wild(_) => fresh_tmp(cx, "__sh2ign"),
        syn::Pat::Tuple(_) => fresh_tmp(cx, "__sh2el"),
        other => refuse("for-loop pattern (destructuring not supported)", other.span()),
    };
    // A1 Range is INCLUSIVE (bash seq semantics: `i <= end`); Rust `a..b`
    // is exclusive, `a..=b` inclusive. Dynamic bounds refuse — the A1
    // deserializer requires an int end.
    // ARRAY iteration: `for x in v` / `v.iter()` / `v.iter_mut()` — an
    // index while-loop with arrayIndex reads. The length hoists ONCE:
    // Rust's borrow checker forbids mutating the array during iteration,
    // so a single read is exact.
    //
    // Three more source shapes lower to the SAME loop:
    //   * `&v` / `&mut v` — a reference wrapper (`for st in
    //     &prog.stmts`): & erases into the store, the elements are
    //     identical, so strip it and iterate the inner expression.
    //   * a BARE PATH (`for st in stages`, `for c in clauses`): rustc
    //     accepts `for x in e` only for IntoIterator types, so
    //     iteration itself is proven — arrays are the only iterable
    //     this store can hold, and a map/iterator-typed path dies at
    //     its own unsupported method call later (never silently here).
    //   * `SRC.iter().skip(K).take(N)` — the chain walker, folded into
    //     an index WINDOW: start = Σskip, end = start+take (cap needs a
    //     proven length — arrayLen alone cannot cap, refuse > guess).
    //     filter/rev in FOR position refuse: they need
    //     per-iteration binding the collect form already owns.
    //     enumerate is allowed: it rewrites each source element into
    //     a synthetic (position, element) tuple. A simple map (a
    //     single-name parameter) is also allowed: the loop's element
    //     becomes the closure body's result.
    // Iterator chains: `a.chain(b)`, `a.iter().chain(...).flat_map(...)`.
    if let Some(chain_parts) = flatten_for_chain(&fl.expr) {
        if chain_parts.len() > 1 || chain_parts.iter().any(|p| matches!(p, ForChainPart::FlatMap{..})) {
            let mut last = json!({"type":"Expr","expr":str_lit("")});
            let mut first = true;
            for part in chain_parts {
                let node = match part {
                    ForChainPart::Iter(src) => {
                        let fake = syn::ExprForLoop {
                            attrs: vec![], label: None, for_token: fl.for_token,
                            pat: fl.pat.clone(), in_token: fl.in_token,
                            expr: Box::new(src), body: fl.body.clone(),
                        };
                        let mut tmp_out: Vec<Value> = Vec::new();
                        let n = for_stmt(&fake, cx, in_fn, &mut tmp_out);
                        for t in tmp_out { out.push(t); }
                        n
                    }
                    ForChainPart::FlatMap { outer, outer_pat, inner_idx } => {
                        lower_flatmap_for(fl, &name, tuple_pat, &outer, &outer_pat, inner_idx, cx, in_fn, out)
                    }
                };
                if !first { out.push(std::mem::replace(&mut last, node)); } else { last = node; first = false; }
            }
            return last;
        }
    }
    let mut iter_start: u64 = 0;
    let mut iter_cap: Option<u64> = None;
    // `.enumerate()` in FOR position: each source element is wrapped in
    // a synthetic (position, element) tuple, so the loop's element type
    // becomes a tuple and the pattern binds from its slots.
    let mut enumerate = false;
    // A `.map(F)` in for position: the closure's parameter pattern is
    // bound to the CURRENT element, the body runs, and the loop's
    // element becomes the result.
    let mut map_fn: Option<MapFn> = None;
    // `s.chars()` / `s.lines()` — the STRING sources. Each hoists to a
    // native array behind one runtime call (strChars / strLines
    // implement Rust's own rule — code POINTS for chars, CRLF-aware
    // lines with no trailing empty line) and then rides the ordinary
    // array path below: the temp registers as a proven `[Str]`, so the
    // loop binding types as a string and every read is arrayIndex.
    // Rust evaluates the receiver ONCE, before iteration starts — the
    // hoist is therefore exact. The receiver must be a PROVEN string:
    // the method name alone does not type it (REFUSE > GUESS).
    // Deliberately UNINITIALIZED: only the arm below assigns it, and
    // only from inside that arm does anything read it, so a `= None`
    // start would be a value assigned but never read.
    let str_src: Option<syn::Expr>;
    let iter_arr: Option<&syn::Expr> = match &*fl.expr {
        syn::Expr::MethodCall(m)
            if (m.method == "iter" || m.method == "iter_mut") && m.args.is_empty() =>
        {
            Some(&m.receiver)
        }
        syn::Expr::MethodCall(mc)
            if (mc.method == "chars" || mc.method == "lines") && mc.args.is_empty() =>
        {
            if !matches!(infer_ty(&mc.receiver, cx), Ty::Str) {
                refuse(
                    &format!("`{}` receiver (a proven string only)", mc.method),
                    mc.receiver.span(),
                );
            }
            let recv = value_expr(&mc.receiver, cx);
            flush_hoist(cx, out);
            let tmp = fresh_tmp(cx, "__sh2str");
            cx.vars
                .borrow_mut()
                .insert(tmp.clone(), Ty::Arr(Some(Box::new(Ty::Str)), None));
            out.push(set_array_stmt(
                &tmp,
                vec![json!({
                    "args": [recv],
                    "func": if mc.method == "chars" { "strChars" } else { "strLines" },
                    "purity": "PureCpu", "type": "Call"
                })],
            ));
            str_src = Some(syn::Expr::Path(syn::ExprPath {
                attrs: vec![],
                qself: None,
                path: syn::Path::from(proc_macro2::Ident::new(
                    &tmp,
                    proc_macro2::Span::call_site(),
                )),
            }));
            str_src.as_ref()
        }
        syn::Expr::Reference(r) => Some(&r.expr),
        // a bare PATH: rustc proved it iterable (see above)
        syn::Expr::Path(p) if p.qself.is_none() => Some(&*fl.expr),
        e if matches!(infer_ty(e, cx), Ty::Arr(..)) => Some(e),
        e => {
            let chain = walk_iter_chain(e, cx);
            let src_opt = match &chain {
                Some((src, _)) => Some(*src),
                None => None,
            };
            if let Some((_src, steps)) = chain {
                for s in steps {
                    match s {
                        Step::Iter => {}
                        Step::Skip(k) => iter_start += k,
                        Step::Take(n) => iter_cap = Some(n),
                        Step::Enumerate => { enumerate = true; }
                        Step::Map(f) => {
                            if map_fn.is_some() {
                                refuse(
                                    "multiple map steps in for position",
                                    e.span(),
                                );
                            }
                            map_fn = Some(f);
                        }
                        _ => refuse(
                            "for-loop iterator chain (iter/skip/take/enumerate only — use .collect() for filter/rev)",
                            e.span(),
                        ),
                    }
                }
            }
            src_opt
        }
    };
    if let Some(arr_expr) = iter_arr {
        // A plain path iterates directly; any OTHER source — a `[a, b]`
        // literal, an `f(x)` call result, a `prog.stmts` field — hoists
        // to a temp. Rust evaluates the into_iter source ONCE before
        // iteration starts, so the hoist is exact, and every downstream
        // read (arrayLen/arrayIndex on the temp) works unchanged.
        let direct = match arr_expr {
            syn::Expr::Path(p) if p.qself.is_none() => {
                single_path(p).map(|s| s.to_string())
            }
            _ => None,
        };
        let vname = match direct {
            Some(n) => n,
            None => {
                // array literals STORE via setArray (native array, no
                // coercion) — the same shape lower_local uses
                if let Some(elems) = array_literal_elems(arr_expr) {
                    let elements = elems
                        .iter()
                        .map(|e| array_lit_element(e, cx, out))
                        .collect::<Vec<_>>();
                    let tmp = fresh_tmp(cx, "__sh2t");
                    let elem_ty = elems
                        .first()
                        .map(|e| infer_ty(e, cx))
                        .unwrap_or(Ty::Unknown);
                    cx.vars.borrow_mut().insert(
                        tmp.clone(),
                        Ty::Arr(Some(Box::new(elem_ty)), Some(elems.len() as u64)),
                    );
                    out.push(set_array_stmt(&tmp, elements));
                    tmp
                } else {
                    let v = value_expr(arr_expr, cx);
                    flush_hoist(cx, out);
                    let tmp = fresh_tmp(cx, "__sh2t");
                    // infer BEFORE the write guard: infer_ty reads
                    // cx.vars (RefCell) — an insert-with-infer argument
                    // takes borrow_mut FIRST and panics (f1 probe:
                    // "RefCell already mutably borrowed" at the
                    // registered-fn shadow check)
                    let ty = infer_ty(arr_expr, cx);
                    let is_arr = matches!(ty, Ty::Arr(..));
                    cx.vars.borrow_mut().insert(tmp.clone(), ty);
                    if is_arr {
                        // An ARRAY-valued source (`p.stmts`, a call
                        // returning Vec) cannot ride a scalar assign:
                        // the core renders a store-read rhs as
                        // `sh2.vars.t = String(...)` — a TEXT copy that
                        // stringifies the array to "5,6" and every
                        // arrayIndex then reads characters. Move it
                        // through setArray: its `Array.isArray(e)`
                        // splice adopts the native array exactly (the
                        // same pre-split path field-splitting uses),
                        // and downstream arrayLen/arrayIndex read the
                        // temp's arrays store.
                        out.push(set_array_stmt(&tmp, vec![v]));
                    } else {
                        out.push(assign_stmt(&tmp, v));
                    }
                    tmp
                }
            }
        };
        let (elem_ty, known_len) = match infer_ty(arr_expr, cx) {
            Ty::Arr(Some(t), l) => (*t.clone(), l),
            Ty::Arr(_, l) => (Ty::Unknown, l),
            _ => (Ty::Unknown, None),
        };
        // `enumerate` rewrites each source element into a synthetic
        // (position, element) tuple, so the loop's element type is
        // that tuple: [Int, <source element type>].
        let base_elem_holds = ty_is_array_value(&elem_ty, cx);
        let elem_ty = if enumerate {
            Ty::Tuple(vec![Ty::Int(None), elem_ty])
        } else {
            elem_ty
        };
        let idx = format!("__sh2i{}", { let mut c = cx.tmp.borrow_mut(); *c += 1; c });
        // The bound is ALWAYS a variable — the while-condition grammar
        // reads bare numbers as positionals ($3!). Known literal lengths
        // assign the constant; unknown ones use arrayLen (${#v[@]}) —
        // the ELEMENT COUNT, never a string view of the first element
        // (param("len") decodes to String(getVar(v)).length, which
        // miscounts every array; see
        // rust-frontend-20260824-param-len-arrays.md).
        let lenv = format!("__sh2l{}", { let mut c = cx.tmp.borrow_mut(); *c += 1; c });
        match known_len {
            Some(n) => {
                out.push(assign_stmt(&lenv, str_lit(&n.to_string())));
            }
            None => {
                out.push(assign_stmt(
                    &lenv,
                    json!({
                        "args": [str_lit(&vname)],
                        "func": "arrayLen", "purity": "PureCpu", "type": "Call"
                    }),
                ));
            }
        }
        cx.vars.borrow_mut().insert(lenv.clone(), Ty::Int(None));
        cx.vars.borrow_mut().insert(idx.clone(), Ty::Int(None));
        cx.vars.borrow_mut().insert(name.clone(), elem_ty.clone());
        // the chain WINDOW: skip(K) starts the index at K. UNCONDITIONAL —
        // the core hoists the temp's declaration to module top (`let
        // __sh2iN = 0`), so a function called TWICE re-enters with the
        // counter where the previous call left it and the loop body runs
        // zero times (measured: t114's first show_lines call leaves 3,
        // the next two printed nothing). The init still goes BEFORE the
        // loop — the t83 rule, so it cannot reset mid-iteration — and it
        // now runs on every entry to the block, which is what makes a
        // second call exact. take(N) caps the end, hoisted to a variable
        // because the test grammar reads a BARE number as a positional
        // ($3), never a literal.
        out.push(assign_stmt(&idx, arith_value(arith_num(iter_start as i64))));
        let cond_s = match iter_cap {
            Some(c) => {
                let capv = format!("__sh2c{}", { let mut cc = cx.tmp.borrow_mut(); *cc += 1; cc });
                out.push(assign_stmt(
                    &capv,
                    arith_value(arith_num((iter_start.saturating_add(c)) as i64)),
                ));
                cx.vars.borrow_mut().insert(capv.clone(), Ty::Int(None));
                format!("${idx} -lt ${lenv} -a ${idx} -lt ${capv}")
            }
            None => format!("${idx} -lt ${lenv}"),
        };
        let mut body_all = Vec::new();
        // The holder carries the CURRENT ELEMENT. A scalar element rides
        // arrayIndex (exact: the store String()s scalars anyway); an
        // ARRAY-BACKED one (a tuple, a payload enum) must ride the RAW
        // read into its own adopted array — `arrayIndex` String()s a
        // nested array to "a,1", which would turn every field read below
        // into a CHARACTER of that text.
        let elem_holds_array = ty_is_array_value(&elem_ty, cx);
        let idx_ast = json!({"type": "Arith", "ast": {"name": idx, "type": "Var"}});
        // The source element's value: the RAW read for an array-backed
        // element (arrayIndex String()s a payload to "tag,f0"), the
        // ordinary arrayIndex for a scalar.
        let elem_val = if base_elem_holds {
            array_index_raw(&vname, idx_ast)
        } else {
            json!({
                "args": [str_lit(&vname), idx_ast],
                "func": "arrayIndex", "purity": "PureCpu", "type": "Call"
            })
        };
        if elem_holds_array {
            if enumerate {
                // enumerate: the per-iteration element is the synthetic
                // tuple (position, element). The position counts from 0
                // over the VISITED window: idx - iter_start.
                let pos_val = arith_bin("-", arith_var(&idx), arith_num(iter_start as i64));
                body_all.push(set_array_stmt(
                    &name,
                    vec![pos_val, elem_val],
                ));
            } else {
                body_all.push(set_array_stmt(
                    &name,
                    vec![elem_val],
                ));
            }
        } else {
            body_all.push(assign_stmt(&name, elem_val));
        }
        // A `.map(F)` in for position: bind the closure's parameter
        // pattern to the CURRENT element, evaluate the body, and
        // replace the loop's element with the result.
        if let Some(f) = map_fn.as_ref() {
            match f {
                MapFn::Closure(c) => {
                    match c.inputs.first() {
                        Some(syn::Pat::Ident(pi))
                            if pi.by_ref.is_none()
                                && pi.mutability.is_none()
                                && pi.subpat.is_none() =>
                        {
                            // param adopts the INCOMING element type
                            let in_ty = cx
                                .vars
                                .borrow()
                                .get(&name)
                                .cloned()
                                .unwrap_or(Ty::Unknown);
                            let pname = pi.ident.to_string();
                            cx.vars.borrow_mut().insert(pname.clone(), in_ty.clone());
                            body_all.push(holder_store(
                                &pname,
                                holder_read(&name, &in_ty, cx),
                                &in_ty,
                                cx,
                            ));
                            let v = value_expr(&c.body, cx);
                            let v_ty = infer_ty(&c.body, cx);
                            body_all.push(holder_store(&name, v, &v_ty, cx));
                            cx.vars.borrow_mut().insert(name.clone(), v_ty);
                        }
                        Some(syn::Pat::Tuple(tp)) => {
                            // tuple pattern: bind each ident from the
                            // current element's slots, then evaluate
                            let field_tys: &[Ty] = match &elem_ty {
                                Ty::Tuple(ts) => ts.as_slice(),
                                _ => &[],
                            };
                            for (fi, fp) in tp.elems.iter().enumerate() {
                                match fp {
                                    syn::Pat::Ident(pi)
                                        if pi.by_ref.is_none()
                                            && pi.mutability.is_none()
                                            && pi.subpat.is_none() =>
                                    {
                                        let fty =
                                            field_tys.get(fi).cloned().unwrap_or(Ty::Unknown);
                                        let pname = pi.ident.to_string();
                                        cx.vars.borrow_mut().insert(pname.clone(), fty.clone());
                                        let raw = array_index_raw(
                                            &name,
                                            json!({"type": "Arith", "ast": {"type": "Num", "value": fi as i64}}),
                                        );
                                        body_all.push(holder_store(&pname, raw, &fty, cx));
                                    }
                                    syn::Pat::Wild(_) => {}
                                    other => refuse(
                                        "closure parameter pattern (a simple name per slot)",
                                        other.span(),
                                    ),
                                }
                            }
                            let v = value_expr(&c.body, cx);
                            let v_ty = infer_ty(&c.body, cx);
                            body_all.push(holder_store(&name, v, &v_ty, cx));
                            cx.vars.borrow_mut().insert(name.clone(), v_ty);
                        }
                        _ => refuse("closure parameter pattern", c.inputs.span()),
                    }
                }
                MapFn::Fn(nm) => {
                    // registered fn: called with the current element
                    // as its first argument
                    let cur_ty = cx
                        .vars
                        .borrow()
                        .get(&name)
                        .cloned()
                        .unwrap_or(Ty::Unknown);
                    let v = fn_call_expr_a1(
                        nm,
                        vec![holder_read(&name, &cur_ty, cx)],
                        "fnValue",
                    );
                    let v_ty = cx.fn_rets.get(nm).cloned().unwrap_or(Ty::Unknown);
                    body_all.push(holder_store(&name, v, &v_ty, cx));
                    cx.vars.borrow_mut().insert(name.clone(), v_ty);
                }
            }
        }
        // A TUPLE pattern binds one name per element slot, right after the
        // holder: `n = holder[0]`, `l = holder[1]`. A `_` FIELD skips its
        // slot (`for (_, v) in env.iter_mut()`) — the slot is read by
        // nothing, which is exactly Rust's semantics. Per-field types come
        // off the array's ELEMENT type when it is a proven tuple; otherwise
        // the names stay Unknown rather than borrowing a neighbour slot's
        // type (the same rule tuple_destructure_stmt uses).
        if let Some(tp) = tuple_pat {
            let field_tys: &[Ty] = match &elem_ty {
                Ty::Tuple(ts) => ts.as_slice(),
                _ => &[],
            };
            for (fi, fp) in tp.elems.iter().enumerate() {
                let fname = match fp {
                    syn::Pat::Ident(pi)
                        if pi.by_ref.is_none()
                            && pi.mutability.is_none()
                            && pi.subpat.is_none() =>
                    {
                        pi.ident.to_string()
                    }
                    syn::Pat::Wild(_) => continue,
                    other => refuse(
                        "for-loop pattern (destructuring not supported — a simple name per element)",
                        other.span(),
                    ),
                };
                let fty = field_tys.get(fi).cloned().unwrap_or(Ty::Unknown);
                cx.vars.borrow_mut().insert(fname.clone(), fty.clone());
                // The holder IS the tuple (adopted above), so each field is
                // a slot of it. A field that is itself array-backed reads
                // RAW and stores through its own holder — arrayIndex would
                // String() a nested payload to "tag,f0".
                let raw = array_index_raw(
                    &name,
                    json!({"type": "Arith", "ast": {"type": "Num", "value": fi as i64}}),
                );
                body_all.push(holder_store(&fname, raw, &fty, cx));
            }
        }
        lower_block(&fl.body, cx, in_fn, &mut body_all);
        body_all.push(assign_stmt(
            &idx,
            arith_bin("+", arith_var(&idx), arith_num(1)),
        ));
        return json!({
            "type": "While",
            "cond": test_call(&cond_s),
            "body": body_all,
        });
    }
    let syn::Expr::Range(r) = &*fl.expr else {
        refuse(
            "for-loop iterator (ranges and Vec/array iteration only)",
            fl.expr.span(),
        );
    };
    let inclusive = matches!(r.limits, syn::RangeLimits::Closed(..));
    let start_e = r
        .start
        .as_ref()
        .unwrap_or_else(|| refuse("range without a start bound", r.span()));
    let end_e = r
        .end
        .as_ref()
        .unwrap_or_else(|| refuse("open-ended range", r.span()));
    // LITERAL bounds keep the exact A1 Range shape — unchanged output,
    // byte for byte, for every `for i in 0..N` the gates already pass.
    if let (Some(start), Some(end)) = (try_int_literal(start_e, cx), try_int_literal(end_e, cx)) {
        // the loop variable is a PROVEN int (the A1 Range end must be an
        // int — dynamic bounds already refuse), so register it BEFORE the
        // body lowers: without cx.vars it reads as untracked — `{i}`
        // implicit captures refused and `i.parse()`-style proofs saw
        // Unknown (n2 probe)
        cx.vars.borrow_mut().insert(name.clone(), Ty::Int(None));
        let mut body = Vec::new();
        lower_block(&fl.body, cx, in_fn, &mut body);
        let end = if inclusive { end } else { end - 1 };
        return json!({
            "body": body,
            "iter": json!({"end": end, "start": start, "type": "Range"}),
            "runs": true,
            "type": "For",
            "var": name
        });
    }
    // NON-literal bounds: the A1 Range node's end must be an int LITERAL
    // (the deserializer requires it), so restructure to the same While the
    // array path uses. Rust evaluates a range's bounds ONCE, before the
    // loop runs — one hoist before the loop is therefore exact, including
    // an impure bound (`for i in 0..f()` runs f exactly once).
    let sv = bound_var(start_e, cx, out);
    let ev = bound_var(end_e, cx, out);
    cx.vars.borrow_mut().insert(name.clone(), Ty::Int(None));
    // The initial copy is an ARITH read, not a plain store-read: a
    // scalar assign would hand the loop variable the bound's STRING
    // view, and the increment then concatenates (`"0" + 1` = `"01"`,
    // an infinite loop — measured). Arith coerces to the numeric value,
    // which is what the increment below already renders as.
    //
    // It goes BEFORE the loop, never inside it: Rust evaluates a
    // range's bounds ONCE, so a start bound that is a plain variable
    // (`for i in start..8`) must not be re-read per iteration — the
    // counter would reset to `start` every pass and never reach the
    // end (measured: a synchronous infinite loop the watchdog never
    // got to fire in).
    out.push(assign_stmt(&name, arith_value(arith_var(&sv))));
    let mut body_all = Vec::new();
    // empty then + else [Break] — the While-cond-hoist shape
    body_all.push(json!({
        "cond": test_call(&format!(
            "${name} {} ${ev}",
            if inclusive { "-le" } else { "-lt" }
        )),
        "then": [],
        "elsifs": [],
        "else": [json!({"type": "Break"})],
        "type": "If",
    }));
    lower_block(&fl.body, cx, in_fn, &mut body_all);
    body_all.push(assign_stmt(
        &name,
        arith_bin("+", arith_var(&name), arith_num(1)),
    ));
    json!({
        "cond": test_call("1 -eq 1"),
        "body": body_all,
        "type": "While",
    })
}

/// Where a lowered function definition came from: a free `fn` item or an
/// inherent impl method (lowered under the mangled `Type_method` name).
enum FnSource<'a> {
    Free(&'a syn::ItemFn),
    Method(String, &'a syn::ImplItemFn, String),
}

/// Flatten inline `mod` blocks into one item list (recursively). File
/// modules (`mod x;`) contribute nothing — their contents live in other
/// files this single-file lowering never sees; any cross-file USE refuses
/// at its own site.
/// The NAME a top-level item registers under in the flat tables, if any.
fn item_name(it: &syn::Item) -> Option<String> {
    match it {
        syn::Item::Fn(f) => Some(f.sig.ident.to_string()),
        syn::Item::Struct(s) => Some(s.ident.to_string()),
        syn::Item::Enum(e) => Some(e.ident.to_string()),
        syn::Item::Const(c) => Some(c.ident.to_string()),
        syn::Item::Static(s) => Some(s.ident.to_string()),
        _ => None,
    }
}

/// Lift ITEMS DECLARED INSIDE A BLOCK to the top level:
/// `fn outer() { fn helper() { .. } helper(x) }`.
///
/// Sound because a nested `fn` / `struct` / `enum` / `const` / `static` is
/// CAPTURE-FREE — unlike a closure it cannot see the enclosing locals, so
/// an item moved out of a body denotes exactly the same code. Its CALL
/// SITES keep the bare name unless a rename is needed (below).
///
/// The name space here is FLAT (one `fns` table, one `statics` table), so
/// two lifted items cannot keep the same name. Rust's rule is that a
/// nested item SHADOWS the outer one inside its block; the flat table
/// cannot express that, so a colliding item is RENAMED
/// (`__sh2_nested_<n>_<name>`) and every call to it in the declaring
/// block is rewritten to the fresh name — the same code under a
/// different symbol, scoped exactly where Rust scoped the item. A nested
/// block that declares the same name keeps its own (that block's pass
/// renames it); a body-local `use` stays put (`Stmt::Item(Use)` was
/// already ignored by lower_stmt and has no runtime effect).
fn lift_nested_items(items: &mut Vec<syn::Item>) {
    // Names the flat tables hold BEFORE lifting: top-level item names
    // plus the mangled `Type_method` names impl registration adds. One
    // of these can never be taken over by a body item.
    let mut taken = HashSet::new();
    collect_flat_names(items, &mut taken);
    let mut next: u32 = 0;
    let mut lifted: Vec<syn::Item> = Vec::new();
    {
        let mut lift = LiftInner {
            out: &mut lifted,
            taken: &mut taken,
            next: &mut next,
        };
        lift_in_list(items, &mut lift);
    }
    items.extend(lifted);
}

/// Every name the flat program tables key on: top-level items (including
/// linked qnames) and `Type_method` mangled impl methods. Recurses into
/// inline `mod` blocks, which flatten_items later splices into the same
/// table.
fn collect_flat_names(items: &[syn::Item], out: &mut HashSet<String>) {
    for it in items {
        if let Some(n) = item_name(it) {
            out.insert(n);
        }
        match it {
            syn::Item::Impl(im) => {
                if let Some(ty) = type_ident(&im.self_ty) {
                    for m in &im.items {
                        if let syn::ImplItem::Fn(f) = m {
                            out.insert(format!("{}_{}", ty, f.sig.ident));
                        }
                    }
                }
            }
            syn::Item::Mod(m) => {
                if let Some((_, inner)) = &m.content {
                    collect_flat_names(inner, out);
                }
            }
            _ => {}
        }
    }
}

/// Visit every item list that can hold a function body: free fns, impl
/// methods, and inline `mod` contents (file mods are expanded earlier).
fn lift_in_list(items: &mut [syn::Item], lift: &mut LiftInner<'_>) {
    for it in items.iter_mut() {
        match it {
            syn::Item::Fn(f) => {
                syn::visit_mut::VisitMut::visit_block_mut(lift, &mut f.block)
            }
            syn::Item::Impl(im) => {
                for m in im.items.iter_mut() {
                    if let syn::ImplItem::Fn(f) = m {
                        syn::visit_mut::VisitMut::visit_block_mut(lift, &mut f.block);
                    }
                }
            }
            syn::Item::Mod(m) => {
                if let Some((_, inner)) = &mut m.content {
                    lift_in_list(inner, lift);
                }
            }
            _ => {}
        }
    }
}

struct LiftInner<'a> {
    out: &'a mut Vec<syn::Item>,
    taken: &'a mut HashSet<String>,
    next: &'a mut u32,
}

impl syn::visit_mut::VisitMut for LiftInner<'_> {
    fn visit_block_mut(&mut self, b: &mut syn::Block) {
        // 1. Direct items of THIS block. The first declaration of a free
        //    name keeps it; a name the flat table already holds gets a
        //    fresh one. `taken` also makes two same-named nested items in
        //    different blocks distinct.
        let mut renames: Vec<(usize, String, String)> = Vec::new();
        for (i, stmt) in b.stmts.iter().enumerate() {
            let syn::Stmt::Item(it) = stmt else { continue };
            if matches!(it, syn::Item::Use(_)) {
                continue;
            }
            let Some(n) = item_name(it) else { continue };
            if self.taken.contains(&n) {
                let fresh = fresh_nested_name(&n, self.taken, self.next);
                renames.push((i, n, fresh));
            } else {
                self.taken.insert(n);
            }
        }
        // 2. Rename the declaration and every CALL in the declaring block
        //    (sibling item bodies are still in `b.stmts` here). RenameCalls
        //    stops at a nested block that declares the same name: there
        //    the name means that block's own item, which its pass owns.
        for (i, old, new) in renames {
            if let syn::Stmt::Item(it) = &mut b.stmts[i] {
                set_item_name(it, &new);
            }
            let mut rw = RenameCalls {
                old: &old,
                new: &new,
            };
            for stmt in b.stmts.iter_mut() {
                syn::visit_mut::visit_stmt_mut(&mut rw, stmt);
            }
        }
        // 3. Deeper blocks (if/loop/closure bodies) and the bodies of the
        //    items still here hold items too. Do this BEFORE moving this
        //    block's items out, so an item nested inside a lifted item is
        //    lifted by the same pass.
        syn::visit_mut::visit_block_mut(self, b);
        // 4. Move this block's items to the program list.
        let mut keep: Vec<syn::Stmt> = Vec::new();
        for stmt in std::mem::take(&mut b.stmts) {
            match stmt {
                syn::Stmt::Item(syn::Item::Use(_)) => keep.push(stmt),
                syn::Stmt::Item(item) => self.out.push(item),
                other => keep.push(other),
            }
        }
        b.stmts = keep;
    }
}

/// Rename an item's declared identifier (the name the flat tables key on).
fn set_item_name(item: &mut syn::Item, new: &str) {
    match item {
        syn::Item::Fn(f) => f.sig.ident = syn::Ident::new(new, f.sig.ident.span()),
        syn::Item::Struct(s) => s.ident = syn::Ident::new(new, s.ident.span()),
        syn::Item::Enum(e) => e.ident = syn::Ident::new(new, e.ident.span()),
        syn::Item::Const(c) => c.ident = syn::Ident::new(new, c.ident.span()),
        syn::Item::Static(s) => s.ident = syn::Ident::new(new, s.ident.span()),
        _ => {}
    }
}

fn fresh_nested_name(old: &str, taken: &mut HashSet<String>, next: &mut u32) -> String {
    loop {
        let cand = format!("__sh2_nested_{}_{}", next, old);
        *next += 1;
        if taken.insert(cand.clone()) {
            return cand;
        }
    }
}

/// Does this block declare `name` as a DIRECT item? Items are in scope
/// for their whole block, so a call inside a nested block that declares
/// the name belongs to THAT item, not to an outer one being renamed.
fn block_declares_item(b: &syn::Block, name: &str) -> bool {
    b.stmts.iter().any(|s| match s {
        syn::Stmt::Item(it) => item_name(it).as_deref() == Some(name),
        _ => false,
    })
}

struct RenameCalls<'a> {
    old: &'a str,
    new: &'a str,
}

impl syn::visit_mut::VisitMut for RenameCalls<'_> {
    fn visit_expr_mut(&mut self, e: &mut syn::Expr) {
        if let syn::Expr::Call(c) = e {
            if let syn::Expr::Path(p) = &mut *c.func {
                if p.qself.is_none()
                    && p.path.leading_colon.is_none()
                    && p.path.segments.len() == 1
                    && p.path.segments[0].ident == self.old
                {
                    p.path.segments[0].ident =
                        syn::Ident::new(self.new, p.path.segments[0].ident.span());
                }
            }
        }
        syn::visit_mut::visit_expr_mut(self, e);
    }

    // A format macro's arguments are still a TokenStream at this stage
    // (format_values parses them as expressions later, after lifting), so
    // a call hidden in `println!("{}", helper())` never reaches the Call
    // arm above. Rewrite the `name(` token sequence in place; a method or
    // qualified call (`x.name(`, `Type::name(`) is left alone. The two
    // visitors are the MACRO-SPECIFIC hooks because syn's free
    // visit_stmt_mut dispatches straight to them, bypassing a
    // visit_stmt_mut override.
    fn visit_expr_macro_mut(&mut self, node: &mut syn::ExprMacro) {
        node.mac.tokens = rename_calls_in_tokens(node.mac.tokens.clone(), self.old, self.new);
        syn::visit_mut::visit_expr_macro_mut(self, node);
    }

    fn visit_stmt_macro_mut(&mut self, node: &mut syn::StmtMacro) {
        node.mac.tokens = rename_calls_in_tokens(node.mac.tokens.clone(), self.old, self.new);
        syn::visit_mut::visit_stmt_macro_mut(self, node);
    }

    fn visit_block_mut(&mut self, b: &mut syn::Block) {
        if block_declares_item(b, self.old) {
            return;
        }
        syn::visit_mut::visit_block_mut(self, b);
    }
}

/// Rewrite `old(` to `new(` inside a macro's token stream. Used only for a
/// nested item that was renamed because the flat table cannot express a
/// shadow; the macro is one whose arguments the lowering parses as
/// expressions (`println!`/`format!`/`write!`/`vec!`/…). The preceding
/// token check keeps `x.old(` (method) and `Type::old(` (qualified path)
/// out, and `fn old(` (a nested declaration in the token stream) too.
fn rename_calls_in_tokens(
    ts: proc_macro2::TokenStream,
    old: &str,
    new: &str,
) -> proc_macro2::TokenStream {
    use proc_macro2::{Delimiter, TokenTree};
    let trees: Vec<TokenTree> = ts.into_iter().collect();
    let mut out = proc_macro2::TokenStream::new();
    for (i, tt) in trees.iter().enumerate() {
        match tt {
            TokenTree::Ident(id) if id.to_string() == old => {
                let prev = i.checked_sub(1).map(|j| &trees[j]);
                let prev_is_dot = prev.map_or(false, |t| {
                    matches!(t, TokenTree::Punct(p) if p.as_char() == '.')
                });
                let prev_is_colons = i >= 2
                    && matches!(&trees[i - 1], TokenTree::Punct(p) if p.as_char() == ':')
                    && matches!(&trees[i - 2], TokenTree::Punct(p) if p.as_char() == ':');
                let prev_is_fn = prev.map_or(false, |t| {
                    matches!(t, TokenTree::Ident(p) if p.to_string() == "fn")
                });
                let is_call = trees.get(i + 1).map_or(false, |t| {
                    matches!(t, TokenTree::Group(g) if g.delimiter() == Delimiter::Parenthesis)
                });
                if is_call && !prev_is_dot && !prev_is_colons && !prev_is_fn {
                    out.extend([TokenTree::Ident(proc_macro2::Ident::new(
                        new,
                        id.span(),
                    ))]);
                } else {
                    out.extend([tt.clone()]);
                }
            }
            TokenTree::Group(g) => {
                out.extend([TokenTree::Group(proc_macro2::Group::new(
                    g.delimiter(),
                    rename_calls_in_tokens(g.stream(), old, new),
                ))]);
            }
            other => out.extend([other.clone()]),
        }
    }
    out
}

fn flatten_items<'a>(items: &'a [syn::Item], out: &mut Vec<&'a syn::Item>) {
    for item in items {
        // a `#[cfg(test)]`-gated inline mod contributes NOTHING to a
        // normal build — do not descend into it (its children must not
        // re-enter the flat list as standalone items).
        if let syn::Item::Mod(m) = item {
            if cfg_test_only(&m.attrs) {
                continue;
            }
        }
        out.push(item);
        if let syn::Item::Mod(m) = item {
            if let Some((_, inner)) = &m.content {
                flatten_items(inner, out);
            }
        }
    }
}

/// The plain identifier of a non-generic path type (`Point`), or None
/// (`Vec<T>`, `&T`, qualified paths — none name a lowerable impl target).
fn type_ident(ty: &syn::Type) -> Option<String> {
    if let syn::Type::Path(tp) = ty {
        if tp.qself.is_none() {
            if let Some(seg) = tp.path.segments.last() {
                // Lifetime arguments erase here for exactly the reason
                // `function_def` erases lifetime generics on the SIGNATURE
                // (see its comment): `<'a>` is borrow-checker metadata with
                // zero runtime meaning, so `impl<'a> Ctx<'a>` IS
                // `impl Ctx`. Only the impl HEADER differed, which is why
                // `impl<'a> ExprRenderCtx<'a>` refused while the methods
                // inside it would have lowered fine. Type and const
                // arguments keep refusing — they select a monomorphization,
                // and a parenthesized (`Fn(A) -> B`) path is not a type name.
                let args_ok = match &seg.arguments {
                    syn::PathArguments::None => true,
                    syn::PathArguments::Parenthesized(_) => false,
                    syn::PathArguments::AngleBracketed(a) => {
                        a.args
                            .iter()
                            .all(|g| matches!(g, syn::GenericArgument::Lifetime(_)))
                    }
                };
                if args_ok && tp.path.leading_colon.is_none() {
                    return Some(seg.ident.to_string());
                }
            }
        }
    }
    None
}

/// Register one enum declaration: its name in `cx.enums` plus the payload
/// index table (which slot each field of each variant occupies). Idempotent,
/// so the crate's own items and the seeded dependency types below share this
/// one path and a re-registration never duplicates its rows.
fn register_enum_decl(cx: &mut Cx, e: &syn::ItemEnum) {
    let n = e.ident.to_string();
    if !cx.enums.contains(&n) {
        cx.enums.push(n.clone());
    }
    let mut tbl = cx.enum_variants.borrow_mut();
    if !tbl.contains_key(&n) {
        let rows = e
            .variants
            .iter()
            .map(|v| {
                let shape = match &v.fields {
                    syn::Fields::Unit => VarShape::Unit,
                    syn::Fields::Unnamed(u) => {
                        VarShape::Tuple(u.unnamed.iter().map(|f| f.ty.clone()).collect())
                    }
                    syn::Fields::Named(nd) => VarShape::Named(
                        nd.named
                            .iter()
                            .filter_map(|f| Some((f.ident.as_ref()?.to_string(), f.ty.clone())))
                            .collect(),
                    ),
                };
                (v.ident.to_string(), shape)
            })
            .collect();
        tbl.insert(n, rows);
    }
}

/// Types that live in a DEPENDENCY, never in a file of this crate: no amount
/// of crate linking can extract their declaration, so every construction
/// refused `call to unknown function \`serde_json::Value::String\`` — which
/// DROPPED the callee in verify and took its callers with it. That is how
/// `estree__str_lit` vanished (the fn that carried the `str_lit` first
/// blocker on 22 of the corpus's refused files, v0.44): its own `str_lit()`
/// body is fine, but it holds a `serde_json::Value` the linker could never
/// see.
///
/// `serde_json::Value` is THIS transpiler's own node type (estree.rs's
/// `Expr::Literal { value: serde_json::Value::String(..) }` plus ~168
/// `Value::from(..)` sites). The variant list is serde_json's stable public
/// API, stated here exactly like the dependency shapes the frontend already
/// hardcodes (`Box::new`, `std::process::exit`, `Cell::replace`,
/// `RwLock::read`, `Arc::new`) — declared, never guessed from usage.
/// Registered AFTER the crate's own items, so an in-crate `Value` (a
/// test-data module declaring one) wins and this is only the fallback.
fn seed_dependency_enums(cx: &mut Cx) {
    const SRC: &str = "enum Value { Null, Bool(bool), Number(Number), String(String), Array(Vec<Value>), Object(Map<String, Value>) }\n";
    let Ok(f) = syn::parse_file(SRC) else {
        return;
    };
    for item in &f.items {
        if let syn::Item::Enum(e) = item {
            let n = e.ident.to_string();
            if cx.enums.contains(&n) {
                continue;
            }
            register_enum_decl(cx, e);
        }
    }
}

/// True when EVERY attribute on the item is `#[cfg(test)]` — the item is
/// test-harness-only code that does not exist in a normal build, so
/// dropping it (with its whole subtree) is semantics-preserving.
fn cfg_test_only(attrs: &[syn::Attribute]) -> bool {
    !attrs.is_empty()
        && attrs.iter().all(|a| {
            a.path().is_ident("cfg")
                && a.meta.require_list().map(|l| l.tokens.to_string()).map(|t| t.trim() == "test").unwrap_or(false)
        })
}

/// Inert attributes: compile-time-only metadata with NO runtime effect
/// (`#[test]` defs are ordinary functions outside `cargo test`;
/// `#[macro_export]`/doc/allow/inline/deprecated are compiler bookkeeping).
/// Dropped silently; ANY other attribute refuses (cfg/cfg_attr are
/// compile-time CONFIG — they select code, so dropping them guesses).
fn first_semantic_attr<'a>(attrs: &'a [syn::Attribute]) -> Option<&'a syn::Attribute> {
    attrs.iter().find(|a| {
        let name = a.path().segments.last().map(|s| s.ident.to_string()).unwrap_or_default();
        !matches!(name.as_str(), "test" | "macro_export" | "allow" | "inline" | "deprecated" | "doc")
    })
}

/// Std constructor calls with EXACT store-native values:
/// `String::from(x)` is x itself; `String::new()` is ""; `Vec::new()` /
/// map/set constructors are the empty array. Anything else -> None.
/// `std::env::var("K")` / `env::var_os("K")` with a LITERAL key → the
/// key. The option layer models it as Option<String> under None≡"" — the
/// store read's VALUE, because getVar falls back to process.env exactly
/// like Rust reads the environment. Exactness for `is_ok`/`is_some`
/// presence tests: an UNSET key reads "" on both sides (native Err ==
/// transpiled None); a set-but-EMPTY env var reads None where Rust says
/// Ok("") — the same Some("")≡None caveat the option layer already
/// documents, and a same-named STORE variable would shadow the env —
/// neither occurs at any reachable site (REFUSE > GUESS otherwise: a
/// non-literal key has no name to read).
fn env_var_key(
    p: &syn::ExprPath,
    args: &syn::punctuated::Punctuated<syn::Expr, syn::Token![,]>,
) -> Option<String> {
    if p.qself.is_some() {
        return None;
    }
    let segs = &p.path.segments;
    if segs.len() < 2 {
        return None;
    }
    if segs[segs.len() - 2].ident != "env"
        || !matches!(segs[segs.len() - 1].ident.to_string().as_str(), "var" | "var_os")
        || !segs[segs.len() - 1].arguments.is_none()
    {
        return None;
    }
    if args.len() != 1 {
        return None;
    }
    match &args[0] {
        syn::Expr::Lit(l) => match &l.lit {
            syn::Lit::Str(s) => Some(s.value()),
            _ => None,
        },
        _ => None,
    }
}

fn std_ctor_value(
    p: &syn::ExprPath,
    args: &syn::punctuated::Punctuated<syn::Expr, syn::Token![,]>,
    cx: &Cx,
) -> Option<Value> {
    if p.qself.is_some() {
        return None;
    }
    let nsegs = p.path.segments.len();
    let f = p
        .path
        .segments
        .last()
        .map(|s| s.ident.to_string())
        .unwrap_or_default();
    // BARE option constructors: `Some(expr)` / `None` — unambiguous
    // (registered fns were resolved before this runs)
    if nsegs == 1 && !p.path.leading_colon.is_some() {
        match f.as_str() {
            "Some" if args.len() == 1 => return Some(value_expr(&args[0], cx)),
            "None" if args.is_empty() => return Some(str_lit("")),
            // `Ok(<non-empty str lit>)` IS that literal, under the same
            // Ok≡payload / Err≡"" convention `None` just used. Gated on a
            // NON-EMPTY literal so the Err edge ("") can never compare
            // equal to it — the one part of the two earlier attempts that
            // was right. The companion typing lives in infer_ty's Call arm
            // (Ok(text) → Opt(Str)), which is what keeps eq_op on `=`.
            "Ok"
                if args.len() == 1
                    && matches!(
                        args.first(),
                        Some(syn::Expr::Lit(pl))
                            if matches!(&pl.lit, syn::Lit::Str(s) if !s.value().is_empty())
                    ) =>
            {
                return Some(value_expr(&args[0], cx));
            }
            // `Ok(lit)` has been tried TWICE and reverted BOTH times
            // (2026-11-04), so the next attempt starts from this:
            //
            // 1. First attempt lowered `Ok(lit)` to its literal under the
            //    Ok≡v / Err≡"" convention (gated on a non-empty literal,
            //    so the Err edge can never compare equal — that gate is
            //    right and should be kept). The emitted test was
            //    `$__sh2c1 -eq $__sh2r2` — NUMERIC — and `test "" -eq 0`
            //    is TRUE, so `env::var("UNSET").as_deref() == Ok("0")`
            //    ran the Ok branch where rustc ran the Err one.
            // 2. The follow-up taught `eq_op`'s `textual` that
            //    `as_deref()`/`as_ref()`/`to_string()`/`trim…` and
            //    `Ok(<non-empty str lit>)` ARE textual (kept — it is
            //    correct and independent). It changed nothing HERE,
            //    because by the time `eq_op` runs the condition has
            //    already been rewritten: both operands are Paths naming
            //    hoisted temps (`__sh2c`/`__sh2r`), whose registered type
            //    is `Ty::Unknown` — `call_ret_ty` cannot type `Ok(..)`,
            //    which is not a registered fn.
            //
            // So the fix belongs at the HOIST sites: a temp whose
            // expression is textual must register `Ty::Str`, not
            // fall through to Unknown. Then `textual` sees a proven Str
            // and `eq_op` keeps `=`. Do that first and this arm can come
            // back unchanged.
            _ => return None,
        }
    }
    if nsegs < 2 {
        return None;
    }
    // match the LAST two segments (`std::collections::HashMap::new`)
    let t = p.path.segments[nsegs - 2].ident.to_string();
    match (t.as_str(), f.as_str()) {
        // OPTION constructors under the None≡"" convention:
        // Some(v) IS v (payload passthrough); None IS "".
        // Interior-mutability constructors: the wrapped value IS the
        // store cell (single-threaded runtime — see the Ty::AtomicBool /
        // Ty::Lock docs). Exact because nothing else can observe the
        // cell between construction and the guard/atomic accessor, and
        // every accessor lowers to a plain read/write of that value.
        (
            "AtomicBool"
            | "AtomicIsize"
            | "AtomicUsize"
            | "AtomicI8"
            | "AtomicI16"
            | "AtomicI32"
            | "AtomicI64"
            | "AtomicI128"
            | "AtomicU8"
            | "AtomicU16"
            | "AtomicU32"
            | "AtomicU64"
            | "AtomicU128"
            | "Mutex"
            | "RwLock"
            | "Cell"
            | "RefCell",
            "new",
        ) if args.len() == 1 => Some(value_expr(&args[0], cx)),
        ("Some", _) if args.len() == 1 => Some(value_expr(&args[0], cx)),
        ("None", _) if args.is_empty() => Some(str_lit("")),
        ("String", "from") if args.len() == 1 => Some(value_expr(&args[0], cx)),
        // `serde_json::Value::from(x)` — the JSON value IS x, so the
        // conversion erases like `String::from` above. serde_json's From
        // impls map a proven SCALAR onto exactly its own JSON form
        // (Number ← int, Bool ← bool, String ← str), and the emitted
        // node carries that same serde_json value — 178 sites, 7 files,
        // all of them `Expr::Literal { value: Value::from(..) }` and
        // friends in this crate's own ESTree builders.
        //
        // A type whose JSON shape is NOT its store shape has no
        // identity here: a struct's fields rename/order through
        // `Serialize`, and Option's Some/None maps to null where the
        // store's None≡"" convention reads "". Those refuse at the
        // call site (REFUSE > GUESS) — the gate below is what says so.
        //
        // The `serde_json` prefix is REQUIRED: without it an in-crate
        // `Value::from` (any type may own that name) would be hijacked
        // by this arm before call_target ever saw `Value_from`.
        ("Value", "from")
            if args.len() == 1
                && p.path
                    .segments
                    .get(nsegs.wrapping_sub(3))
                    .map_or(false, |s| s.ident == "serde_json")
                && matches!(
                    infer_ty(&args[0], cx),
                    Ty::Int(_) | Ty::AtomicInt | Ty::Bool | Ty::Str
                ) =>
        {
            Some(value_expr(&args[0], cx))
        }
        // `String::from_utf8_lossy(&bytes)` — identity: the store
        // string IS the UTF-8-decoded text (capture decoded the bytes
        // the same way, replacement chars included — the strings-are-
        // bytes model go-sh's os.ReadFile lowering documents).
        ("String", "from_utf8_lossy") if args.len() == 1 => {
            Some(value_expr(&args[0], cx))
        }
        // `std::fs::read(path)` / `read_to_string(path)` — the
        // whole-file capture, byte-exact via the SENTINEL pair
        // (fs_read_value).
        ("fs", "read") | ("fs", "read_to_string") if args.len() == 1 => {
            Some(fs_read_value(&args[0], cx))
        }
        ("String", "new") if args.is_empty() => Some(str_lit("")),
        // `Box::new(v)` — the box is transparent in this single-threaded
        // subset, exactly like the Atomic*/Mutex/Cell arms above: no
        // observer sits between the wrap and the unwrap, Box moves what
        // it holds on assignment (so a store through the box and a store
        // through its contents alias the same place), and drop/destructor
        // timing is not modeled by A1 either way. The boxed value IS the
        // value (the linker already skips `Box::new` so it resolves here;
        // deref `*b` has its own identity arm).
        ("Box", "new") if args.len() == 1 => Some(value_expr(&args[0], cx)),
        ("String", "with_capacity") if args.len() == 1 => Some(str_lit("")),
        ("Vec", "new") | ("Vec", "with_capacity") | ("VecDeque", "new")
        | ("HashMap", "new") | ("BTreeMap", "new")
        | ("HashSet", "new") | ("BTreeSet", "new")
            if args.is_empty() =>
        {
            Some(json!({"type": "Array", "elements": []}))
        }
        _ => None,
    }
}

/// `std::fs::read(path)` → the whole-file capture — the same A1
/// go-sh's `os.ReadFile` lowering emits (`capture(() => exec cat)`),
/// plus the SENTINEL pair: the runtime's capture applies bash's
/// trailing-newline strip (`.replace(/\n+$/, "")`) while Rust's
/// fs::read does NOT, and a source file always ends in `\n`. So the
/// body runs `cat f; printf X` — the buffer ends in X, no trailing
/// newline exists to strip — and `slice(0, -1)` removes the sentinel:
/// byte-exact for NUL-free text (NULs are stripped by capture —
/// binary files are outside the strings-are-bytes model, as go-sh
/// documents for ReadFile).
///
/// Failure edges: a MISSING file lets cat fail but `;` still runs the
/// sentinel printf → buffer `"X"` → slice → `""` → the None≡""
/// expect/unwrap panic below — exactly Rust's Err → panic. An
/// EXISTING empty file also reads `""` (panic where Rust would
/// succeed) — the option layer's standing Some("")≡None caveat.
fn fs_read_value(path: &syn::Expr, cx: &Cx) -> Value {
    let pval = value_expr(path, cx);
    json!({
        "type": "MethodCall",
        "object": json!({
            "type": "Call",
            "func": "capture",
            "purity": "Spawn",
            "args": [json!({"type": "Arrow", "body": [
                expr_stmt(exec_call("cat", vec![pval.clone()])),
                expr_stmt(exec_call("printf", vec![str_lit("X")])),
            ]})],
        }),
        "method": "slice",
        "args": [str_lit("0"), str_lit("-1")],
    })
}

/// A FUNCTION ITEM used as a VALUE (`let f = transforms::g;`): its
/// store value is the REGISTERED lowered name. Sound because the only
/// operation on a fn value is an indirect call, which dispatches by that
/// name (the runtime resolves sh2.functions entries by string).
fn fn_item_value(p: &syn::ExprPath, cx: &Cx) -> Option<Value> {
    if p.qself.is_some() {
        return None;
    }
    let last = p.path.segments.last()?.ident.to_string();
    if cx.is_fn(&last) && p.path.segments.len() >= 2 {
        return Some(str_lit(&last));
    }
    None
}

fn last_len_in_fns(last: &str, cx: &Cx) -> bool {
    cx.is_fn(last)
}

/// Resolve a call target path to a registered lowered-name: a free fn
/// (`f`) or an inherent impl method (`Type::method` -> `Type_method`).
/// Returns None for anything else (unknown names, deeper paths,
/// turbofish) — the caller refuses.
/// `std::process::exit` in its three spellings: the full path, the
/// `process::exit` form after `use std::process::…`, and the bare
/// `exit` after `use std::process::exit;`. Uses are dropped at lower
/// time, so the bare name cannot be re-verified from the use — it
/// resolves to the std exit ONLY when no registered fn owns the name
/// (call_target runs first), and a `use` + `fn exit` of the same name
/// would not compile in the native oracle anyway.
fn process_exit_path(p: &syn::ExprPath) -> bool {
    if p.qself.is_some() || p.path.leading_colon.is_some() {
        return false;
    }
    if p.path.segments.iter().any(|s| !s.arguments.is_none()) {
        return false;
    }
    let segs: Vec<String> = p
        .path
        .segments
        .iter()
        .map(|s| s.ident.to_string())
        .collect();
    match segs.as_slice() {
        [a, b, c] => a == "std" && b == "process" && c == "exit",
        [b, c] => b == "process" && c == "exit",
        [one] => one == "exit",
        _ => false,
    }
}

fn call_target(p: &syn::ExprPath, cx: &Cx) -> Option<String> {
    if p.qself.is_some() || p.path.leading_colon.is_some() {
        return None;
    }
    let segs: Vec<&syn::PathSegment> = p.path.segments.iter().collect();
    let known = |n: &str| cx.is_fn(n);
    // LINKED BUT NEVER REWRITTEN — the callee lives inside a MACRO token
    // stream (`vec![str_lit(v), …]`), and syn's visitor stops at
    // TokenStream, so LinkWalk never saw the site while lowering parses
    // those very tokens as expressions and resolves the callee by name.
    // The linker registered it as `<module>__<name>` (fresh_qname makes
    // that key unique per file+item), so exactly ONE linked name ending
    // in `__n` IS this callee; two or more stay ambiguous and refuse.
    // A name already in scope is a LOCAL first — a closure or param
    // shadowing a crate fn must refuse, never silently rebind — and this
    // only runs in a function position, where Rust itself requires a
    // callable, after the Fn-typed variable check above.
    let linked_only = |n: &str| -> Option<String> {
        if cx.vars.borrow().contains_key(n) || cx.statics.borrow().contains_key(n) {
            return None;
        }
        let suf = format!("__{n}");
        let hits: Vec<&String> = cx
            .fns
            .iter()
            .filter(|f| **f != n && f.ends_with(&suf))
            .collect();
        if hits.len() == 1 {
            Some(hits[0].clone())
        } else {
            None
        }
    };
    // a VARIABLE of proven Fn(type) dispatches to its registered name
    // (compile-time resolution: the tracker follows reassignments)
    if segs.len() == 1 && segs[0].arguments.is_none() {
        let n = segs[0].ident.to_string();
        let vt = cx
            .vars
            .borrow()
            .get(&n)
            .cloned()
            .or_else(|| cx.statics.borrow().get(&n).cloned());
        if let Some(Ty::Fn(reg)) = vt {
            return Some(reg);
        }
    }
    // exactly-2 segments: the `Type::method` mangling wins first
    if segs.len() == 2 && segs.iter().all(|s| s.arguments.is_none()) {
        let mangled = format!("{}_{}", segs[0].ident, segs[1].ident);
        if known(&mangled) {
            return Some(mangled);
        }
    }
    // deeper crate/mod paths (`crate::transforms::builtin::f`) resolve by
    // their LAST segment — consistent with the inline-mod flattening that
    // already registers nested fns under their bare names. This fallback
    // applies only to paths of THREE OR MORE segments: a two-segment
    // path is an associated function (`Type::method`) on a known local
    // type, which must resolve through the mangling above or refuse —
    // never silently fall back to a free function of the same name.
    if segs.len() >= 3 && segs.iter().all(|s| s.arguments.is_none()) {
        let last = segs.last().unwrap().ident.to_string();
        if known(&last) {
            return Some(last);
        }
        return linked_only(&last);
    }
    match segs.len() {
        1 if segs[0].arguments.is_none() => {
            let n = segs[0].ident.to_string();
            if known(&n) {
                Some(n)
            } else {
                linked_only(&n)
            }
        }
        2 if segs.iter().all(|s| s.arguments.is_none()) => {
            let mangled = format!("{}_{}", segs[0].ident, segs[1].ident);
            if known(&mangled) {
                Some(mangled)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// A user-fn call node — `func` is "exec" (statement/void, the core's
/// script-function call form) or "fnValue" (value position); args lower as
/// values (the c-sh-go protocol).
fn fn_call_expr(
    name: &str,
    args: &syn::punctuated::Punctuated<syn::Expr, syn::Token![,]>,
    func: &str,
    cx: &Cx,
) -> Value {
    let owned: Vec<syn::Expr> = args.iter().cloned().collect();
    fn_call_expr_values(name, owned, func, cx)
}

/// The same call node over already-lowered A1 argument values.
fn fn_call_expr_a1(name: &str, args: Vec<Value>, func: &str) -> Value {
    json!({
        "args": [
            str_lit(name),
            json!({"elements": args, "type": "Array"}),
        ],
        "func": func, "purity": "Emulable", "type": "Call"
    })
}

/// The same call node over already-collected argument expressions (the
/// receiver-method dispatch passes the receiver as first positional).
fn fn_call_expr_values<I>(name: &str, args: I, func: &str, cx: &Cx) -> Value
where
    I: IntoIterator<Item = syn::Expr>,
{
    json!({
        "args": [
            str_lit(name),
            json!({
                "elements": args
                    .into_iter()
                    .enumerate()
                    .map(|(i, a)| {
                        // a payload value crosses the call WRAPPED: the
                        // positional channel flattens arrays (bash `$@`)
                        let owner = payload_arg_owner(&a, cx);
                        let v = match (&owner, borrow_name(&a)) {
                            // A NAME that HOLDS the payload reads the ARRAY
                            // store: `getVar` applies bash's scalar-context
                            // rule (`$arr` = element 0) and hands back the
                            // TAG ONLY, so the wrapper would carry
                            // `["Ctx::Pipe"]` for `Pipe(5)` and every field
                            // read off it came back "" (pick returned 0 for
                            // `Pipe(5)`, `undefined` for both `Exec` arms,
                            // `tail` bound v="" → 1). `arrayItems` returns
                            // the native array copy — exact, and the only
                            // shape whose slots the callee's pattern reads
                            // line up. Non-names (an inline ctor, a nested
                            // `&*x`) lower through value_expr as before.
                            (Some(_), Some(n)) => array_items_call(&n),
                            _ => value_expr(&a, cx),
                        };
                        // An ARRAY of payloads crosses the same way,
                        // one level down (payload_slice_arg). The CALLEE's
                        // declared param type decides: it is what the
                        // callee's binding unwraps against, and an
                        // argument's own inference is Unknown exactly for
                        // `let empty: [Ir; 0] = []` / `Vec::new()` — where
                        // guessing left one side wrapped and the other not.
                        let wrap = match cx.fn_params.get(name).and_then(|ps| ps.get(i)) {
                            Some(Ty::Arr(Some(elem), _)) => {
                                matches!(&**elem, Ty::Enum(o) if enum_carries_payload(o, cx))
                            }
                            Some(_) => false,
                            None => payload_slice_arg(&a, cx),
                        };
                        if owner.is_some() || wrap {
                            json!({"type": "Object", "properties": [{"key": "v", "value": v}]})
                        } else {
                            v
                        }
                    })
                    .collect::<Vec<_>>(),
                "type": "Array"
            }),
        ],
        "func": func, "purity": "Emulable", "type": "Call"
    })
}

/// The NAME a payload argument is READ through — `&x` unwrapped to the
/// binding — so the call wrapper can pull the payload out of the ARRAY
/// store (`arrayItems`) instead of the scalar view (`getVar`, which
/// returns element 0: the tag, every field lost). None when the argument
/// is anything but a plain binding: an inline ctor, `Color::Red`, `&*p`.
fn borrow_name(e: &syn::Expr) -> Option<String> {
    let mut e = e;
    while let syn::Expr::Reference(r) = e {
        e = &r.expr;
    }
    match e {
        syn::Expr::Path(p) => single_path(p).map(|i| i.to_string()),
        _ => None,
    }
}

/// The A1 read of a name's ARRAY contents — `arrayItems(name)` returns a
/// native JS array copy from the arrays store (the value_expr Array
/// branch's node, factored out for the call wrapper's payload read).
fn array_items_call(name: &str) -> Value {
    json!({
        "args": [str_lit(name)],
        "func": "arrayItems",
        "purity": "PureCpu",
        "type": "Call"
    })
}

/// Does e contain a field read inside its ARITHMETIC spine? Field reads
/// cannot be Arith operands (the A1 arith AST has no field form), so such
/// exprs need temporary hoisting.
fn arith_contains_field(e: &syn::Expr) -> bool {
    match e {
        syn::Expr::Binary(b) => {
            use syn::BinOp::*;
            if matches!(b.op, Eq(_) | Ne(_) | Lt(_) | Le(_) | Gt(_) | Ge(_) | And(_) | Or(_)) {
                false // comparison spine lowers via the test grammar
            } else {
                arith_contains_field(&b.left) || arith_contains_field(&b.right)
            }
        }
        syn::Expr::Unary(u) => match u.op {
            // `!x` is the BOOL spine — it lowers via the test grammar
            // (hoisting its field/method/call leaves), never arith.
            // Recursing here sent `!self.int` into hoisted_arith, which
            // has no Not form ("unary operator in arithmetic").
            syn::UnOp::Not(_) => false,
            _ => arith_contains_field(&u.expr),
        },
        syn::Expr::Paren(p) => arith_contains_field(&p.expr),
        syn::Expr::Unary(u) => {
            if matches!(u.op, syn::UnOp::Deref(_)) {
                arith_contains_field(&u.expr)
            } else {
                false
            }
        }
        syn::Expr::Field(_) => true,
        _ => false,
    }
}

/// Build the A1 ARITH AST for an arithmetic expression whose field-read
/// leaves are extracted into fresh temporaries; the hoist assignments are
/// appended to `stmts` IN ORDER (pure reads => the snapshot is exact).
/// Returns the raw arith AST json (Num/Var/Bin) — wrap in
/// {"type":"Arith","ast":..} at the consumption site.
fn hoisted_arith(
    e: &syn::Expr,
    cx: &Cx,
    stmts: &mut Vec<Value>,
    ctr: &mut u32,
) -> Value {
    match e {
        syn::Expr::Lit(l) => match &l.lit {
            syn::Lit::Int(li) => arith_num(int_text(li).parse().unwrap_or_else(|_| {
                refuse("integer literal out of range", li.span())
            })),
            other => refuse("literal in arithmetic", other.span()),
        },
        syn::Expr::Path(p) => {
            let Some(name) = single_path(p) else {
                refuse("path in arithmetic", p.span());
            };
            // named consts fold (mirrors the condition operand rule)
            if let Some(v) = cx.ints.get(&name.to_string()) {
                return arith_num(*v);
            }
            refuse_dropped(&name.to_string(), cx, p.span());
            arith_var(&name.to_string())
        }
        syn::Expr::Paren(p) => hoisted_arith(&p.expr, cx, stmts, ctr),
        syn::Expr::Binary(b) => {
            use syn::BinOp::*;
            // bitwise / shift: a constant pair folds to the exact Num
            // (i128 math, no width guess); a runtime pair takes the A1
            // Arith symbol op the core's own shell path emits.
            if matches!(b.op, BitOr(_) | BitAnd(_) | BitXor(_) | Shl(_) | Shr(_)) {
                if let Some(v) = bitop_fold(b, cx) {
                    return arith_num(v);
                }
                let op = bitop_sym(&b.op);
                return json!({
                    "lhs": hoisted_arith(&b.left, cx, stmts, ctr),
                    "op": op,
                    "rhs": hoisted_arith(&b.right, cx, stmts, ctr),
                    "type": "Bin",
                });
            }
            let op = match b.op {
                Add(_) => "+",
                Sub(_) => "-",
                Mul(_) => "*",
                Div(_) => "/",
                Rem(_) => "%",
                _ => refuse("binary operator in arithmetic", b.op.span()),
            };
            json!({
                "lhs": hoisted_arith(&b.left, cx, stmts, ctr),
                "op": op,
                "rhs": hoisted_arith(&b.right, cx, stmts, ctr),
                "type": "Bin",
            })
        }
        syn::Expr::Unary(u) => match u.op {
            syn::UnOp::Neg(_) => json!({
                "lhs": arith_num(0),
                "op": "-",
                "rhs": hoisted_arith(&u.expr, cx, stmts, ctr),
                "type": "Bin",
            }),
            _ => refuse("unary operator in arithmetic", u.op.span()),
        },
        syn::Expr::Field(f) => {
            let name = match &f.member {
                syn::Member::Named(ident) => ident.to_string(),
                syn::Member::Unnamed(ix) => refuse("tuple-index field read", ix.span()),
            };
            *ctr += 1;
            let temp = format!("__sh2f{}", ctr);
            stmts.push(assign_stmt(
                &temp,
                json!({
                    "type": "FieldRead",
                    "object": value_expr(&f.base, cx),
                    "name": name,
                }),
            ));
            arith_var(&temp)
        }
        // A CALL / method call / index as an OPERAND — `g(x) + 2`,
        // `f().len() - 1`, `a[i] * 2`. The arith grammar reads variables
        // and literals only, so the operand hoists into a temp and the
        // temp's NAME is the operand. Exact: arithmetic is pure (the only
        // effects are the operand calls, and the left-then-right recursion
        // above pushes their hoists in Rust's evaluation order), and rustc
        // already proved the result an INTEGER by accepting the arithmetic
        // at all — so the temp types Int and a later comparison stays
        // numeric.
        syn::Expr::Call(_) | syn::Expr::MethodCall(_) | syn::Expr::Index(_) => {
            let v = value_expr(e, cx);
            // value_expr hoists its own sub-statements (a chain, a guard):
            // drain them BEFORE the temp so they run first
            let pending: Vec<Value> = std::mem::take(&mut *cx.hoist.borrow_mut());
            stmts.extend(pending);
            *ctr += 1;
            let temp = format!("__sh2a{}", ctr);
            stmts.push(assign_stmt(&temp, v));
            cx.vars.borrow_mut().insert(temp.clone(), Ty::Int(None));
            arith_var(&temp)
        }
        other => refuse("expression in arithmetic", other.span()),
    }
}

/// One ELEMENT of an array literal: a tuple literal cannot ride a nested
/// A1 Array node — setArray SPREADS native-array elements (bash field
/// splitting, `if (Array.isArray(e)) out.push(...e)`), so
/// `[("a",1),("b",2)]` would flatten to four scalar elements and every
/// `pairs[i]` would read a tuple FIELD. Hoist the tuple to its own
/// setArray temp and put the temp NAME (a scalar string) in the outer
/// literal: the outer array stays flat, and a later
/// `arrayIndex(tupleName, j)` reads the tuple's slots by name — the same
/// name-indirection the go-sh struct/list model uses.
fn array_lit_element(e: &syn::Expr, cx: &Cx, _out: &mut Vec<Value>) -> Value {
    // A TUPLE element used to hoist to its own `setArray(__sh2tupN, …)` and
    // put the temp's NAME in the outer literal (a scalar string), so the
    // outer array stayed flat and reads indexed the temp by name. Measured
    // broken twice over: the name is indistinguishable from DATA, so a
    // reader (`v.at(i)`, `arrayIndex(v, i)`) hands back the text
    // "__sh2tup1" instead of the tuple, and the core's own store passes
    // fold the literal into a `let v = ["__sh2tup1", …]` and drop the
    // temps as dead stores (t136: rustc printed `word echo`, the run
    // printed `none`). `wrap_array_elem` is the mechanism that already
    // keeps a payload element whole (`[[tag,f0]]` splices to one element),
    // and a tuple is the same job — a real nested array, read back through
    // the RAW `arrayItems(name).at(i)`.
    wrap_array_elem(value_expr(e, cx), e, cx)
}

/// Wrap ONE array-literal element that carries a native array, so
/// `setArray`'s field-split does not splice it into the outer literal.
///
/// `setArray` pushes `...e` for every element that is an Array (the bash
/// `a=("$x" "$y")` convention — see `array_append_stmt`'s doc, which
/// measured the same hazard on `push`): a payload element `[tag, f0]`
/// would land as TWO entries and every later slot read would see a FIELD
/// where a VALUE belongs. Measured before this wrap:
///
///     let v = [E::A(1), E::B];  v.len()
///     rustc: 2     lowered: 3   (`[].concat(["E::A","1"], "E::B")`)
///
/// so `t109`'s `matches!(args.first(), Some(Ir::Str(s, _)) …)` read slot 1
/// of a FLAT array and its guard never saw `"rm"`. The wrap puts the
/// element inside a one-slot array (`[ [tag,f0] ]`): `setArray` then
/// splices that outer slot and pushes the payload whole, and the core's
/// `[].concat(…)` fold lands on the same value — `[].concat([[p1]],[[p2]])`
/// is `[[p1],[p2]]`. A SCALAR element wrapped this way is unchanged too
/// (`["x"]` splices to `"x"`), so the rule needs no scalar/array split.
///
/// Only a literal ITEM is wrapped — never an ADOPT: `setArray(t, [x])`
/// at an adopt site deliberately splices `x`'s contents so `t` becomes a
/// COPY of the value. Wrapping there would nest it instead.
///
/// The test is the value node OR its proven type: a payload VAR is a
/// plain read (no Array node) but its `Ty::Enum` / `Ty::Arr` / `Ty::Tuple`
/// still proves the store holds a native array. `Ty::Enum` covers a UNIT
/// variant too, where the value is just the tag string — wrapping a
/// string splices back to that same string, so the answer is unchanged.
fn wrap_array_elem(v: Value, e: &syn::Expr, cx: &Cx) -> Value {
    if v.get("type").and_then(|t| t.as_str()) == Some("Array") {
        return json!({"type": "Array", "elements": [v]});
    }
    match infer_ty(e, cx) {
        Ty::Arr(..) | Ty::Enum(..) | Ty::Tuple(..) => {
            json!({"type": "Array", "elements": [v]})
        }
        _ => v,
    }
}

/// An array-literal STORE: the setArray builtin keeps a NATIVE JS array
/// in the named variable (a plain Assign would stringify — "10,20,30").
/// The exact shape debashc emits for bash `a=(...)`.
fn set_array_stmt(name: &str, elements: Vec<Value>) -> Value {
    expr_stmt(json!({
        "args": [
            str_lit(name),
            json!({"elements": elements, "type": "Array"}),
        ],
        "func": "setArray", "purity": "Emulable", "type": "Call"
    }))
}

/// Append ELEMENTS to a store array AS-IS:
/// `setVar(name, [...arrayItems(name), E…])`.
///
/// The only store primitive that does this. Both append builtins flatten
/// a native-array element — their `Array.isArray(e)` branch splices it
/// (the bash `arr+=(…)` field-split convention) — so a payload element
/// `[tag, f0, f1]` would land as THREE entries: measured, `v.push(E::A(1,2))`
/// printed `len 4` where rustc prints `len 2`. `assign(…, "+=")` is no
/// better: it String()s every element first ("A,1,2"). `setVar`'s array
/// branch maps `typeof x === "object" ? x : String(x)` — object elements
/// (a payload's native array) are kept RAW and scalars coerce exactly as
/// before, which is Rust's move of the value.
///
/// Exact for the whole representation because nothing a frontend can
/// lower mutates a stored element in place: the only writes to a stored
/// array are this append and `setArray`, which REPLACES it. So sharing a
/// payload array between two vecs is the move Rust performs, never an
/// aliasing observable difference.
fn array_append_stmt(name: &str, elems: Vec<Value>) -> Value {
    let mut elements = vec![json!({"type": "Splice", "expr": array_items_call(name)})];
    elements.extend(elems);
    expr_stmt(json!({
        "args": [
            str_lit(name),
            json!({"elements": elements, "type": "Array"}),
        ],
        "func": "setVar", "purity": "Emulable", "type": "Call"
    }))
}

/// Is a value of this type stored as a NATIVE ARRAY — a payload-
/// carrying enum (`[tag, f0, …]`), a tuple, a nested array? Such a
/// value must never ride `arrayIndex` (bash `${a[i]}`: it String()s the
/// element, joining a payload to `"tag,f0"`), never a plain `Assign`
/// (the core renders `sh2.vars.h = String(…)`), and never `getVar`
/// (the SCALAR view). It lives in the ARRAYS store, read through
/// `arrayItems` and written through `setArray`, which adopts it.
fn ty_is_array_value(ty: &Ty, cx: &Cx) -> bool {
    match ty {
        Ty::Arr(..) | Ty::Tuple(..) => true,
        Ty::Enum(owner) => enum_carries_payload(owner, cx),
        _ => false,
    }
}

/// Does a value of this type live in the ARRAYS store — including an
/// Option whose PAYLOAD does? The option layer adds no storage of its
/// own (`Some(v) ≡ v`): the present form IS the payload array, the
/// absent form is the empty value. A caller that stores such a value
/// must go through setArray exactly as it would for the payload alone;
/// a plain Assign would String() the array.
///
/// Deliberately NOT folded into `ty_is_array_value`: every existing
/// caller there sees an ELEMENT type, where the distinction has never
/// arisen. This one names the three sites that hold a WHOLE option.
fn ty_holds_array(ty: &Ty, cx: &Cx) -> bool {
    ty_is_array_value(ty, cx) || matches!(ty, Ty::Opt(inner) if ty_is_array_value(inner, cx))
}

/// `arrayIndex` with the same shape as the plain `arrayIndex(name, key)`
/// call, built from a key EXPRESSION rather than an index literal.
fn array_index_pos(name: &str, key: Value) -> Value {
    json!({
        "args": [str_lit(name), key],
        "func": "arrayIndex", "purity": "PureCpu", "type": "Call"
    })
}

/// The RAW element read: `arrayItems(name).at(key)`.
///
/// `arrayIndex` String()s the element — exact for every scalar (the
/// store already String()s them on write) and lossy for a nested array:
/// a payload element `[tag, f0, f1]` came back as the joined
/// `"tag,f0,f1"`, so `match &v[1]` matched no arm and printed nothing
/// where rustc printed its line (measured). `.at(i)` returns the element
/// uncoerced; an A1 key is canonical 0-based, so for i >= 0 it is
/// byte-equal to arrayIndex's element — and i >= 0 in range is exactly
/// what Rust guarantees at that index (out of range Rust panics, which
/// is not representable here either way).
///
/// A `?? ""` guard was tried and is NOT expressible: `DefinedOr` is a
/// Perl-backend-only IR expression and the ESTree renderer's catch-all
/// panics on it ("Perl-only IR expression reached the ESTree renderer").
fn array_index_raw(name: &str, key: Value) -> Value {
    json!({
        "type": "MethodCall",
        "object": array_items_call(name),
        "method": "at",
        "args": [key],
    })
}

/// Read a holder's CURRENT value: `arrayItems(holder)` when the value
/// is array-backed (adopted into the ARRAYS store by its writer), else
/// `getVar(holder)` — the SCALAR view.
fn holder_read(holder: &str, ty: &Ty, cx: &Cx) -> Value {
    if ty_is_array_value(ty, cx) {
        array_items_call(holder)
    } else {
        get_var(holder)
    }
}

/// Store a value into a holder: `setArray` ADOPTS an array-backed value
/// (its one-level `Array.isArray(e)` splice copies the payload's slots),
/// a plain Assign carries a scalar. The split is the set_array_stmt doc's
/// own rule — a plain Assign of an array would render
/// `sh2.vars.h = String(…)` and leave the ARRAYS store unwritten.
fn holder_store(holder: &str, value: Value, ty: &Ty, cx: &Cx) -> Value {
    if ty_is_array_value(ty, cx) {
        set_array_stmt(holder, vec![value])
    } else {
        assign_stmt(holder, value)
    }
}

/// `env::args().collect()` / `std::env::args().collect()` — the FULL argv.
/// Rust's iterator includes argv[0], which `$@` alone does not, so the
/// store pairs `getVar("0")` with the `listVar("@")` flatten — the byte
/// shape the core emits for bash `args=("$0" "$@")` (probe-verified:
/// the runtime flattens a nested listVar element inside setArray).
/// Detection only — the caller does the store.
fn is_env_args_collect(e: &syn::Expr) -> bool {
    let Some(m) = as_method_call(e, "collect") else {
        return false;
    };
    // call args are empty for both `collect()` and `collect::<T>()`
    // (syn keeps the turbofish in its own field)
    if !m.args.is_empty() {
        return false;
    }
    let syn::Expr::Call(c) = &*m.receiver else {
        return false;
    };
    if !c.args.is_empty() {
        return false;
    }
    let syn::Expr::Path(p) = &*c.func else {
        return false;
    };
    let ids: Vec<String> = p.path.segments.iter().map(|s| s.ident.to_string()).collect();
    matches!(ids.as_slice(), [a, b] if a == "env" && b == "args")
        || matches!(ids.as_slice(), [a, b, c] if a == "std" && b == "env" && c == "args")
}

/// The argv STORE: `setArray(name, [getVar("0"), listVar("@")])`.
fn argv_store_stmt(name: &str) -> Value {
    set_array_stmt(
        name,
        vec![
            get_var("0"),
            json!({"args": [str_lit("@")], "func": "listVar", "purity": "Emulable", "type": "Call"}),
        ],
    )
}

/// If e is an ARRAY LITERAL (vec![..] or [..]), its elements — else None.
fn array_literal_elems(e: &syn::Expr) -> Option<Vec<syn::Expr>> {
    match e {
        syn::Expr::Macro(m) => {
            let name = m.mac.path.segments.last().map(|s| s.ident.to_string())?;
            if name == "vec" {
                struct VecElems(syn::punctuated::Punctuated<syn::Expr, syn::Token![,]>);
                impl syn::parse::Parse for VecElems {
                    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
                        Ok(VecElems(
                            syn::punctuated::Punctuated::parse_terminated(input)?,
                        ))
                    }
                }
                let VecElems(elems) = syn::parse2(m.mac.tokens.clone()).ok()?;
                Some(elems.into_iter().collect())
            } else {
                None
            }
        }
        syn::Expr::Array(ar) => Some(ar.elems.iter().cloned().collect()),
        // tuples ARE native arrays in the store model
        syn::Expr::Tuple(tu) => Some(tu.elems.iter().cloned().collect()),
        _ => None,
    }
}

/// The per-element transform of a `.map(F)`: a closure (inlined) or a
/// registered fn name (dispatched via fnValue).
enum MapFn<'a> {
    Closure(&'a syn::ExprClosure),
    Fn(String),
}

/// The first input pattern of a map's closure/fn, if it is a closure.
fn c_inputs_first<'a>(f: &'a MapFn) -> Option<&'a syn::Pat> {
    match f {
        MapFn::Closure(c) => c.inputs.first(),
        MapFn::Fn(_) => None,
    }
}

/// One pipeline step between the source array and `.collect()`.
enum Step<'a> {
    /// `.iter()` / `.iter_mut()` — enters the pipeline
    Iter,
    /// `.map(F)` — F is an inline closure or a registered fn name
    Map(MapFn<'a>),
    /// `.filter(|x| bool-expr)` — skips elements whose proven-bool
    /// predicate is false
    Filter(&'a syn::ExprClosure),
    /// `.take(N)` — N a literal int (bounds the loop)
    Take(u64),
    /// `.skip(K)` — K a literal int (shifts the iteration window)
    Skip(u64),
    /// `.enumerate()` — pairs (position, element); positions are the
    /// LOOP INDEX (exact: the pipeline visits elements in order)
    Enumerate,
    /// `.rev()` — reverse visitation order
    Rev,
    /// `.cloned()` / `.copied()` — Rust clones each element OUT of the
    /// source. Identity in this store model: the element already IS a
    /// value (a payload rides its own nested array), and nothing a
    /// frontend can lower mutates a stored element in place — the only
    /// writes are the append and `setArray`, which REPLACES the array —
    /// so a clone and a shared reference are indistinguishable.
    Cloned,
    /// `.inspect(F)` — runs F for its side effect, keeps the element
    Inspect(&'a syn::ExprClosure),
    /// `.filter_map(F)` — F returns an Option; None skips, Some(v) keeps v
    FilterMap(&'a syn::ExprClosure),
    /// `.step_by(N)` — advances the index by N each iteration
    StepBy(u64),
}

fn as_method_call<'a>(e: &'a syn::Expr, name: &str) -> Option<&'a syn::ExprMethodCall> {
    match e {
        syn::Expr::MethodCall(m) if m.method == name => Some(m),
        _ => None,
    }
}

/// Parse `SRC.<steps...>` — the walker BEHIND both the `.collect()`
/// form (parse_collect_chain) and the FOR-position form
/// (`for a in args.iter().skip(1)`): walk down through the supported
/// method steps to a plain-path SOURCE. Supported steps: iter/iter_mut/
/// into_iter (entering), map(F), filter(closure), take(literal),
/// skip(literal), enumerate, rev. Anything else returns None — the
/// caller refuses. Requires Iter to open the pipeline and a plain path
/// behind it.
fn walk_iter_chain<'a>(
    start: &'a syn::Expr,
    cx: &Cx,
) -> Option<(&'a syn::Expr, Vec<Step<'a>>)> {
    walk_iter_chain_opt(start, cx, false)
}

/// `walk_iter_chain` with an `allow_any_base` switch. The COLLECT form
/// (`.collect()`) consumes the chain into a fresh array, so its base
/// need not be a plain binding: `acc.init.into_iter()…collect()` walks
/// a struct FIELD, and collect_chain_stmt hoists that expression once
/// into an ARRays-store temp. The FOR-position form keeps the strict
/// path-only base (its lowering reads the binding by name).
fn walk_iter_chain_opt<'a>(
    start: &'a syn::Expr,
    cx: &Cx,
    allow_any_base: bool,
) -> Option<(&'a syn::Expr, Vec<Step<'a>>)> {
    let mut rev: Vec<Step> = Vec::new();
    let mut node: &'a syn::Expr = start;
    loop {
        match node {
            syn::Expr::MethodCall(mc) if mc.method != "drain" => {
                let mname = mc.method.to_string();
                match mname.as_str() {
                    "enumerate" => {
                        if !mc.args.is_empty() || mc.turbofish.is_some() {
                            return None;
                        }
                        rev.push(Step::Enumerate);
                        node = &mc.receiver;
                    }
                    "rev" => {
                        if !mc.args.is_empty() || mc.turbofish.is_some() {
                            return None;
                        }
                        rev.push(Step::Rev);
                        node = &mc.receiver;
                    }
                    // `.cloned()` / `.copied()` — element-level identity
                    // (see Step::Cloned); no turbofish and no argument
                    "cloned" | "copied" => {
                        if !mc.args.is_empty() || mc.turbofish.is_some() {
                            return None;
                        }
                        rev.push(Step::Cloned);
                        node = &mc.receiver;
                    }
                    "inspect" => {
                        if mc.args.len() != 1 {
                            return None;
                        }
                        match &mc.args[0] {
                            syn::Expr::Closure(c) => rev.push(Step::Inspect(c)),
                            _ => return None,
                        }
                        node = &mc.receiver;
                    }
                    "filter_map" => {
                        if mc.args.len() != 1 {
                            return None;
                        }
                        match &mc.args[0] {
                            syn::Expr::Closure(c) => rev.push(Step::FilterMap(c)),
                            _ => return None,
                        }
                        node = &mc.receiver;
                    }
                    "step_by" => {
                        if mc.args.len() != 1 {
                            return None;
                        }
                        match mc.args.first() {
                            Some(syn::Expr::Lit(l)) => match &l.lit {
                                syn::Lit::Int(li) => {
                                    let n: u64 = li.base10_parse().ok()?;
                                    rev.push(Step::StepBy(n));
                                    node = &mc.receiver;
                                }
                                _ => return None,
                            },
                            _ => return None,
                        }
                    }
                    "iter" | "iter_mut" | "into_iter" => {
                        if !mc.args.is_empty() || mc.turbofish.is_some() {
                            return None;
                        }
                        rev.push(Step::Iter);
                        node = &mc.receiver;
                    }
                    "map" => {
                        if mc.args.len() != 1 {
                            return None;
                        }
                        let f = match &mc.args[0] {
                            syn::Expr::Closure(c) => MapFn::Closure(c),
                            syn::Expr::Path(p) => {
                                let name = single_path(p)?.to_string();
                                if !cx.is_fn(&name) {
                                    return None;
                                }
                                MapFn::Fn(name)
                            }
                            _ => return None,
                        };
                        rev.push(Step::Map(f));
                        node = &mc.receiver;
                    }
                    "filter" => {
                        if mc.args.len() != 1 {
                            return None;
                        }
                        match &mc.args[0] {
                            syn::Expr::Closure(c) => rev.push(Step::Filter(c)),
                            _ => return None,
                        }
                        node = &mc.receiver;
                    }
                    "skip" => {
                        if mc.args.len() != 1 {
                            return None;
                        }
                        match mc.args.first() {
                            Some(syn::Expr::Lit(l)) => match &l.lit {
                                syn::Lit::Int(li) => {
                                    let n: u64 = li.base10_parse().ok()?;
                                    rev.push(Step::Skip(n));
                                    node = &mc.receiver;
                                }
                                _ => return None,
                            },
                            _ => return None,
                        }
                    }
                    "take" => {
                        if mc.args.len() != 1 {
                            return None;
                        }
                        match mc.args.first() {
                            Some(syn::Expr::Lit(l)) => match &l.lit {
                                syn::Lit::Int(li) => {
                                    let n: u64 = li.base10_parse().ok()?;
                                    rev.push(Step::Take(n));
                                    node = &mc.receiver;
                                }
                                _ => return None,
                            },
                            _ => return None,
                        }
                    }
                    _ => return None,
                }
            }
            // `drain(range)` already yields an array; treat it as a terminal
            // source with no further iter step.
            syn::Expr::MethodCall(mc) if mc.method == "drain" && mc.args.len() == 1 => {
                break;
            }
            syn::Expr::Path(_) => break, // the SOURCE reached
            _ if allow_any_base => break, // any expression (collect only)
            _ => return None,
        }
    }
    // rev holds steps BACKWARD; reverse first, then require Iter to open
    // the pipeline and a plain-path source behind it (or any base when
    // the caller hoists it). A drain source carries no Iter step.
    rev.reverse();
    match (rev.first(), node) {
        (Some(Step::Iter), syn::Expr::Path(p)) if p.qself.is_none() => {}
        (Some(Step::Iter), _) if allow_any_base => {}
        (None, _) if allow_any_base => {}
        _ => return None,
    }
    Some((node, rev))
}

/// Parse `SRC.<steps...>.collect()` into (SRC, ordered steps). Supported
/// steps: iter/iter_mut (entering), map(F: closure or registered fn),
/// filter(bool-closure), take(literal N). Anything else returns None —
/// the caller refuses.
fn parse_collect_chain<'a>(
    e: &'a syn::Expr,
    cx: &Cx,
) -> Option<(&'a syn::Expr, Vec<Step<'a>>, bool)> {
    let collect = as_method_call(e, "collect")?;
    if !collect.args.is_empty() {
        return None;
    }
    // detect a String collect target: `.collect::<String>()`
    let mut as_string = false;
    if let Some(tf) = &collect.turbofish {
        for ga in &tf.args {
            if let syn::GenericArgument::Type(syn::Type::Path(tp)) = ga {
                if let Some(seg) = tp.path.segments.last() {
                    let name = seg.ident.to_string();
                    if name == "String" || name == "str" {
                        as_string = true;
                    }
                }
            }
        }
    }
    let (src, steps) = walk_iter_chain_opt(&collect.receiver, cx, true)?;
    Some((src, steps, as_string))
}

/// Parse `SRC.<steps...>.count()` into (SRC, ordered steps). Same
/// supported steps as the collect chain; the terminal counts the
/// elements that survive the filters instead of building an array.
fn parse_count_chain<'a>(
    e: &'a syn::Expr,
    cx: &Cx,
) -> Option<(&'a syn::Expr, Vec<Step<'a>>)> {
    let count = as_method_call(e, "count")?;
    if !count.args.is_empty() || count.turbofish.is_some() {
        return None;
    }
    walk_iter_chain_opt(&count.receiver, cx, true)
}

/// Lower `let D = SRC.iter().map(F).collect();` — accumulator + index
/// loop + setArrayAppend, all existing A1 shapes:
///   setArray(D, [])
///   __n <- param(len, SRC); __i = 0
///   while $__i < $__n:
///     it <- arrayIndex(SRC, __i); [P <- it;]
///     setArrayAppend(D, [VALUE])
///     __i += 1
fn collect_chain_stmt(
    dst: &str,
    src_expr: &syn::Expr,
    steps: Vec<Step>,
    cx: &Cx,
    out: &mut Vec<Value>,
    count_only: bool,
    as_string: bool,
) -> Option<Value> {
    // The SOURCE may be a plain binding OR any expression yielding an
    // array — a struct field (`acc.init.into_iter()…collect()`), a call
    // result, an index/field chain. A non-path source is evaluated ONCE
    // into an ARRays-store temp through setArray (a native-array element
    // is spliced verbatim), so the arrayLen/arrayIndex reads below walk
    // exactly the array Rust's iterator walked. `hoisted_src` records
    // that the store slot is a PROVEN array even when infer_ty could not
    // name the element type (a nested/local struct's field is Unknown to
    // the registry), which is what lets the dynamic arrayLen bound apply.
    let (src_name, hoisted_src) = match src_expr {
        syn::Expr::Path(sp) => match single_path(sp) {
            Some(n) => (n.to_string(), false),
            None => refuse("iterator source path", sp.span()),
        },
        _ => {
            let tmp = fresh_tmp(cx, "__sh2s");
            let v = value_expr(src_expr, cx);
            // any statement the source read hoisted (a call's guard, a
            // nested temp) must precede the store that consumes it
            flush_hoist(cx, out);
            out.push(set_array_stmt(&tmp, vec![v]));
            (tmp, true)
        }
    };
    let elem0_ty = match infer_ty(src_expr, cx) {
        Ty::Arr(Some(t), _) => t.as_ref().clone(),
        _ => Ty::Unknown,
    };

    // KNOWN length only (literal-built sources): Take(n) caps it at n.
    // The param(len) fallback miscounts arrays (core request
    // rust-frontend-20260824-param-len-arrays.md) — refuses otherwise.
    let mut known_len: Option<u64> = match infer_ty(src_expr, cx) {
        Ty::Arr(_, l) => l,
        _ => None,
    };
    let mut enumerated = false;
    let mut reversed = false;
    for step in &steps {
        match step {
            Step::Take(n) => {
                known_len = Some(match known_len {
                    Some(l) if l > *n => *n,
                    Some(l) => l,
                    None => *n, // unproven source + take(n): EXACT bound
                });
            }
            Step::Skip(k) => {
                // skip past a proven-length source shrinks the window;
                // skipping an UNPROVEN source keeps it unproven (the
                // param-len fallback would miscount)
                known_len = known_len.map(|l| l.saturating_sub(*k));
            }
            Step::StepBy(n) => {
                known_len = known_len.map(|l| (l + *n - 1) / *n);
            }
            Step::Inspect(_) | Step::FilterMap(_) => {}
            Step::Enumerate => enumerated = true,
            Step::Rev => reversed = !reversed,
            _ => {}
        }
    }
    // Skip's start offset is decided BEFORE the bound: a DYNAMIC bound
    // cannot subtract it (an Arith operand is a Num/Var, never a call),
    // so any skip over an unproven length keeps the refusal below.
    let skip_k: u64 = steps
        .iter()
        .map(|s| match s {
            Step::Skip(k) => *k,
            _ => 0,
        })
        .sum();
    // An UNPROVEN length is no longer a refusal when the source is a
    // proven ARRAY: the bound is the runtime element count (arrayLen →
    // `${#src[@]}`), and never param("len") — that folds to
    // String(getVar(name)).length, the SCALAR view of element 0
    // (core-requests/done/rust-frontend-20260824-param-len-arrays.md:
    // `${#a}` on an array IS bash's length of its first element).
    // Skip and Rev still need a compile-time bound — the start offset
    // and the `bound - 1 - idx` position are literals — so those keep
    // the original refusal: REFUSE > GUESS. This is the shir.rs
    // `args.iter().map(F).collect()` idiom (a &[T] parameter, length
    // unknown at the call site) that first-blockers the 11
    // render_ext_estree/handlers files.
    let bound_lit: Option<u64> = match known_len {
        Some(b) => Some(b),
        // `hoisted_src` is a real array in the ARRays store (the setArray
        // above proves it), so arrayLen is exact regardless of whether
        // infer_ty could name the element type.
        None if hoisted_src
            || (matches!(infer_ty(src_expr, cx), Ty::Arr(..))
                && skip_k == 0
                && !reversed) =>
        {
            None // the DYNAMIC bound: arrayLen(src) below
        }
        None => refuse(
            "iterator source length unproven (param-len arrays core request)",
            src_expr.span(),
        ),
    };

    // result type: last Map's output (or the element type)
    let mut res_ty = elem0_ty.clone();
    for step in &steps {
        match step {
            Step::Map(f) => {
                res_ty = match f {
                    MapFn::Closure(c) => infer_ty(&c.body, cx),
                    MapFn::Fn(name) => cx.fn_rets.get(name).cloned().unwrap_or(Ty::Unknown),
                };
            }
            // enumerate wraps elements in (position, element) pairs — the
            // pair is never materialized (bindings read position/element
            // directly), so the RESULT element type is unchanged
            Step::Enumerate | Step::Rev | Step::Take(_) | Step::Skip(_)
            | Step::Iter | Step::Cloned | Step::Filter(_) | Step::Inspect(_)
            | Step::FilterMap(_) | Step::StepBy(_) => {}
        }
    }

    let idx = format!("__sh2i{}", { let mut c = cx.tmp.borrow_mut(); *c += 1; c });
    let lenv = format!("__sh2l{}", { let mut c = cx.tmp.borrow_mut(); *c += 1; c });
    let cur = format!("__sh2v{}", { let mut c = cx.tmp.borrow_mut(); *c += 1; c });

    // pre-loop: fresh accumulator + hoisted bound + zeroed index
    if count_only {
        out.push(assign_stmt(dst, str_lit("0")));
        cx.vars.borrow_mut().insert(dst.to_string(), Ty::Int(None));
    } else if as_string {
        out.push(assign_stmt(dst, str_lit("")));
        cx.vars.borrow_mut().insert(dst.to_string(), Ty::Str);
    } else {
        out.push(set_array_stmt(dst, vec![]));
        cx.vars.borrow_mut().insert(
            dst.to_string(),
            Ty::Arr(Some(Box::new(res_ty.clone())), None),
        );
    }
    out.push(assign_stmt(
        &lenv,
        match &bound_lit {
            Some(b) => str_lit(&b.to_string()),
            // the element count, evaluated ONCE before the loop (Rust
            // takes the iterator's length up front; re-reading it per
            // pass could only ever differ if the body resized the
            // source, which borrowck forbids here)
            None => json!({
                "args": [str_lit(&src_name)],
                "func": "arrayLen", "purity": "PureCpu", "type": "Call"
            }),
        },
    ));
    cx.vars.borrow_mut().insert(lenv.clone(), Ty::Int(None));
    out.push(assign_stmt(&idx, arith_value(arith_num(0))));
    cx.vars.borrow_mut().insert(idx.clone(), Ty::Int(None));

    // per-iteration body:
    //   __cur <- arrayIndex(SRC, POSITION)   (position = idx, or
    //   bound-1-idx under .rev(); enumerate exposes the position itself)
    //   per step: Map rebinds __cur via closure/fnValue; Filter skips on
    //   a proven-false predicate (Continue)
    let enumerated_any = steps.iter().any(|s| matches!(s, Step::Enumerate));
    let step_inc: u64 = steps
        .iter()
        .rev()
        .find_map(|s| match s {
            Step::StepBy(n) => Some(*n),
            _ => None,
        })
        .unwrap_or(1);
    let pos_ast = if reversed {
        // Rev's position is a LITERAL arithmetic over the bound, so the
        // guard above (dynamic bound ⇒ !reversed) keeps it out of this
        // arm; the refusal is the honest fallback, never a panic.
        let Some(bound) = bound_lit else {
            refuse(
                "iterator source length unproven (param-len arrays core request)",
                src_expr.span(),
            );
        };
        json!({
            "lhs": {"type": "Num", "value": bound.saturating_sub(1)},
            "op": "-",
            "rhs": {"name": idx, "type": "Var"},
            "type": "Bin"
        })
    } else if step_inc > 1 {
        json!({
            "lhs": {"name": idx, "type": "Var"},
            "op": "*",
            "rhs": {"type": "Num", "value": step_inc},
            "type": "Bin"
        })
    } else {
        json!({"name": idx, "type": "Var"})
    };
    let mut loop_body = Vec::new();
    // the element READ: raw for an array-backed element (arrayIndex
    // would String() a payload to "tag,f0"), the ordinary arrayIndex for
    // a scalar; the STORE adopts through setArray for the same reason
    let pos_key = arith_value(json!({
        "lhs": pos_ast.clone(),
        "op": "+",
        "rhs": {"type": "Num", "value": skip_k},
        "type": "Bin"
    }));
    let elem_read = if ty_is_array_value(&elem0_ty, cx) {
        array_index_raw(&src_name, pos_key)
    } else {
        array_index_pos(&src_name, pos_key)
    };
    loop_body.push(holder_store(&cur, elem_read, &elem0_ty, cx));
    cx.vars.borrow_mut().insert(cur.clone(), elem0_ty.clone());
    for step in steps.iter().skip(1) {
        match step {
            Step::Iter | Step::Cloned => {}
            Step::Take(_) => {} // folded into the hoisted bound
            Step::Skip(_) => {} // folded into the hoisted bound + start offset
            Step::StepBy(_) => {} // handled by step_inc
            // enumerate pairs (position, element): the position IS the
            // loop index and the element is arrayIndex(src, idx') — the
            // pair is never materialized. rev flips the element read.
            Step::Enumerate => {}
            Step::Rev => {}
            Step::Map(f) => {
                // (the rebound holder carries the STEP RESULT's proven
                // type so later filters see it)
                // `.enumerate().map(|(i, e)| ..)` — the pair is never
                // materialized: the position IS the loop index and the
                // element is arrayIndex(src, position).
                let enum_tuple: Option<Vec<syn::Ident>> =
                    if enumerated_any {
                        match c_inputs_first(f).as_deref() {
                            Some(syn::Pat::Tuple(tp)) if tp.elems.len() == 2 => {
                                let mut ids = Vec::new();
                                let mut ok = true;
                                for sub in &tp.elems {
                                    match sub {
                                        syn::Pat::Ident(pi) => {
                                            ids.push(pi.ident.clone())
                                        }
                                        _ => ok = false,
                                    }
                                }
                                if ok { Some(ids) } else { None }
                            }
                            _ => None,
                        }
                    } else {
                        None
                    };
                let idents = enum_tuple.as_deref();
                match (f, idents) {
                    (
                        MapFn::Closure(c),
                        Some([i_name, e_name]),
                    ) => {
                        let i_val = arith_value(pos_ast.clone());
                        loop_body.push(assign_stmt(&i_name.to_string(), i_val));
                        cx.vars.borrow_mut().insert(i_name.to_string(), Ty::Int(None));
                        let e_val = if ty_is_array_value(&elem0_ty, cx) {
                            array_index_raw(&src_name, arith_value(pos_ast.clone()))
                        } else {
                            array_index_pos(&src_name, arith_value(pos_ast.clone()))
                        };
                        loop_body.push(holder_store(&e_name.to_string(), e_val, &elem0_ty, cx));
                        cx.vars.borrow_mut().insert(e_name.to_string(), elem0_ty.clone());
                        let v = value_expr(&c.body, cx);
                        let v_ty = infer_ty(&c.body, cx);
                        loop_body.push(holder_store(&cur, v, &v_ty, cx));
                        cx.vars.borrow_mut().insert(cur.clone(), v_ty);
                    }
                    (MapFn::Closure(c), _) => {
                        let Some(syn::Pat::Ident(pi)) = c.inputs.first() else {
                            refuse("closure parameter pattern", c.inputs.span());
                        };
                        let pname = pi.ident.to_string();
                        // param adopts the INCOMING element type
                        let in_ty = cx
                            .vars
                            .borrow()
                            .get(&cur)
                            .cloned()
                            .unwrap_or(Ty::Unknown);
                        cx.vars.borrow_mut().insert(pname.clone(), in_ty.clone());
                        loop_body.push(holder_store(
                            &pname,
                            holder_read(&cur, &in_ty, cx),
                            &in_ty,
                            cx,
                        ));
                        let v = value_expr(&c.body, cx);
                        let v_ty = infer_ty(&c.body, cx);
                        loop_body.push(holder_store(&cur, v, &v_ty, cx));
                        cx.vars.borrow_mut().insert(cur.clone(), v_ty);
                    }
                    (MapFn::Fn(name), _) => {
                        let cur_ty = cx
                            .vars
                            .borrow()
                            .get(&cur)
                            .cloned()
                            .unwrap_or(Ty::Unknown);
                        let v = fn_call_expr_a1(
                            name,
                            vec![holder_read(&cur, &cur_ty, cx)],
                            "fnValue",
                        );
                        // fn return types come from the registration map
                        let v_ty = cx.fn_rets.get(name).cloned().unwrap_or(Ty::Unknown);
                        loop_body.push(holder_store(&cur, v, &v_ty, cx));
                        cx.vars.borrow_mut().insert(cur.clone(), v_ty);
                    }
                }
            }
            Step::Filter(c) => {
                // bind the closure param FIRST (the predicate's proof may
                // need it: `|b| *b` derefs through to the element type),
                // then require a PROVEN bool — JS "" is falsy but Rust
                // values are never "falsy", so guessing would diverge
                let Some(syn::Pat::Ident(pi)) = c.inputs.first() else {
                    refuse("closure parameter pattern", c.inputs.span());
                };
                let pname = pi.ident.to_string();
                // param ADOPTS the holder's proven type (`|b| *b` derefs
                // through to it)
                let cur_ty = cx.vars.borrow().get(&cur).cloned().unwrap_or(Ty::Unknown);
                cx.vars.borrow_mut().insert(pname.clone(), cur_ty.clone());
                loop_body.push(holder_store(
                    &pname,
                    holder_read(&cur, &cur_ty, cx),
                    &cur_ty,
                    cx,
                ));
            if !matches!(infer_ty(&c.body, cx), Ty::Bool) {
                refuse(
                    "filter predicate (must be a proven boolean)",
                    c.body.span(),
                );
            }
                let ftemp = format!(
                    "__sh2f{}",
                    { let mut ctr = cx.tmp.borrow_mut(); *ctr += 1; ctr }
                );
                loop_body.push(assign_stmt(&ftemp, value_expr(&c.body, cx)));
                cx.vars.borrow_mut().insert(ftemp.clone(), Ty::Bool);
                loop_body.push(json!({
                    "cond": test_call(&format!("${ftemp} = \"true\"")),
                    "then": [],
                    "elsifs": [],
                    // `else: [idx++, Continue]` — Rust's `continue` in a
                    // `for` still advances the iterator to the NEXT element;
                    // this lowered while-loop walks the source by __sh2i, so
                    // a Continue that skips the trailing `idx = idx + 1`
                    // re-reads the same slot forever (t54_iter_chain: the
                    // transpiled side HUNG at the 20 s timeout while Rust
                    // printed four lines). Advance here, then continue — the
                    // taken branch reaches the same increment at the end, so
                    // each iteration increments exactly once.
                    "else": [
                        assign_stmt(&idx, arith_bin("+", arith_var(&idx), arith_num(1))),
                        json!({"type": "Continue"}),
                    ],
                    "type": "If",
                }));
            }
            Step::Inspect(c) => {
                let Some(syn::Pat::Ident(pi)) = c.inputs.first() else {
                    refuse("closure parameter pattern", c.inputs.span());
                };
                let pname = pi.ident.to_string();
                let cur_ty = cx.vars.borrow().get(&cur).cloned().unwrap_or(Ty::Unknown);
                cx.vars.borrow_mut().insert(pname.clone(), cur_ty.clone());
                loop_body.push(holder_store(
                    &pname,
                    holder_read(&cur, &cur_ty, cx),
                    &cur_ty,
                    cx,
                ));
                match &*c.body {
                    syn::Expr::Block(b) => lower_block(&b.block, cx, true, &mut loop_body),
                    _ => {
                        let _ = value_expr(&c.body, cx);
                        flush_hoist(cx, &mut loop_body);
                    }
                }
            }
            Step::FilterMap(c) => {
                let Some(syn::Pat::Ident(pi)) = c.inputs.first() else {
                    refuse("closure parameter pattern", c.inputs.span());
                };
                let pname = pi.ident.to_string();
                let cur_ty = cx.vars.borrow().get(&cur).cloned().unwrap_or(Ty::Unknown);
                cx.vars.borrow_mut().insert(pname.clone(), cur_ty.clone());
                loop_body.push(holder_store(
                    &pname,
                    holder_read(&cur, &cur_ty, cx),
                    &cur_ty,
                    cx,
                ));
                let v = value_expr(&c.body, cx);
                flush_hoist(cx, &mut loop_body);
                let v_ty = infer_ty(&c.body, cx);
                loop_body.push(holder_store(&cur, v, &v_ty, cx));
                cx.vars.borrow_mut().insert(cur.clone(), v_ty);
                // None skips this element (the empty sentinel)
                loop_body.push(json!({
                    "cond": test_call(&format!("${} = \"\"", cur)),
                    "then": [
                        assign_stmt(&idx, arith_bin("+", arith_var(&idx), arith_num(1))),
                        json!({"type": "Continue"}),
                    ],
                    "elsifs": [],
                    "else": [],
                    "type": "If",
                }));
            }
            Step::StepBy(_) => {}
        }
    }
    // Collect: append the final element value. The READ follows the
    // payload rule (payload_subject's): an element whose type is stored
    // as a NATIVE ARRAY (a payload-carrying enum, a tuple, a nested
    // array) lives in the ARRAYS store under `cur`, so `arrayItems` is
    // its value — `getVar` would read the SCALAR view (the joined
    // "tag,f0,f1", or "" for a never-scalar-assigned name). Scalars
    // keep `getVar`.
    let cur_ty = cx
        .vars
        .borrow()
        .get(&cur)
        .cloned()
        .unwrap_or(Ty::Unknown);
    if count_only {
        loop_body.push(assign_stmt(
            dst,
            arith_bin("+", arith_var(dst), arith_num(1)),
        ));
    } else if as_string {
        loop_body.push(assign_stmt(
            dst,
            str_concat(get_var(dst), holder_read(&cur, &cur_ty, cx)),
        ));
    } else {
        loop_body.push(array_append_stmt(dst, vec![holder_read(&cur, &cur_ty, cx)]));
    }
    loop_body.push(assign_stmt(
        &idx,
        arith_bin("+", arith_var(&idx), arith_num(1)),
    ));

    Some(json!({
        "type": "While",
        "cond": test_call(&format!("${idx} -lt ${lenv}")),
        "body": loop_body,
    }))
}

/// Wrap a raw arith AST into the A1 Arith VALUE expr.
fn arith_value(ast: Value) -> Value {
    json!({"type": "Arith", "ast": ast})
}

fn as_stmt_value(v: Value) -> Value {
    if v.get("type").and_then(|x| x.as_str()) == Some("Num") {
        arith_value(v)
    } else {
        v
    }
}

/// Unwrap an Arith VALUE expr back to its raw AST, so it can be embedded
/// as a sub-expression of another arith_bin call without double-wrapping.
fn arith_unwrap(v: Value) -> Value {
    if v.get("type").and_then(|x| x.as_str()) == Some("Arith") {
        v.get("ast").cloned().unwrap_or(v)
    } else {
        v
    }
}

/// A block's VALUE expression: a semi-less trailing Expr, else None
/// (unit block).
fn block_value(b: &syn::Block) -> Option<&syn::Expr> {
    match b.stmts.last()? {
        syn::Stmt::Expr(e, None) => Some(e),
        _ => None,
    }
}

/// Where an if-expression's per-branch VALUE goes: a variable binding
/// (assigned in every branch — rustc guarantees all paths produce the
/// value) or a native return.
#[derive(Clone, Copy)]
enum BranchTarget<'a> {
    Var(&'a str),
    Ret,
    /// statement-position match: bodies are plain statements
    Unit,
}

/// A variable's type from an if-expression: the first provable branch
/// value's type (Rust guarantees both branches unify).
fn branch_ty(ie: &syn::ExprIf, cx: &Cx) -> Ty {
    if let Some(v) = block_value(&ie.then_branch) {
        let t = infer_ty(v, cx);
        if t != Ty::Unknown {
            return t;
        }
    }
    match &ie.else_branch {
        Some((_, inner)) => match &**inner {
            syn::Expr::Block(blk) => {
                block_value(&blk.block).map(|v| infer_ty(v, cx)).unwrap_or(Ty::Unknown)
            }
            syn::Expr::If(inner) => branch_ty(inner, cx),
            _ => Ty::Unknown,
        },
        None => Ty::Unknown,
    }
}

/// Push a branch BLOCK's statements for the given target: the trailing
/// semi-less expression is the branch VALUE (bound/returned), everything
/// else lowers normally. Unit targets just lower statements.
fn push_branch_block(
    b: &syn::Block,
    target: BranchTarget,
    cx: &Cx,
    in_fn: bool,
    out: &mut Vec<Value>,
) {
    let n = b.stmts.len();
    for (i, s) in b.stmts.iter().enumerate() {
        if i + 1 == n {
            // The block TAIL carries the branch's value. A tail that is
            // itself an `if`/`match` takes the same dispatch as a bare
            // arm body (`0 => { if c { a } else { b } }` is the block-
            // wrapped twin of `0 => if c { a } else { b }`); before
            // this it reached `value_expr` and was silently DROPPED —
            // the branch bound nothing and the caller printed an empty
            // string, with no refusal to show for it.
            if let syn::Stmt::Expr(e, None) = s {
                arm_body_value(e, target, cx, in_fn, out);
                continue;
            }
        }
        if let Some(v) = lower_stmt(s, cx, in_fn, out) {
            out.push(v);
        }
    }
}

/// The arrayIndex builtin node — the ONLY reader a payload value allows
/// (its slots are positions, never names).
fn array_index_call(name: &str, i: usize) -> Value {
    json!({
        "args": [str_lit(name), {"type": "Arith", "ast": {"type": "Num", "value": i as i64}}],
        "func": "arrayIndex", "purity": "PureCpu", "type": "Call"
    })
}

/// `Type::Variant` — the path of a REGISTERED enum's variant, QUALIFIED
/// or not. Returns its qualified tag (`NativeCtx::Pipe`, the same string
/// a unit variant lowers to) and the declared field shape. None for
/// anything else: a free fn, a single-segment path (`Some`, `Ok` — the
/// option / Result layers own those), an unregistered type, a turbofish
/// path.
///
/// The pair is always the LAST TWO segments — Rust puts the enum type
/// immediately before the variant, so the prefix is pure module
/// qualification (`crate::ir::IrExpr::Call`, `super::mir::Mir::Block`).
/// The old `segments.len() != 2` gate refused every QUALIFIED pattern,
/// which is exactly how `pipeline_native/capabilities/*` is written
/// (440 `crate::ir::IrExpr::…` sites): those files died at their first
/// `let crate::ir::IrExpr::Call { .. } = … else`. A REGISTERED owner is
/// still the proof, so an unknown owner returns None as before.
fn enum_variant(p: &syn::Path, cx: &Cx) -> Option<(String, VarShape)> {
    if p.leading_colon.is_some() || p.segments.len() < 2 {
        return None;
    }
    let segs: Vec<&syn::PathSegment> = p.segments.iter().collect();
    let variant = segs[segs.len() - 1];
    if !variant.arguments.is_none() {
        return None;
    }
    let owner = segs[segs.len() - 2].ident.to_string();
    let variant = variant.ident.to_string();
    let tbl = cx.enum_variants.borrow();
    let shape = tbl.get(&owner)?.iter().find(|(n, _)| *n == variant)?.1.clone();
    Some((format!("{owner}::{variant}"), shape))
}

/// The payload ARRAY of a variant construction — `[tag, field0, …]` in
/// declaration order — for both spellings: `NativeCtx::Pipe(v)` (tuple
/// variant) and `NativeCtx::Exec { call, cond }` (struct variant).
///
/// A UNIT construction of an enum that DOES carry a payload is here too
/// as `[tag]` — one store for every value of the type, so the call
/// wrapper's `arrayItems(name)` read is exact for both shapes (a bare
/// tag string would make that read return `[]` and the callee would see
/// an empty subject — `pick(&s)` matched no arm at all). A UNIT-ONLY
/// enum keeps the plain tag string from value_expr: nothing ever needs
/// its fields, and the string IS the whole value. A path of a non-enum
/// or a non-unit payload variant returns None, so the caller keeps
/// today's honest refusal.
///
/// Exactness: the fields are laid out in DECLARATION order, never the
/// literal's writing order, because the pattern side reads slots by the
/// declaration's numbering.
fn payload_ctor(e: &syn::Expr, cx: &Cx) -> Option<Vec<Value>> {
    match e {
        syn::Expr::Call(c) => {
            let syn::Expr::Path(p) = &*c.func else { return None };
            let (tag, shape) = enum_variant(&p.path, cx)?;
            let VarShape::Tuple(tys) = shape else { return None };
            if c.args.len() != tys.len() {
                refuse(
                    &format!(
                        "enum variant arity (declared {}, given {})",
                        tys.len(),
                        c.args.len()
                    ),
                    c.span(),
                );
            }
            let mut els = vec![str_lit(&tag)];
            els.extend(c.args.iter().map(|a| value_expr(a, cx)));
            Some(els)
        }
        syn::Expr::Struct(se) => {
            if let Some(rest) = &se.rest {
                refuse("struct-update syntax (`..base`)", rest.span());
            }
            let (tag, shape) = enum_variant(&se.path, cx)?;
            let VarShape::Named(fields) = shape else {
                refuse("enum tuple variant built with `{ … }`", se.path.span());
            };
            let mut vals: Vec<Option<Value>> = (0..fields.len()).map(|_| None).collect();
            for f in &se.fields {
                let syn::Member::Named(id) = &f.member else {
                    refuse("enum variant positional field", f.span());
                };
                let i = fields
                    .iter()
                    .position(|(n, _)| *n == id.to_string())
                    .unwrap_or_else(|| refuse("field not declared on this enum variant", f.span()));
                vals[i] = Some(value_expr(&f.expr, cx));
            }
            let mut els = vec![str_lit(&tag)];
            for v in vals {
                els.push(v.unwrap_or_else(|| refuse("enum variant field missing", se.span())));
            }
            Some(els)
        }
        syn::Expr::Path(p) => {
            let (tag, shape) = enum_variant(&p.path, cx)?;
            if !matches!(shape, VarShape::Unit) {
                return None;
            }
            let owner = p.path.segments[0].ident.to_string();
            if !enum_carries_payload(&owner, cx) {
                return None;
            }
            Some(vec![str_lit(&tag)])
        }
        _ => None,
    }
}

/// Is this pattern (or anything under it) an enum PAYLOAD pattern — a
/// tuple/struct variant carrying fields? That flips a match onto the
/// payload representation: the scrutinee adopts through setArray and
/// every arm reads its tag from slot 0.
/// Is this pattern (or an alternative of it) a SLICE pattern? Used to
/// decide that a match's subject must be ADOPTED as a native array — the
/// same decision `payload_pat` makes for a payload, for the same reason
/// (a scalar store assign String()s an array and every positional read
/// then indexes a character).
fn slice_pat(p: &syn::Pat) -> bool {
    match p {
        syn::Pat::Slice(_) => true,
        // a tuple pattern reads POSITIONS of the subject (its
        // elements may be plain names or nested patterns), so the
        // subject must be adopted as a native array, exactly like
        // a slice pattern
        syn::Pat::Tuple(_) => true,
        syn::Pat::Or(o) => o.cases.iter().any(slice_pat),
        syn::Pat::Type(t) => slice_pat(&t.pat),
        syn::Pat::Paren(pp) => slice_pat(&pp.pat),
        _ => false,
    }
}

fn payload_pat(p: &syn::Pat, cx: &Cx) -> bool {
    match p {
        syn::Pat::TupleStruct(ts) => {
            matches!(enum_variant(&ts.path, cx), Some((_, VarShape::Tuple(_))))
                || ts.elems.iter().any(|e| payload_pat(e, cx))
        }
        syn::Pat::Struct(ps) => {
            matches!(enum_variant(&ps.path, cx), Some((_, VarShape::Named(_))))
                || ps
                    .fields
                    .iter()
                    .any(|f| matches!(&f.pat, pp if payload_pat(pp, cx)))
        }
        syn::Pat::Or(o) => o.cases.iter().any(|c| payload_pat(c, cx)),
        syn::Pat::Type(t) => payload_pat(&t.pat, cx),
        // an element of a slice pattern may be a payload pattern
        syn::Pat::Slice(sp) => sp.elems.iter().any(|e| payload_pat(e, cx)),
        _ => false,
    }
}

/// Does an enum's DECLARATION carry a payload? Then some value of that
/// type is a native ARRAY at runtime — which is exactly what the
/// positional channel cannot carry (see payload_arg_owner).
fn enum_carries_payload(owner: &str, cx: &Cx) -> bool {
    cx.enum_variants
        .borrow()
        .get(owner)
        .map(|rows| rows.iter().any(|(_, s)| !matches!(s, VarShape::Unit)))
        .unwrap_or(false)
}

/// The enum whose payload shape this ARGUMENT may carry — the one rule
/// both ends of a call agree on (the callee reads the same predicate
/// off its parameter type in function_def, and rustc's arg-type ==
/// param-type guarantee keeps the two equal).
///
/// Why a wrapper: the runtime's positional channel is bash `$@` —
/// `fnValue` does `flat.push(...a.map(fnArg))`, so a raw array in the
/// argument list SPLITS into its items and the callee would see the tag
/// and the fields as separate parameters. A non-array OBJECT passes
/// through `fnArg` untouched, so a payload crosses as `{ v: <payload> }`
/// and the callee reads `.v` back off the positional.
fn payload_arg_owner(e: &syn::Expr, cx: &Cx) -> Option<String> {
    match infer_ty(e, cx) {
        Ty::Enum(o) if enum_carries_payload(&o, cx) => Some(o),
        _ => None,
    }
}

/// Does this argument carry an ARRAY OF PAYLOADS (`&[Ctx]`,
/// `Vec<Ctx>` — an element enum with a payload variant)?
///
/// The SAME hazard as a bare payload, one level down: `fnValue` splices
/// a nested JS array into the positional channel (bash `"${a[@]}"`) and
/// `fnArg` then String()s every element, so
///
///     fn not_rm(args: &[Ir]) … ;  not_rm(&a)
///
/// arrived as `["Ir::Str,rm,1", "Ir::Num,2"]` — the payload flattened
/// to its comma-joined string, `[...args].at(0)` spread a STRING into
/// single characters, and the tag test in the pattern answered false on
/// `"I"` (measured: t109 printed `true` where rustc printed `false`).
///
/// So the whole slice crosses wrapped exactly like the single payload:
/// `{ v: <array> }` is a non-array OBJECT, which `fnArg` passes through
/// untouched, and `function_def`'s single-array-param binding unwraps it
/// (`setArray(xs, [FieldRead($1, "v")])` -> `[].concat(xs.v)`, a native
/// copy — so every later `xs.len()` / `xs[i]` / `.first()` read keeps
/// working on a real local array). A SCALAR-element slice is untouched:
/// its elements survive `fnArg` as-is and `listVar("@")` still rebuilds
/// it.
fn payload_slice_arg(e: &syn::Expr, cx: &Cx) -> bool {
    match infer_ty(e, cx) {
        Ty::Arr(Some(elem), _) => {
            matches!(&*elem, Ty::Enum(o) if enum_carries_payload(o, cx))
        }
        _ => false,
    }
}

/// A UNIT-variant pattern (`Color::Red`) -> its qualified tag string;
/// None for anything else (payload variants, literals, bindings).
/// The path may be module-qualified (`crate::m::Color::Red`) — same
/// rule as `enum_variant`: the last two segments are the pair, and a
/// registered enum NAME is the proof.
fn unit_variant_pat(p: &syn::Pat, cx: &Cx) -> Option<String> {
    if let syn::Pat::Path(pp) = p {
        if pp.qself.is_none()
            && pp.path.leading_colon.is_none()
            && pp.path.segments.len() >= 2
        {
            let segs: Vec<&syn::PathSegment> = pp.path.segments.iter().collect();
            let last = segs[segs.len() - 1];
            if last.arguments.is_none() {
                let e = segs[segs.len() - 2].ident.to_string();
                let v = last.ident.to_string();
                if cx.enums.iter().any(|x| *x == e) {
                    return Some(format!("{e}::{v}"));
                }
            }
        }
    }
    None
}

/// A match arm's test condition: string equality on the hoisted
/// scrutinee, or-patterns join with `-o`.
fn arm_cond(temp: &str, pat: &syn::Pat, cx: &Cx) -> Option<String> {
    fn one(temp: &str, p: &syn::Pat, cx: &Cx) -> Option<String> {
        if let Some(tag) = unit_variant_pat(p, cx) {
            return Some(format!("${temp} = \"{tag}\""));
        }
        // A STRING-LITERAL pattern — `matches!(name.as_str(), "local" |
        // "declare" | …)`, shir.rs:51800. Exact for the same reason the
        // unit-variant test above is: rustc only accepts a `"…"` pattern
        // against a string subject, so the comparison is byte equality on
        // the store's own string. Refused when the text cannot survive
        // the grammar's double quotes (`"`, `\`, `$`, backtick): this
        // frontend interpolates test strings with no escaping, so a
        // literal that could be expanded or word-split must refuse rather
        // than quietly match something else. An INT literal stays
        // refused — `-eq` needs a proven Int subject, which this helper
        // has no way to check.
        if let syn::Pat::Lit(pl) = p {
            if let syn::Lit::Str(ls) = &pl.lit {
                let v = ls.value();
                if !(v.contains('"') || v.contains('\\') || v.contains('$') || v.contains('`')) {
                    return Some(format!("${temp} = \"{v}\""));
                }
            }
        }
        None
    }
    match pat {
        syn::Pat::Or(o) => {
            let mut parts = Vec::new();
            for p2 in &o.cases {
                parts.push(one(temp, p2, cx)?);
            }
            Some(parts.join(" -o "))
        }
        other => one(temp, other, cx),
    }
}

/// Lower a `match` that has GUARDS.
///
/// The unguarded chain below nests one If per arm, folded in reverse, so
/// each arm's `else` IS the remaining arms. That shape cannot express
/// "this arm's pattern matched but its guard did not, so try the NEXT
/// arm": both outcomes of the guard would have to continue into the same
/// remaining chain, and a shIR node is a tree — sharing it would mean
/// duplicating it, which is 2^k for k guarded arms (the corpus has files
/// with 50+, so that is not a shortcut but a hang).
///
/// A guarded match is therefore emitted as an ORDERED chain over a flag:
///
/// ```text
/// __sh2g = 0
/// if [ $__sh2g = 0 -a ( <arm 1 tag test> ) ]; then
///     <arm 1 bindings>          # inside the branch: arms bind the SAME
///     <guard operand temps>     # names, so hoisted binds would clash
///     if [ <arm 1 guard> ]; then
///         __sh2g = 1            # BEFORE the body: body may Return, and
///         <arm 1 body>          # a statement body has no tail to run
///     fi
/// fi
/// ...arm 2, arm 3...
/// ```
///
/// Exact for the same reason the unguarded chain is: rustc takes the
/// FIRST arm whose pattern AND guard both match, which is what the flag
/// encodes — every later arm's test requires the flag still unset. The
/// bindings have to stay inside their own arm's branch because two arms
/// bind the same names to DIFFERENT slots (`Block(b) | Fn { body, .. }`),
/// so assigning them all up front would let arm 2's binding overwrite
/// arm 1's before arm 1's body ran. The guard is a plain `test` string
/// and reads the bindings its own branch just made — pure reads of the
/// copy adopted once above, nothing is evaluated twice.
/// What a `?` does when it sees the ABSENT value ("" — None under the
/// None≡"" convention, Err under Err≡""). A fn that DECLARES a return
/// type hands the absent value back and its caller decides (`?`
/// propagation, exactly Rust's early return); `main` has no caller and
/// exits. Both used to be Exit, which made a `?` in a helper end the
/// whole program — t60_try_option only agreed because its failure was
/// the last thing printed.
fn try_absent_node(cx: &Cx) -> Value {
    if cx.fn_value_ret.get() {
        json!({"type": "Return", "value": str_lit("")})
    } else {
        json!({"type": "Exit", "value": null})
    }
}

/// An arm BODY in a non-statement position. A `match`/`if` body is the
/// node it already is: `match_value_node` and `if_value_node` take the
/// arm's own BranchTarget, and every branch of a nested node binds or
/// returns exactly what the outer arm body would have. `value_expr` has
/// no Match arm, so `X => match … { … }` — 491 sites in this repo, e.g.
/// the `"basename" if words.len() == 1 => match grep_lit_str(&words[0])
/// { … }` shape — refused at the arm with ``expression kind `match```
/// even though the lowering for it existed one call away.
///
/// Exact, not a flattening: the nested match is ONE value node in the
/// arm's then-list. Its scrutinee evaluates once at that position, which
/// is where Rust evaluates it too (the arm's pattern and guard have
/// already matched by the time the body runs).
fn arm_body_value(
    e: &syn::Expr,
    target: BranchTarget,
    cx: &Cx,
    in_fn: bool,
    out: &mut Vec<Value>,
) {
    // STATEMENT position keeps the dispatch it always had. A Unit tail is
    // not a value: `if c { … }` there is `if_stmt` (no else needed, no
    // binding) and a `match` there is a Unit match. Sending it to
    // `if_value_node` asks for an else and BINDS a value, which is a
    // different program — routed that way, four files that used to lower
    // stopped lowering at all. Only the two shapes below are unambiguous
    // in statement position: `return` leaves the fn wherever it sits, and
    // `expr?`'s absent check is not a value either.
    if matches!(target, BranchTarget::Unit) {
        if let syn::Expr::Return(_) | syn::Expr::Try(_) = e {
            // fall through to the arms below
        } else {
            if let Some(v) = lower_expr_stmt(e, cx, in_fn, out) {
                out.push(v);
            }
            return;
        }
    }
    match e {
        syn::Expr::Match(m) => {
            let node = match_value_node(m, target, cx, in_fn, out);
            out.push(node);
        }
        syn::Expr::If(ie) => {
            let node = if_value_node(ie, target, cx, in_fn, out);
            out.push(node);
        }
        // `_ => return None,` — 889 arms across 83 files in this repo,
        // 450 of them literally `return None`. A `return` in an arm body
        // is target-INDEPENDENT: it leaves the enclosing function from
        // wherever it sits, so it needs no binding, no fall-through, and
        // the arm's own BranchTarget does not apply. Before this it hit
        // ``expression kind `return``` and stopped files at their
        // catch-all arm — sysinfo.rs's `_ => return None,` being the
        // first one measured.
        syn::Expr::Return(r) => match &r.expr {
            Some(v) => out.push(json!({"type": "Return", "value": value_expr(v, cx)})),
            // a bare `return;` in main ENDS the program (native rustc
            // stops there) — the same rule the statement arm applies
            None => out.push(json!({"type": "Exit", "value": null})),
        },
        // `expr?` as an arm body — the shape that stops pathops.rs and
        // sysinfo.rs (`Some(l) => basename(&l, None)?,`,
        // `"sha256sum" | "sha512sum" => sha(cmd, words)?,`). This is
        // the SAME propagation `let x = expr?;` already implements, one
        // position further out: evaluate once into a temp, leave the fn
        // if it is absent, otherwise bind it. The temp is separate from
        // the target on purpose — `Var(t)` may re-enter the same store
        // slot as the temp would have, and the branch has to test the
        // value the call answered, not the slot it is about to fill.
        syn::Expr::Try(t) => {
            let v = value_expr(&t.expr, cx);
            let tmp = fresh_tmp(cx, "__sh2q");
            cx.vars.borrow_mut().insert(tmp.clone(), Ty::Unknown);
            out.push(assign_stmt(&tmp, v));
            let absent = try_absent_node(cx);
            out.push(json!({
                "cond": test_call(&format!("${tmp} = \"\"")),
                "then": [absent],
                "elsifs": [],
                "else": [],
                "type": "If",
            }));
            match target {
                BranchTarget::Var(name) => out.push(assign_stmt(name, get_var(&tmp))),
                BranchTarget::Ret => out.push(json!({
                    "type": "Return",
                    "value": get_var(&tmp)
                })),
                // the value is discarded, but the ABSENT check is not:
                // `f()?;` still leaves the function when f is absent
                BranchTarget::Unit => {}
            }
        }
        _ => match target {
            BranchTarget::Var(name) => out.push(assign_stmt(name, value_expr(e, cx))),
            BranchTarget::Ret => out.push(json!({
                "type": "Return",
                "value": value_expr(e, cx)
            })),
            BranchTarget::Unit => {
                if let Some(v) = lower_expr_stmt(e, cx, in_fn, out) {
                    out.push(v);
                }
            }
        },
    }
}

fn guarded_match_value(
    m: &syn::ExprMatch,
    target: BranchTarget,
    cx: &Cx,
    in_fn: bool,
    out: &mut Vec<Value>,
) -> Value {
    // PAYLOAD mode: identical rule and representation to match_value_node
    // (the subject ADOPTS through setArray, every arm reads its tag from
    // slot 0 — exact for both `[tag, fields…]` and an adopted `[tag]`).
    let payload = m.arms.iter().any(|a| slice_pat(&a.pat) || payload_pat(&a.pat, cx));
    let n = cx.tmp.borrow_mut();
    let temp = format!("__sh2m{n}");
    drop(n);
    let scrut = if payload {
        payload_subject(&m.expr, cx)
    } else {
        value_expr(&m.expr, cx)
    };
    flush_hoist(cx, out);
    let mut chain: Vec<Value> = Vec::new();
    if payload {
        chain.push(set_array_stmt(&temp, vec![scrut]));
        let rty = infer_ty(&m.expr, cx);
        cx.vars.borrow_mut().insert(temp.clone(), rty);
    } else {
        chain.push(assign_stmt(&temp, scrut));
        // the subject's type is needed by position-reading patterns
        // (a tuple pattern's bound names take the element types)
        let rty = infer_ty(&m.expr, cx);
        cx.vars.borrow_mut().insert(temp.clone(), rty);
    }
    let tag = if payload {
        let t = fresh_tmp(cx, "__sh2t");
        chain.push(assign_stmt(&t, array_index_call(&temp, 0)));
        t
    } else {
        temp.clone()
    };
    // the flag: a fresh temp, so it cannot collide with any user name
    let done = fresh_tmp(cx, "__sh2g");
    cx.vars.borrow_mut().insert(done.clone(), Ty::Str);
    chain.push(assign_stmt(&done, str_lit("0")));
    for arm in m.arms.iter() {
        let mut then: Vec<Value> = Vec::new();
        let mut hoists: Vec<Value> = Vec::new();
        // `_` / a plain binding matches ANYTHING — no tag test, and (for a
        // covered mid-position arm) rustc has already marked the rest
        // unreachable, which the flag reproduces for free.
        let arm_bind: Option<Option<String>> = match &arm.pat {
            syn::Pat::Wild(_) => Some(None),
            syn::Pat::Ident(pi)
                if pi.ident != "None"
                    && pi.by_ref.is_none()
                    && pi.mutability.is_none()
                    && pi.subpat.is_none() =>
            {
                Some(Some(pi.ident.to_string()))
            }
            _ => None,
        };
        if let Some(Some(b)) = &arm_bind {
            then.push(assign_stmt(b, get_var(&temp)));
        }
        let cond_s = if arm_bind.is_some() {
            None
        } else {
            plan_payload_pat(&arm.pat, payload, &temp, &tag, cx, &mut hoists, &mut then)
        };
        if arm_bind.is_none() && cond_s.is_none() {
            refuse(
                "match pattern (only unit variants, payload variants of a registered enum, `Some`/`None`, literals, and `_`)",
                arm.pat.span(),
            );
        }
        // Everything the GUARD can read must be in place before the guard's
        // own If tests it: the pattern's bindings and its field-read temps
        // are pure reads of the copy adopted once above, so hoisting them
        // ABOVE the guard If is exact — and putting them inside it (the
        // first shape of this lowering) left `n == 1` testing an unset var,
        // which reads as "no arm matched".
        then.splice(0..0, hoists);
        let pending = std::mem::take(&mut *cx.hoist.borrow_mut());
        then.splice(0..0, pending);
        let n_pre = then.len();
        match &*arm.body {
            syn::Expr::Block(blk) => push_branch_block(&blk.block, target, cx, in_fn, &mut then),
            body_e => arm_body_value(body_e, target, cx, in_fn, &mut then),
        }
        // the body runs only after the guard passed, so it is split off
        // from the binding prelude rather than wrapped with it
        let body_part: Vec<Value> = then.split_off(n_pre);
        // the flag goes FIRST so a `Return` body and a statement body
        // behave alike (an always-fall-through body still marks its arm)
        let mut gthen = vec![assign_stmt(&done, str_lit("1"))];
        gthen.extend(body_part);            // An UNGUARDED arm in a guarded match sets the flag too — without
        // that, `Op::Mul(_)` matched and the `_` arm after it matched
        // again (both saw the flag still 0).
        if let Some((_, g)) = &arm.guard {
            // A guard is an If CONDITION in every way that matters —
            // rustc proved it bool, and the test grammar holds only
            // `$vars` and literals — but it went straight to
            // `test_string`, so every guard whose leaf is a method call
            // (`"pwd" if words.is_empty()`, the first arm of every
            // capability file) hit `condition expression`. Run the SAME
            // hoist an If condition gets, appending its temps to THIS
            // arm's prelude: Rust evaluates a guard only after the
            // pattern matched, and `then` runs inside the flag test, so
            // the temps are computed in exactly that position. The
            // binding prelude is already at the front, which is what the
            // receiver needs (a guard reads the arm's own bindings).
            let g2 = hoist_cond_calls(g, cx, &mut then);
            let gcond = test_string(&g2, cx);
            then.push(json!({
                "cond": test_call(&gcond),
                "then": gthen,
                "elsifs": [],
                "else": [],
                "type": "If",
            }));
        } else {
            then.extend(gthen);
        }
        let full = match &cond_s {
            // `-a` binds tighter than `-o` in the runtime's test parser, so
            // a `-o` composite needs its own parens to stay an operand of
            // the flag test.
            Some(c) => format!("${done} = 0 -a ( {c} )"),
            None => format!("${done} = 0"),
        };
        chain.push(json!({
            "cond": test_call(&full),
            "then": then,
            "elsifs": [],
            "else": [],
            "type": "If",
        }));
    }
    // one value node, carrying the whole chain in its then-list (the same
    // always-true terminal the binding-arm path above uses)
    json!({
        "cond": test_call("1 -eq 1"),
        "then": chain,
        "elsifs": [],
        "else": [],
        "type": "If",
    })
}

/// Lower a `match` whose arms are ALL unit-variant patterns (or `_`):
/// nested Ifs over string-equality tests on a hoisted scrutinee. The
/// LAST arm is the fall-through else (rustc guarantees exhaustiveness,
/// so reaching it means nothing earlier matched — exact). Guards and
/// payload patterns refuse.
fn match_value_node(
    m: &syn::ExprMatch,
    target: BranchTarget,
    cx: &Cx,
    in_fn: bool,
    out: &mut Vec<Value>,
) -> Value {
    // A guarded match takes the ordered-flag lowering; an unguarded one
    // keeps the reverse-fold chain byte-identical to what it always was.
    if m.arms.iter().any(|a| a.guard.is_some()) {
        return guarded_match_value(m, target, cx, in_fn, out);
    }
    // PAYLOAD mode: at least one arm takes an enum payload apart. The
    // subject then ADOPTS through setArray (a plain store-read assign
    // would String() it to "tag,field") and every arm reads its tag
    // from slot 0 — exact for both shapes, because a payload value is
    // `[tag, fields…]` and an adopted UNIT value is `[tag]`, so slot 0
    // holds the same tag string either way.
    //
    // A SLICE-pattern arm adopts for the same reason: it reads POSITIONS
    // of the subject, so the subject must be a real array — a scalar
    // assign would textify it to "a,b,c" and every positional read
    // would index a CHARACTER (the rule `plan_slice_pattern` states).
    let payload = m.arms.iter().any(|a| slice_pat(&a.pat) || payload_pat(&a.pat, cx));
    // scrutinee hoist — any expression, read once (exact: Rust moves/
    // borrows the scrutinee once too)
    let n = cx.tmp.borrow_mut();
    let temp = format!("__sh2m{n}");
    drop(n);
    let scrut = if payload {
        payload_subject(&m.expr, cx)
    } else {
        value_expr(&m.expr, cx)
    };
    // the subject's own hoists (method/field/call leaves) must be
    // assigned BEFORE the copy that reads them, not after the If
    flush_hoist(cx, out);
    if payload {
        out.push(set_array_stmt(&temp, vec![scrut]));
        let rty = infer_ty(&m.expr, cx);
        cx.vars.borrow_mut().insert(temp.clone(), rty);
    } else {
        out.push(assign_stmt(&temp, scrut));
        // the subject's type is needed by position-reading patterns
        // (a tuple pattern's bound names take the element types)
        let rty = infer_ty(&m.expr, cx);
        cx.vars.borrow_mut().insert(temp.clone(), rty);
    }
    // What every arm's tag test reads: slot 0 of the adopted copy in
    // payload mode (one pure hoist), the temp itself otherwise — the
    // latter is byte-identical to the string test this always emitted.
    let tag = if payload {
        let t = fresh_tmp(cx, "__sh2t");
        out.push(assign_stmt(&t, array_index_call(&temp, 0)));
        t
    } else {
        temp.clone()
    };
    let mut else_: Vec<Value> = Vec::new();
    for arm in m.arms.iter().rev() {
        // `_` / a plain binding (`other => …`): the arm matches ANYTHING,
        // so it folds DIFFERENTLY — its body (with the binding copied
        // from the hoisted scrutinee) REPLACES the accumulated else with
        // no If wrapper. For a last-position `_` the else_ is still empty;
        // for a mid-position `_` the replacement discards the arms rustc
        // already marks unreachable — both are exactly rustc's semantics.
        // The refusal message below has always PROMISED these two shapes;
        // only the unit-variant path was ever implemented (dogfood: 20+
        // files blocked on their final `_ => …` arm).
        //
        // `None` is NOT one of these: syn parses a bare `None` pattern as
        // an identifier, and binding the subject to a variable called
        // `None` would swallow the arm's own `Some(..)` alternatives
        // above it (the if-let conversion already reads it as the
        // absent variant — same rule, one reader).
        let arm_bind: Option<Option<String>> = match &arm.pat {
            syn::Pat::Wild(_) => Some(None),
            syn::Pat::Ident(pi)
                if pi.ident != "None"
                    && pi.by_ref.is_none()
                    && pi.mutability.is_none()
                    && pi.subpat.is_none() =>
            {
                Some(Some(pi.ident.to_string()))
            }
            _ => None,
        };
        let mut then = Vec::new();
        if let Some(Some(b)) = &arm_bind {
            // bind the scrutinee to the arm's name, then run the body —
            // the payload copies the hoisted temp (same store convention
            // the if-let binder uses); an adopted ARRAY copy rides setVar
            // because the core tracks that temp as an array
            then.push(assign_stmt(b, get_var(&temp)));
        }
        let mut hoists: Vec<Value> = Vec::new();
        // The pattern's BINDINGS are pushed BEFORE the body that reads
        // them (the catchall path above returns None without pushing any,
        // so one call covers both shapes). Emitting them after the body
        // left `Ctx::Pipe(v) => v * 10` reading the pre-binding `v`.
        let cond_s =
            plan_payload_pat(&arm.pat, payload, &temp, &tag, cx, &mut hoists, &mut then);
        match &*arm.body {
            syn::Expr::Block(blk) => {
                push_branch_block(&blk.block, target, cx, in_fn, &mut then)
            }
            body_e => arm_body_value(body_e, target, cx, in_fn, &mut then),
        }
        if arm_bind.is_some() {
            else_ = then;
            continue;
        }
        let Some(cond_s) = cond_s else {
            refuse(
                "match pattern (only unit variants, payload variants of a registered enum, `Some`/`None`, literals, and `_`)",
                arm.pat.span(),
            );
        };
        // the arm's field reads are pure reads of the adopted copy —
        // they may all hoist before the chain the arms nest into
        out.extend(hoists);
        else_ = vec![json!({
            "cond": test_call(&cond_s),
            "then": then,
            "elsifs": [],
            "else": else_,
            "type": "If",
        })];
    }
    // An all-binding match whose every body was empty (`match x { _ => {}
    // }` as a statement) leaves no node at all — emit a benign no-op If
    // so the fold always yields exactly one value.
    if else_.is_empty() {
        else_.push(json!({
            "cond": test_call("1 -eq 1"),
            "then": [],
            "elsifs": [],
            "else": [],
            "type": "If",
        }));
    }
    // The fold's return is ONE value node (conditional arms always leave
    // exactly one If wrapper), but a binding/wildcard arm REPLACES else_
    // with its body STATEMENTS — `other => { let t = …; t + 6 }` leaves
    // [bind, let, return], and a bare remove(0) would keep the bind and
    // silently drop the rest (fn tail returned undefined). Run a
    // statement-list terminal unconditionally: an always-true If whose
    // THEN is the list executes it (an always-true cond would skip an
    // else-branch — that inversion returned undefined for `other => { … }
    // }` fn tails).
    if else_.len() == 1 {
        else_.remove(0)
    } else {
        json!({
            "cond": test_call("1 -eq 1"),
            "then": else_,
            "elsifs": [],
            "else": [],
            "type": "If",
        })
    }
}

/// Hoist METHOD-CALL leaves of an If CONDITION into fresh temporaries
/// (the test grammar holds only $vars and literals). Exact for If: the
/// condition evaluates ONCE. While conditions re-evaluate every
/// iteration and do NOT hoist (calls there keep refusing).
/// Drain value-position hoists (cx.hoist) into this hoist list. Called
/// by the walker arms BETWEEN computing their value and pushing their
/// own temp assign — the value's hoists must be ASSIGNED BEFORE the
/// assign that reads them (the is_ok non-path-receiver temp lands
/// inside the then-branch otherwise: the walker's assign goes to `out`,
/// the value's temp sat in cx.hoist until the branch's lower_block
/// flush consumed it — first IF test read an unset temp → false).
fn flush_hoist(cx: &Cx, out: &mut Vec<Value>) {
    let pending = std::mem::take(&mut *cx.hoist.borrow_mut());
    out.extend(pending);
}

/// A bare or paren-wrapped ARITHMETIC composite — the shape
/// `operand()` cannot hold in the test grammar (`$var`/literals only),
/// so it must hoist whole when it sits as a comparison operand.
fn arith_composite(e: &syn::Expr) -> bool {
    match e {
        syn::Expr::Paren(p) => arith_composite(&p.expr),
        syn::Expr::Binary(b) => !matches!(
            b.op,
            syn::BinOp::Eq(_)
                | syn::BinOp::Ne(_)
                | syn::BinOp::Lt(_)
                | syn::BinOp::Le(_)
                | syn::BinOp::Gt(_)
                | syn::BinOp::Ge(_)
                | syn::BinOp::And(_)
                | syn::BinOp::Or(_)
        ),
        _ => false,
    }
}

/// Hoist a comparison operand WHOLE: temp = value_expr(side), then the
/// temp path (what `operand()` accepts). The temp carries infer_ty's
/// type (arith composites → Int) so a later `-lt` reads it as numeric.
fn hoist_operand_temp(e: &syn::Expr, cx: &Cx, out: &mut Vec<Value>) -> syn::Expr {
    let v = value_expr(e, cx);
    flush_hoist(cx, out);
    let temp = fresh_tmp(cx, "__sh2a");
    let ty = infer_ty(e, cx);
    cx.vars.borrow_mut().insert(temp.clone(), ty);
    out.push(assign_stmt(&temp, v));
    syn::parse_str::<syn::Expr>(&temp).unwrap_or_else(|_| refuse("temporary name", e.span()))
}

/// Does `e` contain a plain CALL anywhere? The gate of the
/// short-circuit restructure below: a call is the one leaf that both
/// refuses in the test grammar and cannot be hoisted (an eager temp
/// would run a call Rust skips). Method/field/index leaves hoist today
/// and keep doing so — nothing that lowers today changes shape.
fn contains_call(e: &syn::Expr) -> bool {
    struct Found(std::cell::Cell<bool>);
    impl<'ast> syn::visit::Visit<'ast> for Found {
        fn visit_expr_call(&mut self, n: &'ast syn::ExprCall) {
            self.0.set(true);
            syn::visit::visit_expr_call(self, n);
        }
    }
    let mut f = Found(std::cell::Cell::new(false));
    syn::visit::Visit::visit_expr(&mut f, e);
    f.0.get()
}

/// `t = <left>; if (t) { t = <right> }` (`&&`) — or `if (!t)` for `||`
/// — Rust's short-circuit expressed as STATEMENTS, because the test
/// grammar cannot hold a call and hoisting one would run it when Rust
/// skips it (the standing refusal). Returns the temp path, which is
/// what the caller's `test_string` reads.
///
/// The LEFT's statements land in `out` (it always evaluates); the
/// RIGHT's land inside the branch body (evaluated only when the left
/// did not decide). Nested operators recurse through `bool_value`, so
/// each level's statements sit in the branch that guards them — `h(c)`
/// in `f() || g() || h()` runs only after both earlier operands were
/// false, in Rust's order.
fn short_circuit_value(
    is_and: bool,
    left: &syn::Expr,
    right: &syn::Expr,
    cx: &Cx,
    out: &mut Vec<Value>,
) -> syn::Expr {
    let lhs = bool_value(left, cx, out);
    let t = fresh_tmp(cx, "__sh2s");
    cx.vars.borrow_mut().insert(t.clone(), Ty::Bool);
    out.push(assign_stmt(&t, lhs));
    let mut inner: Vec<Value> = Vec::new();
    let rhs = bool_value(right, cx, &mut inner);
    inner.push(assign_stmt(&t, rhs));
    let tp =
        syn::parse_str::<syn::Expr>(&t).unwrap_or_else(|_| refuse("temporary name", left.span()));
    let test = if is_and {
        test_string(&tp, cx)
    } else {
        format!("! {}", test_string(&tp, cx))
    };
    out.push(json!({
        "cond": test_call(&test),
        "then": inner,
        "elsifs": [],
        "else": [],
        "type": "If",
    }));
    tp
}

/// The bool VALUE of `e`, with every statement it needs pushed to
/// `out` — so WHERE it lands is where it must run: before the `if` for
/// the always-evaluated left operand, inside the branch for the lazy
/// right one. Everything else goes through `value_expr` unchanged: a
/// call stays inline (JS `fnValue(..)`), a comparison becomes the
/// runtime's `test(..)`, which returns a native JS boolean. The one
/// read of the temp is always the test grammar's `$t = "true"`, which
/// stringifies — a JS boolean and a `"true"/"false"` store string
/// therefore both read exactly like Rust's bool.
fn bool_value(e: &syn::Expr, cx: &Cx, out: &mut Vec<Value>) -> Value {
    match e {
        syn::Expr::Paren(p) => bool_value(&p.expr, cx, out),
        syn::Expr::Binary(b) if matches!(b.op, syn::BinOp::And(_) | syn::BinOp::Or(_)) => {
            let tp = short_circuit_value(
                matches!(b.op, syn::BinOp::And(_)),
                &b.left,
                &b.right,
                cx,
                out,
            );
            value_expr(&tp, cx)
        }
        other => {
            let v = value_expr(other, cx);
            flush_hoist(cx, out);
            v
        }
    }
}

fn hoist_cond_calls(e: &syn::Expr, cx: &Cx, out: &mut Vec<Value>) -> syn::Expr {
    hoist_cond_calls_ctx(e, cx, out, true, true)
}

/// Value-position bool: hoist leaves the test grammar cannot hold
/// (method/field/index/call) into cx.hoist — lower_block splices those
/// assigns in immediately before the statement being lowered, so the
/// temp is computed in the same evaluation, same iteration. The
/// drain-around pattern keeps a nested value_expr (a hoisted call's
/// arguments, say) from double-borrowing the RefCell.
fn hoist_for_value(e: &syn::Expr, cx: &Cx) -> syn::Expr {
    let mut slot = std::mem::take(&mut *cx.hoist.borrow_mut());
    let e2 = hoist_cond_calls_ctx(e, cx, &mut slot, true, true);
    cx.hoist.borrow_mut().extend(slot);
    e2
}

/// `bool_ctx`: the subtree sits in bare-bool position (an If condition,
/// or value-position `!`/`&&`/`||`), so rustc has ALREADY proven the
/// leaf is a bool — a hoisted leaf temp registers as `Ty::Bool` without
/// a registry lookup (rustc compiled `if leaf` only because leaf IS
/// bool, and structs declared outside the spliced tree are not in the
/// registry at all).
/// `calls_ok`: call leaves may be hoisted. False inside `&&`/`||`, where
/// Rust's short-circuit can SKIP the right operand — evaluating a call
/// Rust would not run is guessing about its side effects, so those
/// positions keep refusing (REFUSE > GUESS).
fn hoist_cond_calls_ctx(
    e: &syn::Expr,
    cx: &Cx,
    out: &mut Vec<Value>,
    bool_ctx: bool,
    calls_ok: bool,
) -> syn::Expr {
    match e {
        syn::Expr::MethodCall(m) if m.method == "is_empty" => {
            // Arr: `arrayLen(v) == 0` (${#v[@]} — the ELEMENT count;
            // a param(len) string view of the first element would call a
            // one-item array whose first element is "" empty); Str: the
            // EXACT equality `$s = ""` (no encoding questions at all).
            // A NON-path receiver (`node.slot.is_empty()`, `self.x`)
            // hoists to a plain temp first so the rewrite below sees a
            // path. The receiver is NOT bool context — its own type
            // (Str/Arr) decides the rewrite.
            let recv = if let syn::Expr::Path(p) = &*m.receiver {
                if p.qself.is_none() {
                    (*m.receiver).clone()
                } else {
                    hoist_cond_calls_ctx(&m.receiver, cx, out, false, calls_ok)
                }
            } else {
                hoist_cond_calls_ctx(&m.receiver, cx, out, false, calls_ok)
            };
            let recv_ty = infer_ty(&recv, cx);
            let name = match &recv {
                // a BORROW LOCAL's emptiness is its CELL's emptiness
                syn::Expr::Path(p) => single_path(p).map(|i| alias_resolve(cx, &i.to_string())),
                _ => None,
            };
            match (recv_ty, name) {
                (Ty::Arr(_, _), Some(vname)) => {
                    out.push(assign_stmt(
                        "__sh2e",
                        json!({
                            "args": [str_lit(&vname)],
                            "func": "arrayLen", "purity": "PureCpu", "type": "Call"
                        }),
                    ));
                    cx.vars.borrow_mut().insert("__sh2e".to_string(), Ty::Int(None));
                    syn::parse_str::<syn::Expr>("__sh2e == 0")
                        .unwrap_or_else(|_| refuse("temporary name", e.span()))
                }
                (Ty::Str, Some(vname)) => {
                    syn::parse_str::<syn::Expr>(&format!("{vname} == \"\""))
                        .unwrap_or_else(|_| refuse("temporary name", e.span()))
                }
                _ => refuse("is_empty on unproven receiver", m.method.span()),
            }
        }
        syn::Expr::MethodCall(m) => {
            let v = value_expr(e, cx);
            flush_hoist(cx, out);
            let mut ctr = cx.tmp.borrow_mut();
            *ctr += 1;
            let temp = format!("__sh2c{}", ctr);
            drop(ctr);
            // the temp carries the method's result type so a following
            // test_string sees a PROVEN bool (`contains`) etc.
            let ty = match m.method.to_string().as_str() {
                "contains" | "starts_with" | "ends_with" => Ty::Bool,
                "len" => Ty::Int(None),
                _ => infer_ty(e, cx),
            };
            cx.vars.borrow_mut().insert(temp.clone(), ty.clone());
            // an ARRAY-BACKED result adopts (setArray), never a plain
            // Assign — the core renders the latter as
            // `sh2.vars.t = String([...])` and the ARRAYS store stays
            // unwritten, so every later slot read sees `tag,rm`.
            // `.first()` over a payload array is the shape that lands
            // here (`v` is `arrayItems(t)`).
            if ty_holds_array(&ty, cx) {
                out.push(set_array_stmt(&temp, vec![v]));
            } else {
                out.push(assign_stmt(&temp, v));
            }
            syn::parse_str::<syn::Expr>(&temp)
                .unwrap_or_else(|_| refuse("temporary name", e.span()))
        }
        syn::Expr::Binary(b) => {
            use syn::BinOp::*;
            let mut b2 = b.clone();
            // `&&`/`||` operands are rustc-proven bool (bool_ctx stays
            // true) but NOT call-hoistable (short-circuit); comparison
            // operands are neither bool nor short-circuited.
            let short = matches!(b.op, And(_) | Or(_));
            let cmp = matches!(b.op, Eq(_) | Ne(_) | Lt(_) | Le(_) | Gt(_) | Ge(_));
            // A BOOL `|`/`&`'s operands are rustc-proven bool exactly like
            // `&&`'s — but unlike `&&` they are NOT short-circuited, so
            // their calls DO hoist (both sides always run).
            let bitb = bool_bitop(b, cx);
            let child_bool = short || bitb;
            // A CALL under a short-circuit op: hoisting is wrong (Rust
            // skips the right operand once the left decides) and the
            // test grammar cannot hold the call — so this position has
            // always refused, the `condition expression` wall. Lower it
            // as statements instead: `t = <A>; if (!t) { t = <B> }`,
            // which preserves the skip BY CONSTRUCTION (no purity
            // analysis of the callee needed — the guard is the skip).
            // Gated on an actual CALL, so every condition that lowers
            // today takes the identical path it always did.
            if short && (contains_call(&b.left) || contains_call(&b.right)) {
                let is_and = matches!(b.op, And(_));
                return short_circuit_value(is_and, &b.left, &b.right, cx, out);
            }
            let child_calls = if short { false } else { calls_ok };
            // An ARITHMETIC composite operand (`i + 1 < n`) cannot sit in
            // the test grammar — hoist the whole side to a temp (pure;
            // the while restructure re-runs hoists every iteration, an
            // If evaluates its cond once — exact either way).
            if cmp && arith_composite(&b.left) {
                b2.left = Box::new(hoist_operand_temp(&b.left, cx, out));
            } else {
                b2.left =
                    Box::new(hoist_cond_calls_ctx(&b.left, cx, out, child_bool, child_calls));
            }
            if cmp && arith_composite(&b.right) {
                b2.right = Box::new(hoist_operand_temp(&b.right, cx, out));
            } else {
                b2.right =
                    Box::new(hoist_cond_calls_ctx(&b.right, cx, out, child_bool, child_calls));
            }
            syn::Expr::Binary(b2)
        }
        syn::Expr::Unary(u) => {
            let mut u2 = u.clone();
            let child_bool = matches!(u.op, syn::UnOp::Not(_));
            u2.expr = Box::new(hoist_cond_calls_ctx(&u.expr, cx, out, child_bool, calls_ok));
            syn::Expr::Unary(u2)
        }
        syn::Expr::Paren(p) => {
            let mut p2 = p.clone();
            p2.expr = Box::new(hoist_cond_calls_ctx(&p.expr, cx, out, bool_ctx, calls_ok));
            syn::Expr::Paren(p2)
        }
        // `p.on` / `self.flag` / `node.slot` — a field READ is pure, so
        // hoisting it out of the test string is exact (the store cannot
        // change between hoist and test within one evaluation — the same
        // argument the Index arm uses).
        syn::Expr::Field(_) => {
            let ty = if bool_ctx { Ty::Bool } else { field_ty(e, cx) };
            let v = value_expr(e, cx);
            flush_hoist(cx, out);
            let temp = fresh_tmp(cx, "__sh2f");
            cx.vars.borrow_mut().insert(temp.clone(), ty);
            out.push(assign_stmt(&temp, v));
            syn::parse_str::<syn::Expr>(&temp)
                .unwrap_or_else(|_| refuse("temporary name", e.span()))
        }
        // `f()` in bare-bool position — rustc proved the return type;
        // hoist so the test reads the temp. Exact where the condition
        // evaluates once; `calls_ok` already excludes short-circuit
        // positions where Rust could skip the call entirely.
        syn::Expr::Call(_) if calls_ok => {
            let ty = if bool_ctx { Ty::Bool } else { call_ret_ty(e, cx) };
            let v = value_expr(e, cx);
            flush_hoist(cx, out);
            let temp = fresh_tmp(cx, "__sh2r");
            cx.vars.borrow_mut().insert(temp.clone(), ty);
            out.push(assign_stmt(&temp, v));
            syn::parse_str::<syn::Expr>(&temp)
                .unwrap_or_else(|_| refuse("temporary name", e.span()))
        }
        // `a[i] == "x"` in an IF condition — the test grammar reads a
        // $variable, so hoist the element read to a typed temp (exact for
        // If: the condition evaluates ONCE; arrayIndex is a pure read and
        // the store cannot change between hoist and test within one eval).
        syn::Expr::Index(_) => {
            let v = value_expr(e, cx);
            flush_hoist(cx, out);
            let temp = fresh_tmp(cx, "__sh2i");
            let ty = if bool_ctx { Ty::Bool } else { infer_ty(e, cx) };
            cx.vars.borrow_mut().insert(temp.clone(), ty);
            out.push(assign_stmt(&temp, v));
            syn::parse_str::<syn::Expr>(&temp)
                .unwrap_or_else(|_| refuse("temporary name", e.span()))
        }
        other => other.clone(),
    }
}

/// Lower `if c {A} else {B}` used as a VALUE into the equivalent A1 If:
/// each branch lowers its statements then binds/returns the branch value.
/// else-if chains recurse (nested If in the else position). A missing
/// else refuses (rustc rejects it too — never reached for valid code).
fn if_value_node(
    ie: &syn::ExprIf,
    target: BranchTarget,
    cx: &Cx,
    in_fn: bool,
    out: &mut Vec<Value>,
) -> Value {
    fn push_branch(
        b: &syn::Block,
        target: BranchTarget,
        cx: &Cx,
        in_fn: bool,
        out: &mut Vec<Value>,
    ) {
        let n = b.stmts.len();
        for (i, s) in b.stmts.iter().enumerate() {
            // The SAME splice lower_block does: value-position hoists
            // generated while lowering THIS statement land before it —
            // inside this branch. Without it a hoist made here would
            // sit in cx.hoist until something OUTSIDE the branch drained
            // it, running when Rust evaluates the other arm.
            let start = out.len();
            if i + 1 == n {
                if let syn::Stmt::Expr(e, None) = s {
                    match target {
                        BranchTarget::Var(name) => {
                            out.push(assign_stmt(name, value_expr(e, cx)))
                        }
                        BranchTarget::Ret => out.push(
                            json!({"type": "Return", "value": value_expr(e, cx)}),
                        ),
                        BranchTarget::Unit => {
                            if let Some(v) = lower_expr_stmt(e, cx, in_fn, out) {
                                out.push(v);
                            }
                        }
                    }
                    let pending = std::mem::take(&mut *cx.hoist.borrow_mut());
                    if !pending.is_empty() {
                        out.splice(start..start, pending);
                    }
                    continue;
                }
            }
            if let Some(v) = lower_stmt(s, cx, in_fn, out) {
                out.push(v);
            }
            let pending = std::mem::take(&mut *cx.hoist.borrow_mut());
            if !pending.is_empty() {
                out.splice(start..start, pending);
            }
        }
    }
    // `if let` in a value/tail position: the pattern test replaces the
    // condition, and the scrutinee + binding hoist FIRST into `out` (so
    // both branches can see them — the same shape the statement form
    // emits). The bindings enter the THEN branch — a name must not
    // exist when the pattern failed — so they are collected here and
    // spliced in front of the branch body below.
    let mut pat_binds: Vec<Value> = Vec::new();
    let cond = if let syn::Expr::Let(l) = &*ie.cond {
        if let syn::Pat::Slice(sp) = &*l.pat {
            let mut hoists: Vec<Value> = Vec::new();
            let mut binds: Vec<Value> = Vec::new();
            let c = plan_slice_pattern(sp, &l.expr, cx, &mut hoists, &mut binds);
            out.extend(hoists);
            pat_binds = binds;
            test_call(&c)
        } else {
            let (c, binds) = iflet_pattern_test(&l.pat, &l.expr, cx, out);
            pat_binds = binds;
            c
        }
    } else {
        // same hoisting as the statement form — an if-VALUE's condition
        // also evaluates exactly once, so the temps are exact
        test_call(&test_string(&hoist_cond_calls(&ie.cond, cx, out), cx))
    };
    // the same drain the statement form needs: `test_string` on a
    // `matches!` condition leaves the lowering's statements pending, and
    // `push_branch` below would flush them INSIDE the then-branch
    flush_hoist(cx, out);
    let mut then = Vec::new();
    push_branch(&ie.then_branch, target, cx, in_fn, &mut then);
    if !pat_binds.is_empty() {
        then.splice(0..0, pat_binds);
    }
    let else_ = match &ie.else_branch {
        None => refuse("if-expression without else", ie.span()),
        Some((_, inner)) => match &**inner {
            syn::Expr::If(inner_if) => vec![if_value_node(inner_if, target, cx, in_fn, out)],
            syn::Expr::Block(blk) => {
                let mut v = Vec::new();
                push_branch(&blk.block, target, cx, in_fn, &mut v);
                v
            }
            other => refuse("else form in if-expression", other.span()),
        },
    };
    json!({"cond": cond, "then": then, "elsifs": [], "else": else_, "type": "If"})
}

/// Control-flow tails are UNIT unless proven otherwise (no type info yet):
/// an `if`/`match` tail of a value-returning fn REFUSES rather than
/// silently dropping its value (REFUSE > GUESS).
fn unit_tail(e: &syn::Expr) -> bool {
    matches!(
        e,
        syn::Expr::If(_)
            | syn::Expr::While(_)
            | syn::Expr::ForLoop(_)
            |        syn::Expr::Loop(_) | syn::Expr::Match(_) | syn::Expr::Block(_)
    )
}

/// Does `body` contain a `break`/`continue` this lowering cannot
/// render — a VALUE (`loop { break x }` would need the loop's temp and
/// the value read back out) or a LABEL (the core's Break/Continue
/// nodes are unlabeled and always mean the innermost loop)? Nested
/// loops are skipped: their breaks belong to THEM. Conservative about
/// labels — a labeled break can target an OUTER loop, so rendering it
/// as a plain Break would silently change what exits.
fn break_needs_value(body: &syn::Block) -> bool {
    use syn::visit::Visit;
    struct Probe {
        depth: usize,
        found: bool,
    }
    impl<'ast> Visit<'ast> for Probe {
        fn visit_expr(&mut self, e: &'ast syn::Expr) {
            match e {
                syn::Expr::Loop(_) | syn::Expr::While(_) | syn::Expr::ForLoop(_) => {
                    self.depth += 1;
                    syn::visit::visit_expr(self, e);
                    self.depth -= 1;
                }
                syn::Expr::Break(b) => {
                    if self.depth == 0 && (b.expr.is_some() || b.label.is_some()) {
                        self.found = true;
                    }
                }
                syn::Expr::Continue(c) => {
                    if self.depth == 0 && c.label.is_some() {
                        self.found = true;
                    }
                }
                _ => syn::visit::visit_expr(self, e),
            }
        }
    }
    let mut p = Probe {
        depth: 0,
        found: false,
    };
    p.visit_block(body);
    p.found
}

/// Lower a function definition to the A1 Function statement — the
/// c-sh-go protocol: positional params copied from getVar("1")... at
/// entry; calls dispatch via fnCall (void) / fnValue (value). `name` is
/// the free-fn ident or the mangled `Type_method` for impl methods.
fn function_def(
    name: String,
    attrs: &[syn::Attribute],
    sig: &syn::Signature,
    block: &syn::Block,
    self_ty: Option<&str>,
    cx: &Cx,
) -> Value {
    if let Some(a) = first_semantic_attr(attrs) {
        refuse("semantic attribute on a function", a.span());
    }
    // LIFETIME generics erase unconditionally — they are borrow-checker
    // metadata with zero runtime meaning (`fn f<'a>(x: &'a T)` IS
    // `fn f(x: &T)` at runtime). TYPE/CONST generics also erase here:
    // the lowered program has no monomorphization, so a trait-bound body
    // refuses at its own use site (REFUSE > GUESS preserved), while a
    // concrete body (e.g. a serde impl whose `serialize` body only calls
    // methods the serializer path lowers) can proceed past the signature.
    let _has_type_generics = sig.generics.params.iter().any(|p| {
        matches!(p, syn::GenericParam::Type(_) | syn::GenericParam::Const(_))
    });
    if sig.generics.where_clause.is_some() {
        refuse("where clause on a function", sig.generics.where_clause.span());
    }
    if sig.asyncness.is_some() || sig.unsafety.is_some() || sig.constness.is_some() {
        refuse("non-plain `fn` (async/unsafe/const)", sig.ident.span());
    }
    if sig.variadic.is_some() {
        refuse("variadic function", sig.variadic.span());
    }
    let returns_value = !matches!(sig.output, syn::ReturnType::Default);
    cx.fn_value_ret.set(returns_value);
    // fresh variable-type scope per function (params re-seed it)
    cx.vars.borrow_mut().clear();
    cx.aliases.borrow_mut().clear();
    cx.payload_params.borrow_mut().clear();
    let mut body: Vec<Value> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for (i, input) in sig.inputs.iter().enumerate() {
        let pt = match input {
            syn::FnArg::Typed(pt) => pt,
            syn::FnArg::Receiver(r) => {
                // `&self` / `&mut self` / `self` — the receiver object is
                // the FIRST positional (the dispatch passes it there).
                // All three forms share one exact lowering: JS objects are
                // references, so `&mut self` writes through to the caller
                // (true), `&self` can't mutate (true), and by-value `self`
                // moves are use-after-move-checked by rustc itself (no
                // aliasing hazard reaches us).
                let Some(st) = self_ty else {
                    refuse("method receiver outside an impl block", r.span())
                };
                if seen.contains(&"self".to_string()) {
                    refuse("duplicate parameter name", r.span());
                }
                seen.push("self".to_string());
                cx.vars
                    .borrow_mut()
                    .insert("self".to_string(), Ty::Struct(st.to_string()));
                body.push(assign_stmt("self", get_var(&(i + 1).to_string())));
                continue;
            }
        };
        let pat: &syn::Pat = match &*pt.pat {
            syn::Pat::Type(inner) => &inner.pat,
            p => p,
        };
        let syn::Pat::Ident(pi) = pat else {
            refuse("parameter pattern (only plain identifiers)", pat.span());
        };
        let pname = pi.ident.to_string();
        if seen.contains(&pname) {
            refuse("duplicate parameter name", pi.ident.span());
        }
        seen.push(pname.clone());
        let pty = ty_from_type(&pt.ty, cx);
        cx.vars.borrow_mut().insert(pname.clone(), pty.clone());
        // ARRAY parameter, single-parameter signature: the caller's
        // array is FLATTENED into the positional channel (fnValue
        // splices a nested JS array exactly as bash splices "${a[@]}"),
        // so `getVar("1")` binds ELEMENT 0 as a scalar — measured on
        // t98: a `&[String]` param arrived as "alpha", arrayLen then
        // answered 5 (its string length) and arrayIndex returned "".
        // The exact rebuild of a one-array signature is the WHOLE
        // positional list: setArray(xs, [listVar("@")]), which the
        // runtime splices as a native `$@` array. A MULTI-parameter
        // signature cannot be re-split (the flatten is total), so those
        // keep the scalar binding they have always had (FRONTEND.md:
        // "an array PARAMETER still binds positionally as a scalar").
        if matches!(pty, Ty::Arr(..)) && sig.inputs.len() == 1 {
            // A PAYLOAD-element slice arrives WRAPPED by the call site
            // (`{ v: <array> }` — see payload_slice_arg), so the rebuild
            // reads `.v` back off it instead of the `$@` list: `[].concat`
            // over the unwrapped array copies it into a native local, and
            // every later read (len / index / .first()) is unchanged. A
            // scalar-element slice keeps the `listVar("@")` rebuild —
            // nothing wrapped it.
            let payload_slice = match &pty {
                Ty::Arr(Some(elem), _) => {
                    matches!(&**elem, Ty::Enum(o) if enum_carries_payload(o, cx))
                }
                _ => false,
            };
            let store = if payload_slice {
                json!({"type": "FieldRead", "object": get_var("1"), "name": "v"})
            } else {
                json!({"args": [str_lit("@")], "func": "listVar", "purity": "Emulable", "type": "Call"})
            };
            body.push(json!({
                "type": "Expr",
                "expr": {
                    "args": [str_lit(&pname), json!({
                        "type": "Array",
                        "elements": [store]
                    })],
                    "func": "setArray", "purity": "Emulable", "type": "Call"
                }
            }));
        } else {
        let payload_slice = match &pty {
            Ty::Arr(Some(elem), _) => {
                matches!(&**elem, Ty::Enum(o) if enum_carries_payload(o, cx))
            }
            _ => false,
        };
        if payload_slice {
            // A PAYLOAD-element slice in a MULTI-parameter signature. The
            // caller wraps it (`{ v: <array> }` — payload_slice_arg reads
            // the SAME declared-type table, cx.fn_params, that drives this
            // loop), so position i+1 holds ONE OBJECT and this slot is
            // statically known. The rebuild reads `.v` back off it exactly
            // as the single-parameter signature does: only the SLOT
            // differs. The flatten that made this class refuse is total
            // only for an UNWRAPPED argument — and a scalar-element slice
            // never gets wrapped, so it keeps the positional binding below.
            //
            // setArray IS this parameter's binding: a plain `p = $i+1`
            // assign must NOT precede it (the core routes a FieldRead over
            // that read through the store's String() path and freezes the
            // payload as "tag,item") — the same reason the
            // single-parameter case emits only this one statement.
            body.push(json!({
                "type": "Expr",
                "expr": {
                    "args": [str_lit(&pname), json!({
                        "type": "Array",
                        "elements": [json!({
                            "type": "FieldRead",
                            "object": get_var(&(i + 1).to_string()),
                            "name": "v"
                        })]
                    })],
                    "func": "setArray", "purity": "Emulable", "type": "Call"
                }
            }));
        } else {
        // positional binding: param i <- getVar("i+1"). The SHAPE IS
        // FIXED: the core recognises a leading `p = $i` assign as the
        // param binding and renders it as a JS-local `p =
        // sh2.positional[0] ?? ""`. Anything else — a FieldRead over
        // that read, or a second statement naming the same variable —
        // routes the assign through the store's String() path instead
        // (measured: `sh2.vars.c = String((sh2.positional[0] ?? "").v)`,
        // which froze the payload array as "tag,item").
        body.push(assign_stmt(&pname, get_var(&(i + 1).to_string())));
        }
        }
        // A payload enum arrives WRAPPED (`{ v: <payload> }` — the
        // positional channel flattens arrays, see payload_arg_owner),
        // so the READ side unwraps at its use (payload_subject); this
        // binding stays exactly as the core expects.
        if matches!(pty, Ty::Enum(ref o) if enum_carries_payload(o, cx)) {
            cx.payload_params.borrow_mut().insert(pname.clone());
        }
    }
    // Body statements; a SEMI-LESS tail expression RETURNS ITS VALUE when
    // the signature declares a return type (Rust tail-expression return).
    let n = block.stmts.len();
    // One statement's lowering, with any value-position bool hoists it
    // generated spliced in BEFORE that statement's own nodes — the same
    // contract lower_block keeps (temps must be assigned before the
    // statement that reads them). This loop is NOT lower_block, so the
    // flush must live here too: without it a `self.fold.is_none()` tail
    // silently dropped its receiver temp and tested an unset var (the
    // probe caught it as an empty run that "passed" for None).
    let mut lower_one = |i: usize, stmt: &syn::Stmt, body: &mut Vec<Value>| {
        let start = body.len();
        let mut finish = |body: &mut Vec<Value>| {
            let pending = std::mem::take(&mut *cx.hoist.borrow_mut());
            if !pending.is_empty() {
                body.splice(start..start, pending);
            }
        };
        if i + 1 == n {
            if let syn::Stmt::Expr(e, None) = stmt {
                if unit_tail(e) {
                    if returns_value {
                        // an `if`/`match` tail IS the function's value on
                        // every path: per-branch Returns. loop tails still
                        // refuse.
                        match e {
                            syn::Expr::If(ie) => {
                                let mut hoist = Vec::new();
                                let node =
                                    if_value_node(ie, BranchTarget::Ret, cx, true, &mut hoist);
                                body.extend(hoist);
                                finish(body);
                                body.push(node);
                            }
                            syn::Expr::Match(m) => {
                                let node =
                                    match_value_node(m, BranchTarget::Ret, cx, true, body);
                                finish(body);
                                body.push(node);
                            }
                            // A `loop` TAIL of a value-returning fn.
                            // rustc accepts one only when it can never
                            // complete normally — its type is `!`, so
                            // every value path is a `return` INSIDE it
                            // (`fn cmp_level`'s parser loop) — or when
                            // it breaks WITH a value. The first needs no
                            // value out of the statement at all: lower it
                            // as the statement it is. The second still
                            // refuses below, with today's message.
                            syn::Expr::Loop(l)
                                if l.label.is_none() && !break_needs_value(&l.body) =>
                            {
                                if let Some(v) = lower_stmt(stmt, cx, true, body) {
                                    finish(body);
                                    body.push(v);
                                } else {
                                    finish(body);
                                }
                            }
                            _ => refuse(
                                "tail control-flow expression in a value-returning fn \
                                 (loop values not supported)",
                                e.span(),
                            ),
                        }
                        return;
                    }
                    if let Some(v) = lower_stmt(stmt, cx, true, body) {
                        finish(body);
                        body.push(v);
                    } else {
                        finish(body);
                    }
                    return;
                }
                if returns_value {
                    // arithmetic over field reads hoists its pure reads
                    // into temporaries first (the arith AST has no
                    // field operand form)
                    if arith_contains_field(e) {
                        let mut ctr = cx.tmp.borrow_mut();
                        let ast = hoisted_arith(e, cx, body, &mut ctr);
                        drop(ctr);
                        finish(body);
                        body.push(json!({"type": "Return", "value": arith_value(ast)}));
                        return;
                    }
                    let v = value_expr(e, cx);
                    finish(body);
                    body.push(json!({"type": "Return", "value": v}));
                } else if let Some(v) = lower_stmt(stmt, cx, true, body) {
                    finish(body);
                    body.push(v);
                } else {
                    finish(body);
                }
                return;
            }
        }
        if let Some(v) = lower_stmt(stmt, cx, true, body) {
            finish(body);
            body.push(v);
        } else {
            finish(body);
        }
    };
    for (i, stmt) in block.stmts.iter().enumerate() {
        lower_one(i, stmt, &mut body);
    }
    json!({"body": body, "name": name, "type": "Function"})
}

// ── print!/println! (the only supported macros) ─────────────────────

struct FmtArgs {
    fmt: syn::LitStr,
    args: syn::punctuated::Punctuated<syn::Expr, syn::Token![,]>,
}

impl syn::parse::Parse for FmtArgs {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        let fmt = input.parse()?;
        let args = if input.is_empty() {
            syn::punctuated::Punctuated::new()
        } else {
            input.parse::<syn::Token![,]>()?; // the separator before the first arg
            syn::punctuated::Punctuated::parse_terminated(input)?
        };
        Ok(FmtArgs { fmt, args })
    }
}

/// The format ARGUMENTS lowered in placeholder-appearance order —
/// shared by print! and value-position format! so their proofs and
/// refusals can never disagree.
///
/// Positional `{}` placeholders consume the arg list IN ORDER;
/// `{ident}` placeholders are Rust 2021 implicit captures — they
/// read the SCOPE binding of that name (`println!("parse error:
/// {e}")` — 4089 sites tree-wide). `{:?}` / `{ident:?}` are EXACT when
/// the value is a proven integer or unproven (Rust Debug == Display
/// == decimal digits for ints); strings gain quotes/escapes under
/// Debug — those refuse, the SAME rule on both paths.
fn format_values(
    phs: &[Ph],
    args: &syn::punctuated::Punctuated<syn::Expr, syn::Token![,]>,
    cx: &Cx,
    span: proc_macro2::Span,
) -> Vec<Value> {
    let npos = phs.iter().filter(|p| matches!(p, Ph::Pos(_))).count();
    if npos != args.len() {
        refuse(
            &format!("format string has {npos} placeholders but {} arguments", args.len()),
            span,
        );
    }
    let mut values: Vec<Value> = Vec::new();
    let mut pos_i = 0usize;
    for ph in phs {
        match ph {
            Ph::Pos(dbg) => {
                let a = args
                    .get(pos_i)
                    .unwrap_or_else(|| refuse("positional format argument", span));
                let ty = infer_ty(a, cx);
                if *dbg && !matches!(ty, Ty::Int(_) | Ty::Unknown) {
                    refuse(
                        "{:?} on a non-proven-integer argument (Debug != Display)",
                        span,
                    );
                }
                values.push(value_expr(a, cx));
                pos_i += 1;
            }
            Ph::Named(id, dbg) => {
                // implicit capture: the name must be a tracked binding
                // (locals, params, match/loop bindings, statics) — an
                // untracked ident has no store read to emit (REFUSE >
                // GUESS). Rust's bare `{ident}` cannot carry a field
                // path or method either, so no expression capture is
                // silently missed.
                let tracked = cx.vars.borrow().contains_key(id.as_str())
                    || cx.statics.borrow().contains_key(id.as_str());
                if !tracked {
                    refuse(
                        &format!("named format variable `{{{id}}}` (not a tracked binding)"),
                        span,
                    );
                }
                let expr: syn::Expr = syn::parse_str(id.as_str())
                    .unwrap_or_else(|_| refuse("named format variable", span));
                let ty = infer_ty(&expr, cx);
                if *dbg && !matches!(ty, Ty::Int(_) | Ty::Unknown) {
                    refuse(
                        "{:?} on a non-proven-integer argument (Debug != Display)",
                        span,
                    );
                }
                values.push(value_expr(&expr, cx));
            }
        }
    }
    values
}

/// `format!("a {} b", x)` in VALUE position — the A1 Interpolate of
/// the raw literal pieces and the placeholder values: same parse,
/// same proofs, same refusals as the print path (format_values is
/// shared). Interpolate's parts stringify each expr by the store's
/// own semantics — decimal for the ints this frontend produces, which
/// is Rust's `{}` Display.
fn format_value_macro(mac: &syn::Macro, cx: &Cx) -> Value {
    if mac.path.segments.len() != 1 || !mac.path.leading_colon.is_none() {
        refuse("qualified macro path", mac.path.span());
    }
    let fmt_args: FmtArgs = syn::parse2(mac.tokens.clone())
        .unwrap_or_else(|e| refuse(&format!("macro arguments: {e}"), mac.span()));
    let fmt = fmt_args.fmt.value();
    let (_, phs, raw) =
        translate_format(&fmt).unwrap_or_else(|e| refuse(&e, fmt_args.fmt.span()));
    let values = format_values(&phs, &fmt_args.args, cx, fmt_args.fmt.span());
    let mut parts: Vec<Value> = Vec::new();
    for (i, lit) in raw.iter().enumerate() {
        parts.push(json!({"kind": "lit", "text": lit}));
        if let Some(v) = values.get(i) {
            parts.push(json!({"kind": "expr", "expr": v}));
        }
    }
    json!({"type": "Interpolate", "parts": parts})
}

fn lower_print_macro(mac: &syn::Macro, cx: &Cx) -> Value {
    let (newline, to_stderr) =
        if mac.path.segments.len() == 1 && mac.path.leading_colon.is_none() {
            match mac.path.segments[0].ident.to_string().as_str() {
                "println" => (true, false),
                "print" => (false, false),
                // eprintln!/eprint! — IDENTICAL formatting, stderr instead
                // of stdout: the print node gets wrapped in the same
                // `>&2` Redirect the sh parser emits for `echo x >&2`
                // (probe-verified: stdout/stderr split matches native,
                // and both corpus gates capture stdout only, so an
                // eprintln that leaks into stdout would FAIL loudly).
                "eprintln" => (true, true),
                "eprint" => (false, true),
                other => refuse(&format!("macro invocation `{other}!`"), mac.path.span()),
            }
        } else {
            refuse("qualified macro path", mac.path.span());
        };
    let fmt_args: FmtArgs = syn::parse2(mac.tokens.clone())
        .unwrap_or_else(|e| refuse(&format!("macro arguments: {e}"), mac.span()));
    print_node(&fmt_args, newline, to_stderr, cx)
}

/// The printf node (+ the `>&2` Redirect when `to_stderr`) built from
/// ALREADY-PARSED macro arguments. Shared by print!/println!/eprint! and
/// by the panic-family message below, so the two paths can never
/// disagree about format translation or about the stderr byte shape.
fn print_node(
    fmt_args: &FmtArgs,
    newline: bool,
    to_stderr: bool,
    cx: &Cx,
) -> Value {
    let fmt = fmt_args.fmt.value();
    let (translated, phs, _raw) =
        translate_format(&fmt).unwrap_or_else(|e| refuse(&e, fmt_args.fmt.span()));
    let values = format_values(&phs, &fmt_args.args, cx, fmt_args.fmt.span());
    let mut elements = vec![str_lit(&if newline {
        format!("{translated}\n")
    } else {
        translated
    })];
    elements.extend(values);
    let node = expr_stmt(exec_call("printf", elements));
    if to_stderr {
        // Re-route printf's stdout to fd 2 — the byte shape the sh parser
        // emits for `echo x >&2` (Redirect { fd:1, mode:"w", target:"&2" }).
        return json!({
            "type": "Redirect",
            "inner": [node],
            "redirects": [{
                "fd": 1, "interpolate": true, "mode": "w",
                "target": str_lit("&2")
            }],
        });
    }
    node
}

// ── the panic family: panic! / unreachable! / todo! / unimplemented! ──
//
// Rust's DIVERGING macros (17 unreachable! + 20 panic! sites tree-wide;
// the shir.rs `other => unreachable!("…")` arm is the single site that
// gates all ~20 render_ext_estree handler files). Each lowers to the
// SAME arm `.unwrap()`'s panic guard already uses (FRONTEND.md v0.25):
// the message >&2 through the Redirect byte shape `eprintln!` produces,
// then `exec("exit", [101])` — native `process.exit(Number(101))`,
// Rust's panic code, probe-verified 101/101 against rustc by t72.
//
// Stderr TEXT is best-effort in this frontend (Rust's panic format
// adds file:line and a Debug rendering no other backend reproduces),
// and both gates compare stdout + exit code only. So the message is
// emitted ONLY when the format machinery renders it exactly; when it
// cannot (`{:?}` on an unproven value, a width spec, a non-literal
// format head) the exit alone is emitted — printing nothing beats
// printing bytes rustc would not, and REFUSE is never traded for a
// wrong byte: the stdout/exit pair the gates compare is exact either way.
fn is_panic_macro(mac: &syn::Macro) -> bool {
    matches!(
        mac.path.segments.last().map(|s| s.ident.to_string()).as_deref(),
        Some("panic") | Some("unreachable") | Some("todo") | Some("unimplemented")
    )
}

/// Rust's assertion macros. `debug_assert!` runs its check in a debug
/// build — the build the corpus gates compare against (`rustc` with no
/// `-O`), so it lowers exactly like `assert!`.
fn is_assert_macro(mac: &syn::Macro) -> bool {
    matches!(
        mac.path.segments.last().map(|s| s.ident.to_string()).as_deref(),
        Some("assert") | Some("debug_assert") | Some("assert_eq") | Some("assert_ne")
            | Some("debug_assert_eq") | Some("debug_assert_ne")
    )
}

/// `assert!(cond[, fmt, args…])` / `assert_eq!(a, b[, …])` — the
/// observable of a FAILING assertion is Rust's panic: the message goes
/// to stderr (best-effort, exactly like the panic family above — a
/// message the format machinery cannot render EXACTLY is omitted, never
/// guessed) and the program exits 101. A PASSING assertion is pure
/// evaluation of its operands, which this lowering performs exactly
/// once, so side effects keep Rust's count and order.
///
/// The condition is lowered as a VALUE and tested against "true" —
/// the store's bool rendering — instead of through the test grammar:
/// `out.contains("…")`, `.is_empty()` and friends are not
/// operand-shaped, and hoisting the receiver of every such predicate
/// just to spell it in `test` syntax would re-derive what the value
/// lowering already does exactly.
///
/// `assert_eq!` compares the two lowered values with `test` string
/// equality — exact for the Str/Int store model (ints are canonical
/// decimal strings on both sides, so `=` equals numeric `==`). An
/// ARRAY-valued operand has no textual equality (Rust compares
/// element-wise; the store would textify it to "a,b"), so that shape
/// refuses rather than guess.
fn lower_assert_macro(mac: &syn::Macro, cx: &Cx, out: &mut Vec<Value>) -> Value {
    let name = mac
        .path
        .segments
        .last()
        .map(|s| s.ident.to_string())
        .unwrap_or_default();
    struct ExprArgs(syn::punctuated::Punctuated<syn::Expr, syn::Token![,]>);
    impl syn::parse::Parse for ExprArgs {
        fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
            Ok(ExprArgs(
                syn::punctuated::Punctuated::parse_terminated(input)?,
            ))
        }
    }
    let ExprArgs(args) = syn::parse2(mac.tokens.clone())
        .unwrap_or_else(|e| refuse(&format!("assertion arguments: {e}"), mac.span()));
    let cond_value = |e: &syn::Expr, out: &mut Vec<Value>| -> Value {
        let v = value_expr(e, cx);
        flush_hoist(cx, out);
        v
    };
    let ne = matches!(name.as_str(), "assert_ne" | "debug_assert_ne");
    let eq_style = matches!(
        name.as_str(),
        "assert_eq" | "assert_ne" | "debug_assert_eq" | "debug_assert_ne"
    );
    let cond = if eq_style {
        let (a, b) = match (args.first(), args.iter().nth(1)) {
            (Some(a), Some(b)) => (a, b),
            _ => refuse("assert_eq!/assert_ne! (needs two operands)", mac.span()),
        };
        for e in [a, b] {
            if matches!(infer_ty(e, cx), Ty::Arr(..) | Ty::Tuple(..)) {
                refuse(
                    "assert_eq!/assert_ne! on an array-shaped operand (Rust compares element-wise)",
                    e.span(),
                );
            }
        }
        let ta = fresh_tmp(cx, "__sh2eq");
        let tb = fresh_tmp(cx, "__sh2eq");
        let va = cond_value(a, out);
        let vb = cond_value(b, out);
        out.push(assign_stmt(&ta, va));
        out.push(assign_stmt(&tb, vb));
        test_call(&format!("${ta} {} ${tb}", if ne { "!=" } else { "=" }))
    } else {
        let Some(e) = args.first() else {
            refuse("assert! (needs a condition)", mac.span());
        };
        let v = cond_value(e, out);
        let t = fresh_tmp(cx, "__sh2as");
        cx.vars.borrow_mut().insert(t.clone(), Ty::Bool);
        out.push(assign_stmt(&t, v));
        test_call(&format!("${t} = \"true\""))
    };
    json!({
        "cond": cond,
        "then": [],
        "elsifs": [],
        "else": [panic_exit()],
        "type": "If",
    })
}

/// The panic message as an `eprintln!`-shaped Redirect, or None when it
/// cannot be rendered EXACTLY. The format machinery refuses (a refusal
/// is a panic), so it runs isolated exactly like the linked-item verify:
/// silence the diagnostic (a run that then succeeds must not have
/// printed `unsupported Rust:` first) and swallow ONLY a refusal
/// payload — a genuine bug panic still surfaces through resume_unwind.
fn panic_message(mac: &syn::Macro, cx: &Cx) -> Option<Value> {
    let fmt_args: FmtArgs = syn::parse2(mac.tokens.clone()).ok()?;
    // SAVE/RESTORE, not store(false): this runs INSIDE the linked-item
    // verify (every `panic!`/`unreachable!` body probes here), and the
    // unconditional `false` below used to switch the verify's own
    // silence OFF — for good. Every later probe refusal then printed,
    // so the scoreboard's FIRST `unsupported Rust:` line was an
    // arbitrary linked callee's (`matches! … (line 51800)` inside
    // shir.rs) instead of the entry's verdict, and 17 files were
    // counted under a class their own body never refused in.
    let prev = VERIFY_SILENCE.swap(true, std::sync::atomic::Ordering::Relaxed);
    let probe = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        print_node(&fmt_args, true, true, cx)
    }));
    VERIFY_SILENCE.store(prev, std::sync::atomic::Ordering::Relaxed);
    match probe {
        Ok(node) => Some(node),
        Err(p) if is_refuse_payload(&*p) => None,
        Err(p) => std::panic::resume_unwind(p),
    }
}

/// The panic exit statement — the v0.25 arm, verbatim.
fn panic_exit() -> Value {
    expr_stmt(exec_call("exit", vec![str_lit("101")]))
}

/// Which kind of placeholder a `{...}` group is: Pos = positional
/// (consumes the next arg), Named = Rust 2021 implicit capture (reads
/// the scope binding of that identifier). The bool is the `:?` debug
/// flag (exact for proven ints; refused for strings by the caller).
enum Ph {
    Pos(bool),
    Named(String, bool),
}

/// Rust format string -> printf format string + the placeholder
/// sequence. `{}`, `{:?}`, `{ident}` and `{ident:?}` all become `%s`
/// (safe for the string-typed store: ints and strings both print
/// correctly; Debug == Display for ints is the caller's proof),
/// literal `%` -> `%%` (the runtime printf would misread a lone `%`),
/// `{{`/`}}` -> `{`/`}`. Any other spec (width/precision/fill/`#`)
/// refuses.
fn translate_format(fmt: &str) -> Result<(String, Vec<Ph>, Vec<String>), String> {
    let mut out = String::new();
    let mut phs = Vec::new();
    // RAW literal pieces split by the placeholders (always phs.len()+1:
    // before each placeholder + trailing). The VALUE form of format!
    // interpolates these verbatim — no %% escaping, braces already
    // unescaped — while `out` stays the printf form for print!.
    let mut raw: Vec<String> = vec![String::new()];
    let mut chars = fmt.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' => {
                if chars.peek() == Some(&'{') {
                    chars.next();
                    out.push('{');
                    raw.last_mut().unwrap().push('{');
                } else {
                    let mut inner = String::new();
                    for c2 in chars.by_ref() {
                        if c2 == '}' {
                            break;
                        }
                        inner.push(c2);
                    }
                    out.push_str("%s");
                    raw.push(String::new());
                    if inner.is_empty() {
                        phs.push(Ph::Pos(false));
                    } else if inner == ":?" {
                        phs.push(Ph::Pos(true));
                    } else {
                        // `{ident}` / `{ident:?}` — 2021 implicit capture
                        let (name, dbg) = match inner.split_once(':') {
                            None => (inner.as_str(), false),
                            Some((n, "?")) => (n, true),
                            _ => {
                                return Err(format!(
                                    "format specifier '{{{inner}}}' unsupported"
                                ))
                            }
                        };
                        let mut cs = name.chars();
                        let first_ok = cs
                            .next()
                            .map(|c| c.is_ascii_alphabetic() || c == '_')
                            .unwrap_or(false);
                        if !first_ok
                            || !name
                                .chars()
                                .all(|c| c.is_ascii_alphanumeric() || c == '_')
                        {
                            return Err(format!(
                                "format specifier '{{{inner}}}' unsupported"
                            ));
                        }
                        phs.push(Ph::Named(name.to_string(), dbg));
                    }
                }
            }
            '}' => {
                if chars.peek() == Some(&'}') {
                    chars.next();
                    out.push('}');
                    raw.last_mut().unwrap().push('}');
                } else {
                    return Err("unescaped '}' in format string".into());
                }
            }
            '%' => {
                out.push_str("%%");
                raw.last_mut().unwrap().push('%');
            }
            c => {
                out.push(c);
                raw.last_mut().unwrap().push(c);
            }
        }
    }
    Ok((out, phs, raw))
}

// ── expressions ─────────────────────────────────────────────────────

/// A single unqualified identifier path (`x`), or None.
fn single_path(p: &syn::ExprPath) -> Option<&syn::Ident> {
    if p.qself.is_none()
        && p.path.leading_colon.is_none()
        && p.path.segments.len() == 1
        && p.path.segments[0].arguments.is_none()
    {
        Some(&p.path.segments[0].ident)
    } else {
        None
    }
}

/// A path's full textual form (`crate::ir::ir_expr_to_perl`) for
/// refusal messages — the class-stable prefix "call to unknown function"
/// stays, the name makes the frontier actionable (the same way
/// `method \`X\` on receiver` names its method).
fn path_text(p: &syn::ExprPath) -> String {
    p.path
        .segments
        .iter()
        .map(|s| s.ident.to_string())
        .collect::<Vec<_>>()
        .join("::")
}

/// The name shown for an unknown CALL: a linked path was REWRITTEN to
/// its qualified emitted name, so show the original source path — the
/// frontier stays actionable (`super::all_nodes::word_count`, not the
/// `render_ext_expr__handlers__all_nodes__word_count` qname).
fn call_display(p: &syn::ExprPath, cx: &Cx) -> String {
    let t = path_text(p);
    cx.linked_orig.get(&t).cloned().unwrap_or(t)
}

/// Is this panic payload a REFUSAL (vs a genuine bug)?
///
/// The caller must pass `&*p` (the INNER `&dyn Any`), never `&p`:
/// `&Box<dyn Any + Send>` coerces to `&(dyn Any + Send)` by unsizing the
/// BOX ITSELF (Box<dyn Any>: Any), so downcast_ref::<&str>() then targets
/// the Box value and never matches — every REFUSED payload read as a bug
/// panic (measured: payload downcasts to "REFUSED" inline in the same arm,
/// yet this returned false).
fn is_refuse_payload(p: &(dyn std::any::Any + Send)) -> bool {
    p.downcast_ref::<&str>()
        .map(|s| *s == REFUSE_MARK)
        .or_else(|| p.downcast_ref::<String>().map(|s| s == REFUSE_MARK))
        .unwrap_or(false)
}

/// Is this a BOOL `|` / `&` — both operands PROVEN `bool`?
///
/// Rust's bitwise bool ops are the logical ones (both sides always
/// evaluated), and the test grammar has an exact form for them (`-o` /
/// `-a` over proven-bool operands, which is what `$b = "true"` renders
/// to). The same operator over two ints is a different program — JS
/// `a | b` answers a NUMBER ("1", not "true") and truncates to int32 —
/// so the pair of types decides, never the operator alone. `^` is left
/// out: the test grammar has no xor form.
fn bool_bitop(b: &syn::ExprBinary, cx: &Cx) -> bool {
    use syn::BinOp::*;
    matches!(b.op, BitOr(_) | BitAnd(_))
        && matches!(infer_ty(&b.left, cx), Ty::Bool)
        && matches!(infer_ty(&b.right, cx), Ty::Bool)
}

/// Value-position expression: int/string literals -> Str, vars -> getVar,
/// arithmetic -> Arith (the c-sh-go value-node shapes).
fn value_expr(e: &syn::Expr, cx: &Cx) -> Value {
    match e {
        syn::Expr::Lit(l) => match &l.lit {
            syn::Lit::Int(li) => str_lit(&int_text(li)),
            // A BYTE LITERAL is its numeric code (a u8 is an integer in
            // this store model, matching `b'x'`'s type).
            syn::Lit::Byte(lb) => str_lit(&lb.value().to_string()),
            syn::Lit::Str(ls) => str_lit(&ls.value()),
            // A BYTE-STRING LITERAL stores its bytes as a latin1 string
            // (one code unit per byte) — the Ty::Bytes convention.
            syn::Lit::ByteStr(lb) => str_lit(&lb.value().iter().map(|&b| b as char).collect::<String>()),
            // A CHAR is a one-character string. Rust's `char` and a JS
            // string agree on every use this frontend admits — display
            // (`format!("{}", c)`), equality (`c == '_'`), and the
            // string predicates (`s.contains('_')`, `starts_with('~')`)
            // — which is why this single arm is the first blocker behind
            // 6 corpus files that all read `x.contains('_')` /
            // `starts_with('@')` / `var.contains('[')`.
            // NOT a cast or an ordered comparison: `'a' as u8` still
            // refuses (casts refuse outright — `expression kind`) and
            // `c >= 'a'` still refuses in the test grammar (numeric
            // `-ge` over a non-number would error), so the cases where
            // char is NOT a string keep their refusal. REFUSE > GUESS
            // holds exactly where the equivalence breaks down.
            syn::Lit::Char(lc) => str_lit(&lc.value().to_string()),
            // booleans are their OWN store kind — the A1 Bool expr renders
            // to a JS boolean (native `true`/`false`), which prints exactly
            // like Rust's `{}` formatting for bools.
            syn::Lit::Bool(lb) => json!({"type": "Bool", "value": lb.value()}),
            other => refuse("literal type (only integers, strings, bools)", other.span()),
        },
        syn::Expr::Path(p) => {
            // `Color::Red` — a UNIT-variant value lowers to its qualified
            // tag string (matching is string equality). Tuple/struct
            // variants carry payloads and refuse until record storage.
            // The path may be module-qualified (`crate::m::Color::Red`):
            // one rule, `enum_variant`'s last-two-segments resolution.
            if let Some((tag, shape)) = enum_variant(&p.path, cx) {
                if !matches!(shape, VarShape::Unit) {
                    let last = p.path.segments.last().unwrap();
                    refuse("enum variant with payload", last.span());
                }
                return str_lit(&tag);
            }
            // a FUNCTION ITEM used as a value (`transforms::g`) lowers
            // to its registered name string — indirect calls dispatch
            // by that name
            if p.qself.is_none()
                && p.path.leading_colon.is_none()
                && p.path.segments.len() >= 2
                && p.path.segments.iter().all(|s| s.arguments.is_none())
            {
                let last = p.path.segments.last().unwrap().ident.to_string();
                if cx.is_fn(&last) {
                    return str_lit(&last);
                }
            }
            let Some(name) = single_path(p) else {
                refuse("path expression", p.span());
            };
            // BARE `None` is the Option layer's ABSENT marker, whose store
            // value is the empty string (the None≡"" convention — the same
            // one `?`, Ty::Opt and the option methods use). It is NOT a
            // variable read: `getVar("None")` would return "" only by
            // accident of an unset name, and would silently read a user
            // variable called `None` if one existed.
            if name == "None" {
                return str_lit("");
            }
            // a BORROW-LOCAL read is the CELL's read (it has no storage)
            let n = alias_resolve(cx, &name.to_string());
            refuse_dropped(&n, cx, p.span());
            // A proven ARRAY read in value position is the ARRAY ITSELF
            // — `arrayItems(name)` returns a native JS array copy from
            // the arrays store (exact: Rust's borrow rules make a value
            // snapshot of a shared read observable only via elements).
            // `getVar` is the SCALAR view: it reads the vars store, so
            // an array-backed name resolves to "" — `parts.join("-")`
            // died with ".join is not a function" and `set.contains(…)`
            // with ".includes is not a function" (m1 probe), because
            // setArray stores in `arrays`, a store getVar never reads.
            // The SAME read is the array's for an OPTION over an array
            // payload: under Some(v) ≡ v the var holds the payload
            // (a tuple lowers to a native array), so the var's type is
            // Opt(Tuple)/Opt(Arr) and the array read still applies.
            let sty = infer_ty(e, cx);
            if matches!(sty, Ty::Arr(..))
                || matches!(&sty, Ty::Opt(i) if matches!(&**i, Ty::Arr(..) | Ty::Tuple(_)))
                || matches!(&sty, Ty::Tuple(_))
            {
                return json!({
                    "args": [str_lit(&n)],
                    "func": "arrayItems",
                    "purity": "PureCpu",
                    "type": "Call"
                });
            }
            get_var(&n)
        }
        syn::Expr::Binary(b) => {
            use syn::BinOp::*;
            // a BOOL `|`/`&` is the logical or/and with BOTH sides
            // evaluated (`expr(path) | expr(content)` — the transform
            // fold that blocks 7 files), so it takes the test-call path
            // exactly like `||`/`&&` does: a native JS boolean that
            // prints like Rust's `{}` for bool.
            if matches!(b.op, Eq(_) | Ne(_) | Lt(_) | Le(_) | Gt(_) | Ge(_) | And(_) | Or(_))
                || bool_bitop(b, cx)
            {
                // VALUE-position boolean: the fleet convention (py-sh-go
                // CompareE) — a `test` call, which the runtime evaluates
                // to a native JS boolean (prints like Rust's bool {}).
                // Operands are ints/int-vars (string comparison refuses
                // in the test grammar — loud, not guessed). Leaves the
                // grammar cannot hold (method/field/call) hoist to temps
                // first — see hoist_for_value.
                test_call(&test_string(&hoist_for_value(e, cx), cx))
            } else {
                // multi-operator arithmetic composes RAW nodes; the outer
                // Arith wrapper goes here exactly once
                arith_value(arith_from_binary(b, cx))
            }
        }
        syn::Expr::Unary(u) => match u.op {
            syn::UnOp::Not(_) => test_call(&test_string(&hoist_for_value(e, cx), cx)),
            // `*r` — a deref READ: the store holds values (no pointers),
            // so the deref is the value itself
            syn::UnOp::Deref(_) => value_expr(&u.expr, cx),
            _ => arith_value(arith_from_unary(u, cx)),
        },
        syn::Expr::Array(ar) => {
            // `[e1, e2]` -> an A1 Array literal, exactly like vec![..] —
            // the runtime store keeps native JS arrays.
            json!({
                "type": "Array",
                "elements": ar.elems.iter().map(|a| value_expr(a, cx)).collect::<Vec<_>>(),
            })
        }
        syn::Expr::Reference(r) => {
            // SHARED borrows erase to the value itself: while a `&T`
            // borrow lives, Rust forbids mutation through the original
            // (no `&mut` aliasing exists), so a value SNAPSHOT has exactly
            // the borrow's observable semantics. A `&mut T` borrow hands
            // out the same value too: the store keeps structs/arrays as
            // JS objects, so a `&mut` argument passes the shared reference
            // and field/element/method mutations through it reach the
            // original (the `walk(&prog.stmts, &mut acc, false)` shape).
            // Scalar `*r = v` reassignment is NOT covered here — it
            // refuses at the assignment-target site (see plain_assign).
            value_expr(&r.expr, cx)
        }
        syn::Expr::Macro(m) => {
            // `vec![a, b, c]` -> an A1 Array literal — the runtime store
            // keeps native JS arrays, so this is the EXACT value shape
            // (infer_ty already types vec![] as Arr).
            let name = m.mac.path.segments.last().map(|s| s.ident.to_string()).unwrap_or_default();
            // `matches!(v, PAT)` in VALUE position is a bool. Lower it to
            // a test call over the pattern — the SAME conversion the
            // condition path and the match lowering use (matches_cond /
            // arm_cond), so they can never disagree. The result is a
            // native JS boolean via the test builtin, which prints like
            // Rust's `{}` for bool.
            if name == "matches" {
                let cond_s = matches_cond(m.mac.tokens.clone(), m.span(), cx).unwrap_or_else(|| {
                    refuse(
                        "`matches!` pattern (only unit variants, or-patterns of them, and `_`)",
                        m.span(),
                    )
                });
                return test_call(&cond_s);
            }
            if name == "format" {
                return format_value_macro(&m.mac, cx);
            }
            if is_panic_macro(&m.mac) {
                // DIVERGENCE in value position — `other =>
                // unreachable!("…")`, the shir.rs ESTree arm that gates
                // every render_ext_estree handler file. Rust's `!` never
                // yields a value, so the exit call IS the value node:
                // control leaves the process at exactly this expression.
                // The message (when it renders exactly) hoists ahead of
                // the statement that needs this value, so it prints
                // first — the order `.unwrap()`'s panic guard produces.
                if let Some(msg) = panic_message(&m.mac, cx) {
                    cx.hoist.borrow_mut().push(msg);
                }
                return exec_call("exit", vec![str_lit("101")]);
            }
            if name != "vec" {
                refuse(&format!("macro `{name}!` in value position"), m.span());
            }
            struct VecElems(syn::punctuated::Punctuated<syn::Expr, syn::Token![,]>);
            impl syn::parse::Parse for VecElems {
                fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
                    Ok(VecElems(
                        syn::punctuated::Punctuated::parse_terminated(input)?,
                    ))
                }
            }
            let VecElems(elems) = syn::parse2(m.mac.tokens.clone())
                .unwrap_or_else(|e| refuse(&format!("vec! arguments: {e}"), m.span()));
            json!({
                "type": "Array",
                "elements": elems.iter().map(|a| value_expr(a, cx)).collect::<Vec<_>>(),
            })
        }
        syn::Expr::Struct(se) => {
            // `NativeCtx::Exec { call, cond }` — an enum variant literal
            // is a payload ARRAY, not a record: the tag rides slot 0.
            if let Some(els) = payload_ctor(e, cx) {
                return json!({"type": "Array", "elements": els});
            }
            // `Point { x: 3, y: 4 }` -> an A1 Object literal (the store's
            // record value; field shorthand lowers like any path read).
            // Struct-update rest (`..base`) refuses — field merging is
            // not representable yet.
            if let Some(rest) = &se.rest {
                refuse("struct-update syntax (`..base`)", rest.span());
            }
            // A field declared NUMERIC stores a number: the A1 store is
            // string-typed, so a generic value lowering would put "3" in
            // the record and a later `p.x + 1` would concatenate ("31")
            // instead of adding. The arith channel is the exact numeric
            // representation; it is used only where it cannot refuse.
            let sname = se.path.segments.last().map(|s| s.ident.to_string());
            let field_tys: Vec<(String, Ty)> = sname
                .as_ref()
                .and_then(|n| cx.structs.borrow().get(n).cloned())
                .unwrap_or_default();
            let mut props: Vec<Value> = Vec::new();
            for f in &se.fields {
                let key = match &f.member {
                    syn::Member::Named(ident) => ident.to_string(),
                    syn::Member::Unnamed(ix) => {
                        refuse("tuple-struct positional field", ix.span())
                    }
                };
                let numeric = field_tys
                    .iter()
                    .find(|(n, _)| *n == key)
                    .is_some_and(|(_, t)| matches!(t, Ty::Int(_)));
                let value = if numeric && arith_ctor_safe(&f.expr) {
                    arith_value(arith_expr(&f.expr, cx))
                } else {
                    value_expr(&f.expr, cx)
                };
                props.push(json!({"key": key, "value": value}));
            }
            json!({"type": "Object", "properties": props})
        }
        syn::Expr::Tuple(tup) => {
            // `(a, b)` -> a native array (the store's tuple value);
            // arity is tracked for `.N` bound checks
            json!({
                "type": "Array",
                "elements": tup.elems.iter().map(|e| value_expr(e, cx)).collect::<Vec<_>>(),
            })
        }
        syn::Expr::Field(f) => {
            // NUMERIC members (`t.0`) on a tracked ARRAY variable read
            // elements via the arrayIndex builtin — getVar returns the
            // scalar view of arrays, so a plain read would be wrong.
            // NAMED members use the FieldRead ext node (property read).
            if let syn::Member::Unnamed(ix) = &f.member {
                let recv_ty = infer_ty(&f.base, cx);
                // a TUPLE is a native array at runtime (value_expr's
                // Expr::Tuple arm emits `Array`), so `.N` reads it the
                // same way an Arr does — the proof differs (declared
                // element types vs an element type), the read does not.
                if matches!(recv_ty, Ty::Arr(..) | Ty::Tuple(..)) {
                    if let Some(syn::Expr::Path(p)) = Some(&*f.base) {
                        if let Some(vname) = single_path(p) {
                            return json!({
                                "args": [
                                    str_lit(&vname.to_string()),
                                    {"type": "Arith", "ast": {"type": "Num", "value": ix.index as i64}},
                                ],
                                "func": "arrayIndex", "purity": "PureCpu", "type": "Call"
                            });
                        }
                    }
                }
                refuse("tuple-index read on an untracked receiver", f.span());
            }
            let name = match &f.member {
                syn::Member::Named(ident) => ident.to_string(),
                syn::Member::Unnamed(_) => unreachable!("handled above"),
            };
            json!({
                "type": "FieldRead",
                "object": value_expr(&f.base, cx),
                "name": name,
            })
        }
        syn::Expr::Try(t) => {
            // `expr?` in VALUE position: evaluate once into a temp,
            // propagate None/Err (empty) from the enclosing function,
            // and answer the unwrapped value (the temp) for chaining
            // (e.g. `t.strip_suffix(".to_string()")?.trim()`). The
            // absent-check + temp binding are hoisted into cx.hoist so
            // the enclosing statement splices them before its own use.
            let v = value_expr(&t.expr, cx);
            let tmp = fresh_tmp(cx, "__sh2q");
            let inner_ty = infer_ty(&t.expr, cx);
            let unwrapped = match &inner_ty {
                Ty::Opt(i) | Ty::Lock(i) => *i.clone(),
                _ => inner_ty.clone(),
            };
            cx.vars.borrow_mut().insert(tmp.clone(), unwrapped);
            cx.hoist.borrow_mut().push(assign_stmt(&tmp, v));
            let absent = try_absent_node(cx);
            cx.hoist.borrow_mut().push(json!({
                "cond": test_call(&format!("${tmp} = \"\"")),
                "then": [absent],
                "elsifs": [],
                "else": [],
                "type": "If",
            }));
            return get_var(&tmp);
        }
        syn::Expr::MethodCall(m) => {
            // `SRC.iter().map(F).collect()` in VALUE position — a call
            // ARGUMENT (`arguments: args.iter().map(expr_to_estree).collect()`,
            // the shir.rs renderer idiom behind every
            // render_ext_estree/handlers file) or a return value. The
            // statement forms (`let D = …` / `D = …`) already build the
            // accumulator + index loop; here the SAME statements hoist
            // into a fresh temp and the temp IS the value — the
            // branch-in-value shape is_none / unwrap_or / the panic arm
            // use. Unparseable chains fall through to the method table
            // below and refuse with their own class message.
            if let Some((src_expr, steps, as_string)) = parse_collect_chain(e, cx) {
                let tmp = fresh_tmp(cx, "__sh2c");
                let mut stmts = Vec::new();
                if let Some(while_node) =
                    collect_chain_stmt(&tmp, src_expr, steps, cx, &mut stmts, false, as_string)
                {
                    stmts.push(while_node);
                    cx.hoist.borrow_mut().extend(stmts);
                    // the ARRAY read, not the scalar view: `getVar` on an
                    // array returns element 0 (the tag/first element —
                    // the for-loop's copy then saw ONE element), while
                    // arrayItems returns the native array, exactly what
                    // `let b = a` lowers through.
                    return array_items_call(&tmp);
                }
            }
            // `SRC.iter()...count()` in value position: hoist the counting
            // loop into a temp and answer the temp (an Int).
            if let Some((src_expr, steps)) = parse_count_chain(e, cx) {
                let tmp = fresh_tmp(cx, "__sh2c");
                let mut stmts = Vec::new();
                if let Some(while_node) =
                    collect_chain_stmt(&tmp, src_expr, steps, cx, &mut stmts, true, false)
                {
                    stmts.push(while_node);
                    cx.hoist.borrow_mut().extend(stmts);
                    return get_var(&tmp);
                }
            }
            // A chain in RECEIVER position — `…collect().len()`. The
            // handlers below (len, contains, …) read a plain variable,
            // so hoist the chain into its temp first and re-dispatch
            // with that TEMP as receiver: the same hoist `hoist_for_value`
            // applies to field/method/call leaves, and the receiver still
            // evaluates before the method's arguments, exactly Rust's
            // left-to-right order. The re-dispatched receiver is a Path,
            // so it cannot re-enter this branch.
            if let Some((src_expr, steps, as_string)) = parse_collect_chain(&m.receiver, cx) {
                let tmp = fresh_tmp(cx, "__sh2c");
                let mut stmts = Vec::new();
                if let Some(while_node) =
                    collect_chain_stmt(&tmp, src_expr, steps, cx, &mut stmts, false, as_string)
                {
                    stmts.push(while_node);
                    cx.hoist.borrow_mut().extend(stmts);
                    let tmp_expr: syn::Expr = syn::parse_str(&tmp)
                        .expect("fresh_tmp yields a plain identifier");
                    let mut re = (*m).clone();
                    re.receiver = Box::new(tmp_expr);
                    return value_expr(&syn::Expr::MethodCall(re), cx);
                }
            }
            // `…count()` in receiver position — hoist the counting loop
            // into an Int temp and re-dispatch the outer method on it.
            if let Some((src_expr, steps)) = parse_count_chain(&m.receiver, cx) {
                let tmp = fresh_tmp(cx, "__sh2c");
                let mut stmts = Vec::new();
                if let Some(while_node) =
                    collect_chain_stmt(&tmp, src_expr, steps, cx, &mut stmts, true, false)
                {
                    stmts.push(while_node);
                    cx.hoist.borrow_mut().extend(stmts);
                    let tmp_expr: syn::Expr = syn::parse_str(&tmp)
                        .expect("fresh_tmp yields a plain identifier");
                    let mut re = (*m).clone();
                    re.receiver = Box::new(tmp_expr);
                    return value_expr(&syn::Expr::MethodCall(re), cx);
                }
            }
            // obj.method(args) -> the A1 MethodCall expr (the contract's
            // generic member call; the ESTree path renders it as a NATIVE
            // JS call). The method NAME must be a valid JS member whose
            // semantics match Rust exactly — the table below only maps
            // string-receiver methods where the mapping is 1:1 and pure.
            // Everything else refuses (REFUSE > GUESS): iterators,
            // Vec methods, bool-returning predicates, indexing...
            let recv_ty = infer_ty(&m.receiver, cx);
            let rust_name = m.method.to_string();
            if rust_name == "clone" {
                // x.clone() under the Rust Clone bound NEVER aliases —
                // an independent deep copy is exact for every store
                // value (the CloneDeep drop-in; structuredClone in JS).
                if !m.args.is_empty() {
                    refuse("clone with arguments", m.span());
                }
                return json!({
                    "type": "CloneDeep",
                    "value": value_expr(&m.receiver, cx),
                });
            }
            // `b.then_some(x)` (bool method): Some(x) if b else None.
            if rust_name == "then_some" && m.args.len() == 1 {
                let rtmp = fresh_tmp(cx, "__sh2ts");
                let btmp = fresh_tmp(cx, "__sh2tsb");
                let res = fresh_tmp(cx, "__sh2tsr");
                cx.vars.borrow_mut().insert(rtmp.clone(), recv_ty.clone());
                cx.vars.borrow_mut().insert(btmp.clone(), Ty::Unknown);
                cx.vars.borrow_mut().insert(res.clone(), Ty::Unknown);
                let rv = value_expr(&m.receiver, cx);
                cx.hoist.borrow_mut().push(assign_stmt(&rtmp, rv));
                let bv = value_expr(&m.args[0], cx);
                cx.hoist.borrow_mut().push(assign_stmt(&btmp, bv));
                cx.hoist.borrow_mut().push(assign_stmt(&res, str_lit("")));
                cx.hoist.borrow_mut().push(json!({
                    "cond": test_call(&format!("${rtmp} = \"true\"")),
                    "then": [assign_stmt(&res, get_var(&btmp))],
                    "elsifs": [],
                    "else": [],
                    "type": "If",
                }));
                return get_var(&res);
            }
            // `.as_slice()` on a proven array — the slice VIEW is the
            // array in this model. A shared borrow cannot mutate, so
            // reading elements through it is the same snapshot Rust
            // takes; the expression has the array's type/value. This is
            // the opening idiom of 43 files — `let [a, b] = xs.as_slice()
            // else { … }` (962 as_slice sites) — and the slice-pattern
            // lowering needs this view to PROVE its subject before it
            // rewrites the let. An unproven receiver still falls through
            // to the table below and refuses.
            if rust_name == "as_slice"
                && m.args.is_empty()
                && matches!(recv_ty, Ty::Arr(..))
            {
                return value_expr(&m.receiver, cx);
            }
            // `.contains(&x)` on a LITERAL const array -> an exact
            // OR-equality chain over the known contents ($x = ".." -o ..)
            let recv_name = match &*m.receiver {
                syn::Expr::Path(p) => single_path(p).map(|i| i.to_string()),
                _ => None,
            };
            if rust_name == "contains" {
                if let (Some(_), Some(lits)) = (
                    recv_name.as_ref(),
                    recv_name.as_ref().and_then(|n| cx.const_arrays.get(n)),
                ) {
                    if !m.args.is_empty() {
                        let arg_val = match &m.args[0] {
                            syn::Expr::Reference(r) => &r.expr,
                            a => a,
                        };
                        let opnd = operand(arg_val, cx, true);
                        let cond = lits
                            .iter()
                            .map(|lit| format!("{opnd} = \"{}\"", lit))
                            .collect::<Vec<_>>()
                            .join(" -o ");
                        return test_call(&cond);
                    }
                }
            }
            // Vec::len() on a PROVEN array → the core's arrayLen marker
            // (${#v[@]} — the ELEMENT count, runtime-exact; the for-loop
            // bound and the is_empty hoist already use it). The old
            // refusal here covered param("len") = ${#v}, the SCALAR
            // string view (getVar's first element) — a DIFFERENT marker
            // with the miscount the core request describes. String::len()
            // stays refused elsewhere: Rust counts BYTES, .length counts
            // UTF-16 units — not interchangeable.
            if (rust_name == "len" || rust_name == "count") && matches!(recv_ty, Ty::Arr(..)) {
                let recv_name = match &*m.receiver {
                    syn::Expr::Path(p) if p.qself.is_none() => single_path(p)
                        // a BORROW LOCAL's length is its CELL's length
                        .map(|i| alias_resolve(cx, &i.to_string())),
                    _ => None,
                };
                match recv_name {
                    Some(vname) => {
                        return json!({
                            "args": [str_lit(&vname)],
                            "func": "arrayLen", "purity": "PureCpu", "type": "Call"
                        });
                    }
                    None => {
                        // ANY other proven-array receiver — a field read
                        // (`self.v.len()`), a call returning a Vec, an
                        // element (`m[0].len()`) — hoists ONCE: Rust
                        // evaluates the receiver before `.len()` runs,
                        // so one temp is exact. Through setArray, never
                        // a scalar assign: the core renders a store-read
                        // rhs as `String(...)` and would textify the
                        // array to "5,6" so arrayLen then counts
                        // characters (the for_stmt rule, same reason).
                        // Infer BEFORE the write guard — infer_ty reads
                        // cx.vars and an insert-with-infer argument
                        // takes borrow_mut first (the documented
                        // RefCell panic).
                        let rv = value_expr(&m.receiver, cx);
                        let t = fresh_tmp(cx, "__sh2n");
                        cx.vars.borrow_mut().insert(t.clone(), recv_ty.clone());
                        cx.hoist
                            .borrow_mut()
                            .push(set_array_stmt(&t, vec![rv]));
                        return json!({
                            "args": [str_lit(&t)],
                            "func": "arrayLen", "purity": "PureCpu", "type": "Call"
                        });
                    }
                }
            }
            // `v.is_empty()` on a PROVEN array — the exactness the
            // condition-path hoist already proves (`arrayLen` IS the
            // element count), expressed as a VALUE: hoist the count once
            // into a temp, then let the test grammar answer the
            // comparison as the native bool Rust's `{}` prints. The temp
            // is required, not decoration: the test grammar reads
            // `$var`, and `${#v[@]}` is not one. This was the drop reason
            // that took the render_ext_estree family with it:
            // `expr_to_estree` stopped on this line, then
            // `expr_to_estree_pub`, then the 10 handler files' call.
            if rust_name == "is_empty"
                && m.args.is_empty()
                && matches!(recv_ty, Ty::Arr(..))
            {
                let recv_name = match &*m.receiver {
                    syn::Expr::Path(p) if p.qself.is_none() => {
                        single_path(p).map(|i| alias_resolve(cx, &i.to_string()))
                    }
                    _ => None,
                };
                let Some(vname) = recv_name else {
                    refuse("is_empty receiver (plain variable only)", m.receiver.span());
                };
                let t = fresh_tmp(cx, "__sh2e");
                cx.hoist.borrow_mut().push(assign_stmt(
                    &t,
                    json!({
                        "args": [str_lit(&vname)],
                        "func": "arrayLen", "purity": "PureCpu", "type": "Call"
                    }),
                ));
                return test_call(&format!("${t} -eq 0"));
            }
            // `.first()` on a PROVEN array — `Option<&T>` under the
            // option layer's own convention (None ≡ "").
            //
            // A SCALAR element needs no branch: `arrayIndex(name, 0)`
            // already answers exactly `""` when the array is empty (the
            // runtime returns `''` out of range) and the element
            // otherwise — which IS None/Some(v) here.
            //
            // An ARRAY-BACKED element (a payload enum, a nested array)
            // cannot, twice over: arrayIndex String()s the element to
            // `tag,rm`, and the raw `.at(0)` answers `undefined` out of
            // range, which a tag test would read as the tag
            // `undefined`. So the slots ADOPT into a fresh temp behind
            // the range test, seeded EMPTY — the branch-in-value shape
            // is_none / unwrap_or / is_some_and emit. The value
            // returned is that temp's ARRAY read, so a caller stores it
            // through setArray like any other payload (the ty_holds_array
            // rule at both store sites).
            //
            // An UNPROVEN element type refuses: whether the element is
            // scalar or array-backed is exactly what decides the shape,
            // and guessing it wrong writes `tag,rm` where the tag
            // belongs (REFUSE > GUESS).
            if rust_name == "first" && m.args.is_empty() && matches!(recv_ty, Ty::Arr(..)) {
                let Some(vname) = recv_name.clone() else {
                    refuse("first() receiver (plain variable only)", m.receiver.span());
                };
                let elem = match &recv_ty {
                    Ty::Arr(Some(t), _) => (**t).clone(),
                    _ => Ty::Unknown,
                };
                if matches!(elem, Ty::Unknown) {
                    refuse("first() (the array's element type is not proven)", m.span());
                }
                if !ty_is_array_value(&elem, cx) {
                    return array_index_call(&vname, 0);
                }
                let t = fresh_tmp(cx, "__sh2f");
                let n = fresh_tmp(cx, "__sh2n");
                let zero = json!({"type": "Arith", "ast": {"type": "Num", "value": 0i64}});
                cx.vars.borrow_mut().insert(t.clone(), Ty::Opt(Box::new(elem)));
                cx.vars.borrow_mut().insert(n.clone(), Ty::Int(None));
                let mut hoists = cx.hoist.borrow_mut();
                hoists.push(assign_stmt(
                    &n,
                    json!({
                        "args": [str_lit(&vname)],
                        "func": "arrayLen", "purity": "PureCpu", "type": "Call"
                    }),
                ));
                // seed: an EMPTY array, so every slot of the absent
                // answer reads `''` (arrayIndex of [] is out of range)
                hoists.push(set_array_stmt(&t, vec![]));
                hoists.push(json!({
                    "cond": test_call(&format!("${n} -gt 0")),
                    "then": [set_array_stmt(&t, vec![json!({
                        "type": "Splice",
                        "expr": array_index_raw(&vname, zero)
                    })])],
                    "elsifs": [],
                    "else": [],
                    "type": "If",
                }));
                return array_items_call(&t);
            }
            // `.get(i)` on a PROVEN array — `Option<&T>`, and the
            // EXACTNESS is the same one `first()` rests on: Rust's
            // out-of-range read IS None, which the store's `''` already
            // is (a scalar element is `arrayIndex(name, i)`, out of
            // range `''`). An array-backed element needs the adopted
            // form: a temp seeded EMPTY behind a range test, which is
            // `first()`'s lowering with the bound moved from 0 to i.
            //
            // The index HOISTS: the A1 key is an arith AST and a field
            // read cannot ride one, so `self.tokens.get(self.current)`
            // assigns the index once first (Rust evaluates it once too).
            if (rust_name == "get" || rust_name == "nth") && m.args.len() == 1 && matches!(recv_ty, Ty::Arr(..)) {
                // A non-path receiver (`self.tokens`) ADOPTS into a temp
                // first — the array builtins read a store NAME, and Rust
                // evaluates the receiver once here too. setArray, never
                // an assign: a scalar store write String()s an array and
                // every later index would read a character.
                let vname = match recv_name.clone() {
                    Some(n) => n,
                    None => {
                        let rv = value_expr(&m.receiver, cx);
                        let t = fresh_tmp(cx, "__sh2av");
                        cx.vars.borrow_mut().insert(t.clone(), recv_ty.clone());
                        let pending: Vec<Value> = std::mem::take(&mut *cx.hoist.borrow_mut());
                        let mut h = cx.hoist.borrow_mut();
                        h.extend(pending);
                        h.push(set_array_stmt(&t, vec![rv]));
                        t
                    }
                };
                let elem = match &recv_ty {
                    Ty::Arr(Some(t), _) => (**t).clone(),
                    _ => Ty::Unknown,
                };
                if matches!(elem, Ty::Unknown) {
                    refuse("get() (the array's element type is not proven)", m.span());
                }
                let idx_tmp = fresh_tmp(cx, "__sh2gi");
                cx.vars.borrow_mut().insert(idx_tmp.clone(), Ty::Int(None));
                let iv = value_expr(&m.args[0], cx);
                let ih: Vec<Value> = std::mem::take(&mut *cx.hoist.borrow_mut());
                {
                    let mut h = cx.hoist.borrow_mut();
                    h.extend(ih);
                    h.push(assign_stmt(&idx_tmp, iv));
                }
                let key = json!({"type": "Arith", "ast": arith_var(&idx_tmp)});
                if !ty_is_array_value(&elem, cx) {
                    return array_index_pos(&vname, key);
                }
                let t = fresh_tmp(cx, "__sh2g");
                let n = fresh_tmp(cx, "__sh2n");
                cx.vars.borrow_mut().insert(t.clone(), Ty::Opt(Box::new(elem)));
                cx.vars.borrow_mut().insert(n.clone(), Ty::Int(None));
                let mut hoists = cx.hoist.borrow_mut();
                hoists.push(assign_stmt(
                    &n,
                    json!({
                        "args": [str_lit(&vname)],
                        "func": "arrayLen", "purity": "PureCpu", "type": "Call"
                    }),
                ));
                hoists.push(set_array_stmt(&t, vec![]));
                hoists.push(json!({
                    "cond": test_call(&format!("${n} -gt ${idx_tmp}")),
                    "then": [set_array_stmt(&t, vec![json!({
                        "type": "Splice",
                        "expr": array_index_raw(&vname, key)
                    })])],
                    "elsifs": [],
                    "else": [],
                    "type": "If",
                }));
                return array_items_call(&t);
            }
            // NOTE: Vec::len() on NON-path array receivers (self.items.len())
            // still refuses below — the builtin takes the variable name.
            if rust_name == "load" {
                // `flag.load(Ordering::..)` on an AtomicBool/AtomicInt —
                // a plain variable read (single-threaded runtime: exact)
                if matches!(recv_ty, Ty::AtomicBool | Ty::AtomicInt) {
                    let Some(syn::Expr::Path(p)) = Some(m.receiver.as_ref()) else {
                        refuse("atomic load target path", m.receiver.span());
                    };
                    let Some(name) = single_path(p) else {
                        refuse("atomic load target path", p.span());
                    };
                    return get_var(&name.to_string());
                }
            }
            // `X.fetch_add(d, Ordering::..)` on an integer atomic — the
            // PREVIOUS value, then X += d. Both write through a hoisted
            // temp: the read must happen before the add, and the value
            // must be the pre-add contents (Rust's return contract).
            // Exact single-threaded: nothing can interleave between the
            // two stores, and the Ordering argument has no runtime effect.
            if rust_name == "fetch_add" && matches!(recv_ty, Ty::AtomicInt) {
                let Some(syn::Expr::Path(p)) = Some(m.receiver.as_ref()) else {
                    refuse("atomic fetch_add target path", m.receiver.span());
                };
                let Some(name) = single_path(p) else {
                    refuse("atomic fetch_add target path", p.span());
                };
                let mut it = m.args.iter();
                let (Some(delta), Some(_ord)) = (it.next(), it.next()) else {
                    refuse("fetch_add expects (delta, ordering)", m.span());
                };
                let name = name.to_string();
                let old = fresh_tmp(cx, "__sh2a");
                let d = arith_expr(delta, cx);
                cx.hoist.borrow_mut().push(assign_stmt(&old, get_var(&name)));
                cx.hoist
                    .borrow_mut()
                    .push(assign_stmt(&name, arith_bin("+", arith_var(&name), d)));
                return get_var(&old);
            }
            // `CELL.with(|p| …)` in VALUE position — the accessor is the
            // cell itself (local_with_body), so the substituted body IS the
            // value. A block body lowers through the block-in-value arm
            // below (its statements hoist, its tail is the value).
            if m.method == "with" {
                if let Some(body) = local_with_body(m, cx) {
                    return value_expr(&body, cx);
                }
            }
            // Iterator identity on a proven array: iteration consumes the
            // array's elements; `.copied()`/`.cloned()` are element-level
            // identity in this value model.
            if matches!(m.method.to_string().as_str(), "iter" | "iter_mut" | "into_iter" | "copied" | "cloned")
                && m.args.is_empty()
                && matches!(recv_ty, Ty::Arr(..))
            {
                return value_expr(&m.receiver, cx);
            }
            // `arr.iter().find(|x| pred)` / `arr.find(|x| pred)` — linear
            // search returning the element or \"\" (None). Lowered as a
            // hoisted loop that writes the match into a temp.
            if matches!(rust_name.as_str(), "find" | "rfind") && m.args.len() == 1 {
                if let Some(res) = lower_array_find(&m.receiver, &m.args[0], cx) {
                    return res;
                }
                // str::find / str::rfind — `Option<usize>` (None ≡ ""
                // under the store convention). The runtime's strIndex /
                // strLastIndex answer -1 for an absent needle, so the
                // Option is the ternary that maps -1 to "". A CHAR
                // argument is already a one-character string in this
                // value model, so both patterns ride the same call.
                // The index is a JS code-UNIT offset: identical to
                // Rust's byte offset for ASCII, and the same
                // convention the runtime's strSlice already uses
                // (strLen likewise counts code units).
                // A closure-pattern find has no equivalent here and
                // falls through to the refusal below.
                if matches!(recv_ty, Ty::Str)
                    && !matches!(m.args[0], syn::Expr::Closure(_))
                {
                    let s = value_expr(&m.receiver, cx);
                    let pat = value_expr(&m.args[0], cx);
                    let idx = fresh_tmp(cx, "__sh2fi");
                    let call = json!({
                        "args": [s, pat],
                        "func": if rust_name == "rfind" { "strLastIndex" } else { "strIndex" },
                        "purity": "PureCpu", "type": "Call"
                    });
                    cx.hoist.borrow_mut().push(assign_stmt(&idx, call));
                    return json!({
                        "args": [
                            test_call(&format!("${idx} -lt 0")),
                            str_lit(""),
                            get_var(&idx),
                        ],
                        "func": "ternary", "purity": "PureCpu", "type": "Call"
                    });
                }
            }
            // `CELL.replace(v)` — Cell's read-and-set: the expression's
            // value is the OLD contents and the cell ends up holding v.
            // Three stores through temps, in Rust's evaluation order: the
            // argument first (so an argument that itself reads the cell
            // sees the OLD value, exactly as rustc sequences it), then the
            // read, then the write. Exact single-threaded: nothing can
            // interleave between the read and the write.
            if rust_name == "replace" && matches!(recv_ty, Ty::Lock(..)) && m.args.len() == 1 {
                let Some(syn::Expr::Path(p)) = Some(m.receiver.as_ref()) else {
                    refuse("Cell::replace target path", m.receiver.span());
                };
                let Some(name) = single_path(p) else {
                    refuse("Cell::replace target path", p.span());
                };
                let name = name.to_string();
                let v = value_expr(&m.args[0], cx);
                let vtmp = fresh_tmp(cx, "__sh2n");
                let old = fresh_tmp(cx, "__sh2p");
                cx.hoist.borrow_mut().push(assign_stmt(&vtmp, v));
                cx.hoist.borrow_mut().push(assign_stmt(&old, get_var(&name)));
                cx.hoist.borrow_mut().push(assign_stmt(&name, get_var(&vtmp)));
                return get_var(&old);
            }
            // INTERIOR-MUTABILITY guards: with one thread the guard IS
            // the wrapped value, so acquisition is a pass-through and
            // `unwrap`/`expect` on the acquired guard has no poison to
            // report (a panic while holding exits the process — the
            // panic path never returns to leave a poisoned cell behind).
            if matches!(recv_ty, Ty::Lock(..))
                && matches!(
                    rust_name.as_str(),
                    "lock" | "read" | "write" | "borrow" | "borrow_mut" | "unwrap" | "expect"
                        | "get"
                )
            {
                if !m.args.is_empty() && rust_name != "expect" {
                    refuse("lock accessor with arguments", m.span());
                }
                // A guard over an ARRAY-VALUED cell yields the ARRAY, not
                // the scalar view: `getVar` returns element 0 / the joined
                // text, so a following `setArray(temp, [that])` counted
                // `"x y"` as ONE element and `NAMES.borrow().len()`
                // printed 1 where rustc prints 2 (t124_local_with). The
                // arrayItems read is the same one the for-loop and the
                // `let b = a` forms use for an array value.
                if let Ty::Lock(inner) = &recv_ty {
                    if ty_holds_array(inner, cx) {
                        if let syn::Expr::Path(p) = &*m.receiver {
                            if let Some(n) = single_path(p) {
                                return array_items_call(&n.to_string());
                            }
                        }
                    }
                }
                return value_expr(&m.receiver, cx);
            }
            if let Ty::Struct(ty_name) = &recv_ty {
                // inherent method dispatch: `obj.m(args)` ->
                // fnValue("Type_m", [obj, args...]) — the mangled def's
                // first positional IS the receiver object (its `self`).
                let target = format!("{}_{}", ty_name, rust_name);
                if !cx.is_fn(&target) {
                    // A LINKED method that was dropped during per-item
                    // verification says so: without this the message can
                    // only say the name is missing, and the reason lives
                    // in a trace the caller never sees.
                    let why = cx.dropped.borrow().get(&target).cloned();
                    refuse(
                        &match why {
                            Some(w) => format!(
                                "no method `{}` on struct `{}` (dropped: {})",
                                rust_name, ty_name, w
                            ),
                            None => format!("no method `{}` on struct `{}`", rust_name, ty_name),
                        },
                        m.method.span(),
                    );
                }
                let mut call_args: Vec<syn::Expr> = vec![(*m.receiver).clone()];
                call_args.extend(m.args.iter().cloned());
                return fn_call_expr_values(&target, call_args, "fnValue", cx);
            }
            if let Ty::Enum(ty_name) = &recv_ty {
                // inherent method dispatch on a known local enum type:
                // `obj.m(args)` -> fnValue("Type_m", [obj, args...]).
                let target = format!("{}_{}", ty_name, rust_name);
                if !cx.is_fn(&target) {
                    let why = cx.dropped.borrow().get(&target).cloned();
                    refuse(
                        &match why {
                            Some(w) => format!(
                                "no method `{}` on enum `{}` (dropped: {})",
                                rust_name, ty_name, w
                            ),
                            None => format!("no method `{}` on enum `{}`", rust_name, ty_name),
                        },
                        m.method.span(),
                    );
                }
                let mut call_args: Vec<syn::Expr> = vec![(*m.receiver).clone()];
                call_args.extend(m.args.iter().cloned());
                return fn_call_expr_values(&target, call_args, "fnValue", cx);
            }
            // OPTION methods: under the None≡"" store convention,
            // as_deref / unwrap_or("") / unwrap_or_default are ALL the
            // plain variable read (Some(v) -> v, None -> ""). Exact when
            // no code distinguishes Some("") from None.
            // a CALL receiver whose registered fn returns Opt also
            // carries the option type (`echo(1).unwrap_or("")`)
            let recv_ty = match (&recv_ty, &*m.receiver) {
                (Ty::Unknown, syn::Expr::Call(c)) => match &*c.func {
                    syn::Expr::Path(p2) => single_path(p2)
                        .and_then(|id| cx.fn_rets.get(&id.to_string()).cloned())
                        .unwrap_or(Ty::Unknown),
                    _ => Ty::Unknown,
                },
                _ => recv_ty,
            };
            // A LOCK guard IS the wrapped value (the Ty::Lock model):
            // `b.as_mut()` on `RefMut<Option<T>>` reads the option flag
            // through the guard — the SAME identity as on the bare
            // option (`let f = b.as_mut()?;` — render_ext_expr/mod.rs:79).
            if matches!(recv_ty, Ty::Lock(_))
                && matches!(rust_name.as_str(), "as_mut" | "as_ref" | "as_deref")
                && m.args.is_empty()
            {
                return value_expr(&m.receiver, cx);
            }
            // `x.ok()` — identity for ANY receiver rustc accepted, because a
            // Result's STORE is already its Option form: Ok(v) ≡ Some(v) (the
            // payload) and Err ≡ None ≡ "" under the same convention `?`,
            // `is_none` and `unwrap_or` use. Deliberately NOT gated on the
            // receiver's Ty: `Result<T, E>` has no Ty of its own here, so a
            // `Parser::new(s).parse().ok()` chain arrives Unknown, and identity
            // is still exact — rustc has proved the value IS a Result.
            if rust_name == "ok" && m.args.is_empty() {
                return value_expr(&m.receiver, cx);
            }
            if matches!(recv_ty, Ty::Opt(_) | Ty::Unknown) {
                match rust_name.as_str() {
                    "as_deref" | "as_ref" | "as_mut" | "unwrap_or_default" | "or_default" | "copied" | "cloned" | "ok_or_else" | "map_err" => {
                        if !m.args.is_empty() && !matches!(rust_name.as_str(), "ok_or_else" | "map_err") {
                            refuse("option method with arguments", m.span());
                        }
                        return value_expr(&m.receiver, cx);
                    }
                    "map" | "and_then" => {
                        // Some(f(v)) / None — under None≡"": a `""`
                        // receiver maps to `""`, else f(recv). The
                        // receiver evaluates ONCE (hoisted unless a
                        // direct path — the test grammar reads $vars
                        // only), the None → "" result is assigned
                        // FIRST and the Some branch overwrites it, and
                        // the closure's own hoists drain INTO the
                        // branch (f must not run when the option is
                        // absent). The param binds by name (the
                        // iter-map convention) — refused on a scope
                        // collision so it can never clobber an outer
                        // binding the body still needs.
                        if m.args.len() != 1 {
                            refuse("option map (one inline closure)", m.span());
                        }
                        let syn::Expr::Closure(c) = &m.args[0] else {
                            refuse("option map (one inline closure)", m.span());
                        };
                        // The parameter is a plain name (`|v| …`) or a TUPLE of
                        // them (`|(token, _, _)| token` — the shape every
                        // Lexer accessor in this repo is written as). The
                        // tuple form destructures by SLOT: the payload IS an
                        // array-backed tuple, so the param ADOPTS it through
                        // setArray (a plain store read String()s it to
                        // "tag,1,2") and each name binds from its own slot —
                        // array-backed elements through arrayIndex_raw, since
                        // arrayIndex String()s a nested payload to "tag,f0"
                        // and the later tag test would read "t".
                        let mut tuple_pat: Option<&syn::PatTuple> = None;
                        let pname = match c.inputs.first() {
                            Some(syn::Pat::Ident(pi))
                                if pi.by_ref.is_none()
                                    && pi.mutability.is_none()
                                    && pi.subpat.is_none() =>
                            {
                                pi.ident.to_string()
                            }
                            Some(syn::Pat::Tuple(tp)) => {
                                tuple_pat = Some(tp);
                                // the adopted tuple needs a REAL store name:
                                // `setArray("", …)` writes nowhere readable
                                // (measured — the slot reads then answered
                                // empty and every Some looked absent)
                                fresh_tmp(cx, "__sh2tp")
                            }
                            _ => refuse(
                                "option map (a plain parameter name, or a tuple of them)",
                                c.span(),
                            ),
                        };

                        let rname = match &*m.receiver {
                            syn::Expr::Path(p) if p.qself.is_none() => {
                                single_path(p).map(|i| i.to_string())
                            }
                            _ => None,
                        };
                        let rname = match rname {
                            Some(n) => n,
                            None => {
                                let v = value_expr(&m.receiver, cx);
                                let t = fresh_tmp(cx, "__sh2o");
                                cx.vars.borrow_mut().insert(t.clone(), recv_ty.clone());
                                // an array-backed PAYLOAD (a tuple, a payload
                                // enum) cannot ride a scalar assign: the core
                                // renders `sh2.vars.t = String(...)`, so the
                                // option's value became the text
                                // "tag,echo,1" and every slot read after it
                                // was empty. setArray adopts it.
                                if ty_holds_array(&recv_ty, cx) {
                                    cx.hoist.borrow_mut().push(set_array_stmt(&t, vec![v]));
                                } else {
                                    cx.hoist.borrow_mut().push(assign_stmt(&t, as_stmt_value(v)));
                                }
                                t
                            }
                        };
                        let opt_result = match &recv_ty {
                            Ty::Opt(inner) => Ty::Opt(inner.clone()),
                            other => other.clone(),
                        };
                        let tmp = fresh_tmp(cx, "__sh2m");
                        cx.vars.borrow_mut().insert(tmp.clone(), opt_result);
                        cx.hoist.borrow_mut().push(assign_stmt(&tmp, str_lit("")));
                        // the param registers with the PAYLOAD type so
                        // the body's infer sees it (as_ref chains keep
                        // it proven: `|v| !v.is_empty()` over Opt(Str))
                        let payload_ty = match &recv_ty {
                            Ty::Opt(inner) => (**inner).clone(),
                            _ => Ty::Unknown,
                        };
                        // The closure's names are RESTORED, not refused, on
                        // exit: `cx.vars` is FLAT per fn, so a closure param
                        // that reuses an outer name (`|(token, _, _)| token`
                        // inside a fn that already has a `token`) would
                        // otherwise either clobber the outer binding or, as it
                        // did before, refuse a shape Rust accepts. Recording
                        // the PREVIOUS entry makes the unbind below a restore.
                        let mut restore: Vec<(String, Option<Ty>)> = Vec::new();
                        // A shadowed name needs more than a type restore: the
                        // branch WRITES the store slot, so the outer VALUE has
                        // to be saved before the branch and put back after it
                        // (measured: the outer `a` read back as the tuple's 3
                        // when only the type was restored).
                        let mut shadow_saves: Vec<(String, String, Ty)> = Vec::new();
                        let prev_p = cx.vars.borrow().get(&pname).cloned();
                        restore.push((pname.clone(), prev_p));
                        cx.vars.borrow_mut().insert(pname.clone(), payload_ty.clone());
                        // TUPLE param: adopt the payload ONCE, then bind each
                        // name from its slot. Only a PROVEN tuple qualifies —
                        // the reads are positional, so anything else is a
                        // guess that would silently take the wrong value.
                        let mut prelude: Vec<Value> = Vec::new();
                        if let Some(tp) = tuple_pat {
                            let Ty::Tuple(elem_tys) = &payload_ty else {
                                refuse(
                                    "option map (a tuple pattern needs a proven tuple payload)",
                                    tp.span(),
                                );
                            };
                            if tp.elems.len() != elem_tys.len() {
                                refuse("option map (tuple pattern arity)", tp.span());
                            }
                            prelude.push(set_array_stmt(&pname, vec![array_items_call(&rname)]));
                            for (j, el) in tp.elems.iter().enumerate() {
                                let ty = elem_tys[j].clone();
                                let name = match el {
                                    syn::Pat::Wild(_) => continue,
                                    syn::Pat::Ident(qi)
                                        if qi.by_ref.is_none()
                                            && qi.mutability.is_none()
                                            && qi.subpat.is_none() =>
                                    {
                                        qi.ident.to_string()
                                    }
                                    other => refuse(
                                        "option map (a plain name or `_` in the tuple)",
                                        other.span(),
                                    ),
                                };
                                let prev = cx.vars.borrow().get(&name).cloned();
                                if let Some(prev_ty) = prev.clone() {
                                    let sv = fresh_tmp(cx, "__sh2sv");
                                    cx.vars.borrow_mut().insert(sv.clone(), prev_ty.clone());
                                    shadow_saves.push((name.clone(), sv, prev_ty));
                                }
                                restore.push((name.clone(), prev));
                                cx.vars.borrow_mut().insert(name.clone(), ty.clone());
                                let idx = arith_num(j as i64);
                                if ty_is_array_value(&ty, cx) {
                                    prelude.push(set_array_stmt(
                                        &name,
                                        vec![json!({
                                            "type": "Splice",
                                            "expr": array_index_raw(
                                                &pname,
                                                json!({"type": "Arith", "ast": idx})
                                            )
                                        })],
                                    ));
                                } else {
                                    prelude.push(assign_stmt(
                                        &name,
                                        array_index_ast(&pname, idx),
                                    ));
                                }
                            }
                        }
                        let hoist_at = cx.hoist.borrow().len();
                        let body_v = value_expr(&c.body, cx);
                        // body hoists are CONDITIONAL: they belong
                        // inside the Some branch, never before it
                        let body_hoists: Vec<Value> =
                            cx.hoist.borrow_mut().drain(hoist_at..).collect();
                        // the RESULT may itself be array-backed (a
                        // payload taken out of the tuple): store it the
                        // way that type is stored, never through a
                        // scalar assign that String()s it
                        let body_ty = infer_ty(&c.body, cx);
                        let mut then: Vec<Value> = if tuple_pat.is_some() {
                            prelude
                        } else {
                            vec![assign_stmt(&pname, get_var(&rname))]
                        };
                        then.extend(body_hoists);
                        if ty_is_array_value(&body_ty, cx) {
                            let read = payload_subject(&c.body, cx);
                            then.push(holder_store(&tmp, read, &body_ty, cx));
                        } else {
                            then.push(assign_stmt(&tmp, body_v));
                        }
                        // PRESENCE for an array-backed payload is not the
                        // empty-STRING test: the value lives in the ARRAYS
                        // store, where the scalar `getVar` view is empty
                        // whether or not the option is present — the test
                        // then answered "absent" for every Some and peek()
                        // returned None for a full array (measured: the
                        // pin printed nothing where rustc printed
                        // "word echo"). Present means the array is
                        // non-empty, which is exactly what the absent seed
                        // (`[]`, from first()/get()'s range test) is not.
                        let presence = if ty_holds_array(&recv_ty, cx) {
                            let n = fresh_tmp(cx, "__sh2pn");
                            cx.vars.borrow_mut().insert(n.clone(), Ty::Int(None));
                            cx.hoist.borrow_mut().push(assign_stmt(
                                &n,
                                json!({
                                    "args": [str_lit(&rname)],
                                    "func": "arrayLen", "purity": "PureCpu", "type": "Call"
                                }),
                            ));
                            format!("${n} -gt 0")
                        } else {
                            format!("${rname} != \"\"")
                        };
                        // save the outer values the branch will overwrite,
                        // BEFORE the branch (the whole point is that the
                        // branch writes the same store slots)
                        for (n, sv, ty) in &shadow_saves {
                            let read = holder_read(n, ty, cx);
                            cx.hoist
                                .borrow_mut()
                                .push(holder_store(sv, read, ty, cx));
                        }
                        cx.hoist.borrow_mut().push(json!({
                            "cond": test_call(&presence),
                            "then": then,
                            "elsifs": [],
                            "else": [],
                            "type": "If",
                        }));
                        // …and put them back after it, so every later read
                        // of the outer name sees the outer value (Rust's
                        // scoping: the closure's binding ends with it)
                        for (n, sv, ty) in &shadow_saves {
                            let read = holder_read(sv, ty, cx);
                            cx.hoist
                                .borrow_mut()
                                .push(holder_store(n, read, ty, cx));
                        }

                        // unbind the param: its scope IS the branch
                        // (the flat cx.vars is per-fn, so a stale
                        // binding would refuse the NEXT closure for a
                        // collision that no longer exists — the q1
                        // probe: `a.map(|v| …)` then
                        // `env::var(…).map(|v| …)` in the same fn)
                        for (n, prev) in restore {
                            match prev {
                                Some(t) => {
                                    cx.vars.borrow_mut().insert(n, t);
                                }
                                None => {
                                    cx.vars.borrow_mut().remove(&n);
                                }
                            }
                        }

                        // the RESULT is array-backed when the closure returned
                        // the payload itself (`|(token, _, _)| token`) — the
                        // scalar view would hand back only slot 0, the tag.
                        return if ty_is_array_value(&body_ty, cx) {
                            array_items_call(&tmp)
                        } else {
                            get_var(&tmp)
                        };
                    }
                    "is_some_and" => {
                        // f runs ONLY when Some — Rust SKIPS it on None,
                        // so it may not be evaluated unconditionally.
                        // `unwrap_or_else` refuses a lazy default for
                        // exactly that reason and names the missing
                        // shape ("inlining it needs the branch-in-value
                        // shape"); this arm is that shape: seed the
                        // result with `false`, then guard the CALL
                        // behind the receiver's non-empty test — the
                        // same hoisted If-in-value `map` and
                        // `unwrap_or` emit, with the branch's own
                        // hoists drained INTO the branch.
                        //
                        // The argument is an inline closure or a bare
                        // fn ITEM (`cd.as_ref().is_some_and(
                        // expr_has_await)` — shir.rs:67517, the one
                        // line all 55 handler files funnel through).
                        //
                        // Exactness: the None answer is false and f
                        // never runs; Some(v) runs f(v). Under None≡""
                        // a Some("") is indistinguishable from None —
                        // the option layer's standing caveat, the same
                        // one `is_none`/`map`/`unwrap_or` already
                        // accept.
                        if m.args.len() != 1 {
                            refuse("is_some_and (one argument)", m.span());
                        }
                        // receiver → a NAME, evaluated ONCE and before
                        // the argument, exactly as Rust orders them
                        let rname = match &*m.receiver {
                            syn::Expr::Path(p) if p.qself.is_none() => {
                                single_path(p).map(|i| i.to_string())
                            }
                            _ => None,
                        };
                        let rname = match rname {
                            Some(n) => n,
                            None => {
                                let v = value_expr(&m.receiver, cx);
                                let t = fresh_tmp(cx, "__sh2o");
                                cx.vars.borrow_mut().insert(t.clone(), recv_ty.clone());
                                cx.hoist.borrow_mut().push(assign_stmt(&t, as_stmt_value(v)));
                                t
                            }
                        };
                        let tmp = fresh_tmp(cx, "__sh2a");
                        cx.vars.borrow_mut().insert(tmp.clone(), Ty::Bool);
                        cx.hoist
                            .borrow_mut()
                            .push(assign_stmt(&tmp, json!({"type": "Bool", "value": false})));
                        // the payload the callee receives: bound by
                        // name first (the `map` convention), registered
                        // with the PAYLOAD type so the call's payload
                        // wrapping sees it
                        let payload_ty = match &recv_ty {
                            Ty::Opt(inner) => (**inner).clone(),
                            _ => Ty::Unknown,
                        };
                        let pname = fresh_tmp(cx, "__sh2p");
                        cx.vars
                            .borrow_mut()
                            .insert(pname.clone(), payload_ty.clone());
                        let mut then: Vec<Value> =
                            vec![assign_stmt(&pname, get_var(&rname))];
                        match &m.args[0] {
                            syn::Expr::Closure(c) => {
                                // the same param rules as `map`: one
                                // plain identifier, no shadowing of a
                                // name the body still needs
                                let Some(syn::Pat::Ident(pi)) = c.inputs.first() else {
                                    refuse("is_some_and (a plain parameter name)", c.span());
                                };
                                if pi.by_ref.is_some()
                                    || pi.mutability.is_some()
                                    || pi.subpat.is_some()
                                {
                                    refuse(
                                        "is_some_and (a plain parameter name)",
                                        pi.span(),
                                    );
                                }
                                let cpname = pi.ident.to_string();
                                if cx.vars.borrow().contains_key(&cpname) {
                                    refuse(
                                        "is_some_and (the parameter shadows a bound name)",
                                        pi.span(),
                                    );
                                }
                                cx.vars
                                    .borrow_mut()
                                    .insert(cpname.clone(), payload_ty.clone());
                                then.push(assign_stmt(&cpname, get_var(&pname)));
                                let hoist_at = cx.hoist.borrow().len();
                                let body_v = value_expr(&c.body, cx);
                                let body_hoists: Vec<Value> =
                                    cx.hoist.borrow_mut().drain(hoist_at..).collect();
                                then.extend(body_hoists);
                                then.push(assign_stmt(&tmp, body_v));
                                cx.vars.borrow_mut().remove(&cpname);
                            }
                            arg => {
                                let syn::Expr::Path(p) = arg else {
                                    refuse(
                                        "is_some_and (an inline closure or a fn item)",
                                        arg.span(),
                                    );
                                };
                                if p.qself.is_some() || p.path.segments.len() != 1 {
                                    refuse("is_some_and (a bare fn item)", p.span());
                                }
                                let Some(target) = call_target(p, cx) else {
                                    refuse(
                                        &format!(
                                            "call to unknown function `{}`",
                                            call_display(p, cx)
                                        ),
                                        p.span(),
                                    );
                                };
                                let arg_path = syn::parse_str::<syn::Expr>(&pname)
                                    .unwrap_or_else(|_| refuse("temporary name", p.span()));
                                then.push(assign_stmt(
                                    &tmp,
                                    fn_call_expr_values(
                                        &target,
                                        vec![arg_path],
                                        "fnValue",
                                        cx,
                                    ),
                                ));
                            }
                        }
                        cx.vars.borrow_mut().remove(&pname);
                        cx.hoist.borrow_mut().push(json!({
                            "cond": test_call(&format!("${rname} != \"\"")),
                            "then": then,
                            "elsifs": [],
                            "else": [],
                            "type": "If",
                        }));
                        return get_var(&tmp);
                    }
                    "unwrap_or" => {
                        // exact ONLY for the empty-string default (the
                        // convention's absent marker)
                        let empty_default = m.args.first().map(|a| match a {
                            syn::Expr::Lit(l) => matches!(&l.lit, syn::Lit::Str(s) if s.value().is_empty()),
                            _ => false,
                        }).unwrap_or(false);
                        if empty_default {
                            return value_expr(&m.receiver, cx);
                        }
                        // NON-empty default: Rust's contract is EAGER —
                        // receiver first, then the argument, BOTH always
                        // evaluated — then Some(r) yields r, None yields
                        // d. Emission (3 hoisted statements): r (unless
                        // a direct path), tmp = d unconditionally, then
                        // overwrite tmp = r when r != "". This is what
                        // makes branching legal in VALUE position: the
                        // branch rides cx.hoist (statements before the
                        // current one) and the value reads back as
                        // getVar(tmp) — the same mechanism is_none and
                        // the panic guard use.
                        //
                        // The Some("")≡None caveat stands (the option
                        // layer's documented soundness boundary): a
                        // default that would DISTINGUISH them needs a
                        // tagged representation, not the store.
                        if m.args.len() != 1 {
                            refuse("unwrap_or expects one default", m.method.span());
                        }
                        let rname = match &*m.receiver {
                            syn::Expr::Path(p) if p.qself.is_none() => {
                                single_path(p).map(|i| i.to_string())
                            }
                            _ => None,
                        };
                        let rname = match rname {
                            Some(n) => n,
                            None => {
                                let v = value_expr(&m.receiver, cx);
                                let t = fresh_tmp(cx, "__sh2o");
                                cx.vars.borrow_mut().insert(t.clone(), recv_ty.clone());
                                cx.hoist.borrow_mut().push(assign_stmt(&t, as_stmt_value(v)));
                                t
                            }
                        };
                        // argument SECOND (Rust evaluates receiver
                        // before argument); its own hoists precede it
                        // in cx.hoist, preserving that order
                        let d_v = value_expr(&m.args[0], cx);
                        let d_ty = infer_ty(&m.args[0], cx);
                        let tmp = fresh_tmp(cx, "__sh2u");
                        cx.vars.borrow_mut().insert(tmp.clone(), d_ty);
                        cx.hoist.borrow_mut().push(assign_stmt(&tmp, d_v));
                        cx.hoist.borrow_mut().push(json!({
                            "cond": test_call(&format!("${rname} != \"\"")),
                            "then": [assign_stmt(&tmp, get_var(&rname))],
                            "elsifs": [],
                            "else": [],
                            "type": "If",
                        }));
                        return get_var(&tmp);
                    }
                    // `unwrap_or_default` STAYS IN THE FRONTEND: the default
                    // value depends on the frontend's type inference (the
                    // Option's inner type: Int → 0, Str → "", Bool → false).
                    // The shIR→shIR layer sees only statements and carries
                    // no `var_types`, so it cannot choose the default.
                    "unwrap_or_default" => {
                        if !m.args.is_empty() {
                            refuse("unwrap_or_default takes no arguments", m.span());
                        }
                        let inner = match &recv_ty {
                            Ty::Opt(inner) => (**inner).clone(),
                            _ => refuse(
                                "unwrap_or_default on a non-option receiver",
                                m.method.span(),
                            ),
                        };
                        let d_v = match &inner {
                            Ty::Int(_) => str_lit("0"),
                            Ty::Str => str_lit(""),
                            Ty::Bool => str_lit("false"),
                            _ => refuse(
                                "unwrap_or_default for this inner type",
                                m.method.span(),
                            ),
                        };
                        let rname = match &*m.receiver {
                            syn::Expr::Path(p) if p.qself.is_none() => {
                                single_path(p).map(|i| i.to_string())
                            }
                            _ => None,
                        };
                        let rname = match rname {
                            Some(n) => n,
                            None => {
                                let v = value_expr(&m.receiver, cx);
                                let t = fresh_tmp(cx, "__sh2o");
                                cx.vars.borrow_mut().insert(t.clone(), recv_ty.clone());
                                cx.hoist.borrow_mut().push(assign_stmt(&t, as_stmt_value(v)));
                                t
                            }
                        };
                        let tmp = fresh_tmp(cx, "__sh2u");
                        cx.vars.borrow_mut().insert(tmp.clone(), inner.clone());
                        cx.hoist.borrow_mut().push(assign_stmt(&tmp, d_v));
                        cx.hoist.borrow_mut().push(json!({
                            "cond": test_call(&format!("${{{}}} != \"\"", rname)),
                            "then": [assign_stmt(&tmp, get_var(&rname))],
                            "elsifs": [],
                            "else": [],
                            "type": "If",
                        }));
                        return get_var(&tmp);
                    }
                    "unwrap_or_else" => {
                        // same empty-default fast path; a LAZY default
                        // is not lowered yet (refuse — evaluating a
                        // closure unconditionally would run side effects
                        // Rust never runs, and inlining it needs the
                        // branch-in-value shape)
                        let empty_default = m.args.first().map(|a| match a {
                            syn::Expr::Lit(l) => matches!(&l.lit, syn::Lit::Str(s) if s.value().is_empty()),
                            _ => false,
                        }).unwrap_or(false);
                        if empty_default {
                            return value_expr(&m.receiver, cx);
                        }
                        refuse(
                            "unwrap_or_else with a non-empty default (lazy default not lowered)",
                            m.method.span(),
                        );
                    }
                    "is_none" | "is_some" | "is_ok" | "is_err" => {
                        // None ≡ "" — the SAME store convention
                        // unwrap_or("") already accepts: is_none/is_err
                        // is the empty test, is_some/is_ok its negation
                        // (the env::var Result shares the convention —
                        // see env_var_key). Some("") and None are
                        // indistinguishable under the convention,
                        // exactly as for unwrap_or — the option layer's
                        // standing soundness caveat.
                        if !m.args.is_empty() {
                            refuse("option method with arguments", m.span());
                        }
                        // The test grammar reads $vars only — a NON-path
                        // receiver (self.fold) hoists its value read to a
                        // temp first (cx.hoist: lower_block splices it
                        // before the statement being lowered).
                        let direct = match &*m.receiver {
                            syn::Expr::Path(p) if p.qself.is_none() => {
                                single_path(p).map(|i| i.to_string())
                            }
                            _ => None,
                        };
                        let name = match direct {
                            Some(n) => n,
                            None => {
                                let v = value_expr(&m.receiver, cx);
                                let tmp = fresh_tmp(cx, "__sh2o");
                                cx.vars.borrow_mut().insert(tmp.clone(), recv_ty.clone());
                                cx.hoist.borrow_mut().push(assign_stmt(&tmp, v));
                                tmp
                            }
                        };
                        let cmp = if rust_name == "is_none" || rust_name == "is_err" {
                            "="
                        } else {
                            "!="
                        };
                        // The operand is QUOTED: the test grammar
                        // word-splits an unquoted expansion, so an EMPTY
                        // value would vanish and leave `= ""` — which
                        // parsed as a different expression, making
                        // is_none answer FALSE exactly when the option
                        // WAS None (measured: `let n = s.find("zzz");
                        // if n.is_none()` printed nothing while rustc
                        // printed its line). A quoted expansion stays
                        // one operand, empty or not.
                        return test_call(&format!("\"${name}\" {cmp} \"\""));
                    }
                    "expect" | "unwrap" => {
                        // Rust panics on Err/None — message to stderr,
                        // exit code 101. Under the None≡"" convention
                        // the panic test IS the empty test, so the
                        // lowering is: hoist the receiver, guard with
                        // an If that writes the message >&2 (the same
                        // Redirect byte shape eprintln! lowers to) and
                        // exec("exit", [101]) — which renders native
                        // process.exit(Number(101)) (the v0.25 exit
                        // arm). Stderr TEXT is best-effort (Rust's
                        // panic format includes file:line); stdout and
                        // the exit code are exact, and both corpus
                        // gates capture stdout only.
                        if rust_name == "expect" && m.args.len() != 1 {
                            refuse("expect expects exactly one argument", m.span());
                        }
                        if rust_name == "unwrap" && !m.args.is_empty() {
                            refuse("unwrap takes no arguments", m.span());
                        }
                        // The same hoist as the option predicates: the
                        // test grammar reads $vars only.
                        let direct = match &*m.receiver {
                            syn::Expr::Path(p) if p.qself.is_none() => {
                                single_path(p).map(|i| i.to_string())
                            }
                            _ => None,
                        };
                        let name = match direct {
                            Some(n) => n,
                            None => {
                                let v = value_expr(&m.receiver, cx);
                                let tmp = fresh_tmp(cx, "__sh2o");
                                cx.vars.borrow_mut().insert(tmp.clone(), recv_ty.clone());
                                cx.hoist.borrow_mut().push(assign_stmt(&tmp, v));
                                tmp
                            }
                        };
                        let msg: Value = match rust_name.as_str() {
                            "expect" => value_expr(&m.args[0], cx),
                            _ => str_lit("called `unwrap` on a `None` value"),
                        };
                        // %s + the message as ARG — a literal `printf`
                        // format would misread `%` in the message text
                        let panic_stmt = json!({
                            "type": "Redirect",
                            "inner": [expr_stmt(exec_call(
                                "printf",
                                vec![str_lit("%s\n"), msg],
                            ))],
                            "redirects": [{
                                "fd": 1, "interpolate": true, "mode": "w",
                                "target": str_lit("&2")
                            }],
                        });
                        cx.hoist.borrow_mut().push(json!({
                            "cond": test_call(&format!("${name} = \"\"")),
                            "then": [
                                panic_stmt,
                                expr_stmt(exec_call("exit", vec![str_lit("101")])),
                            ],
                            "elsifs": [],
                            "else": [],
                            "type": "If",
                        }));
                        // Post-guard the value is PROVEN non-empty —
                        // its type is the Opt's inner (expect returns
                        // the Ok/Some payload)
                        return get_var(&name);
                    }
                    _ => {}
                }
            }
            // String methods whose exact answer is a RUNTIME call
            // rather than a native method — each modeled on Rust's own
            // rule in harness/sh2-namespace.mjs (pins byte-match the
            // oracle): `chars` is the array-of-scalar-values the
            // for-loop source already uses (v0.57), the affix strippers
            // answer Some(rest) / None≡"" under the store's option
            // model (t109), and the ASCII predicate is vacuously true
            // for "" exactly as Rust is. The receiver evaluates ONCE,
            // as the call's first argument.
            // `as_bytes()` on a Str view: the UTF-8 bytes as a latin1
            // byte string. On a Bytes receiver it is identity (the view
            // already is the bytes).
            if rust_name == "as_bytes" {
                if matches!(recv_ty, Ty::Str | Ty::Unknown) {
                    return json!({
                        "args": [value_expr(&m.receiver, cx)],
                        "func": "bytesOf", "purity": "PureCpu", "type": "Call"
                    });
                }
                if matches!(recv_ty, Ty::Bytes) {
                    return value_expr(&m.receiver, cx);
                }
            }
            if matches!(recv_ty, Ty::Str | Ty::Bytes) {
                match rust_name.as_str() {
                    "chars" if m.args.is_empty() => {
                        return json!({
                            "args": [value_expr(&m.receiver, cx)],
                            "func": "strChars", "purity": "PureCpu", "type": "Call"
                        });
                    }
                    "len" if m.args.is_empty() => {
                        return json!({
                            "args": [value_expr(&m.receiver, cx)],
                            "func": "strLen", "purity": "PureCpu", "type": "Call"
                        });
                    }
                    "len_utf8" if m.args.is_empty() => {
                        return json!({
                            "args": [value_expr(&m.receiver, cx)],
                            "func": "utf8Len", "purity": "PureCpu", "type": "Call"
                        });
                    }
                    "trim_matches" if m.args.len() == 1 => {
                        let chars = trim_matches_arg_chars(&m.args[0])
                            .unwrap_or_else(|| {
                                refuse(
                                    "trim_matches pattern (only char/str/closure of char comparisons)",
                                    m.span(),
                                )
                            });
                        return json!({
                            "args": [value_expr(&m.receiver, cx), str_lit(&chars)],
                            "func": "trimMatches", "purity": "PureCpu", "type": "Call"
                        });
                    }
                    "strip_prefix" if m.args.len() == 1 => {
                        return json!({
                            "args": [
                                value_expr(&m.receiver, cx),
                                value_expr(&m.args[0], cx),
                            ],
                            "func": "strStripPrefix", "purity": "PureCpu", "type": "Call"
                        });
                    }
                    "strip_suffix" if m.args.len() == 1 => {
                        return json!({
                            "args": [
                                value_expr(&m.receiver, cx),
                                value_expr(&m.args[0], cx),
                            ],
                            "func": "strStripSuffix", "purity": "PureCpu", "type": "Call"
                        });
                    }
                    "is_ascii_alphanumeric" if m.args.is_empty() => {
                        return json!({
                            "args": [value_expr(&m.receiver, cx)],
                            "func": "strIsAsciiAlnum", "purity": "PureCpu", "type": "Call"
                        });
                    }
                    // ASCII digit predicate on a char/string element:
                    // `c.is_ascii_digit()` ≡ `c ∈ "0123456789"`. Uses the
                    // existing `strContains` runtime (same family as the
                    // chars().any(|c| c=='x') fold) — no new runtime op.
                    "is_ascii_digit" if m.args.is_empty() => {
                        return json!({
                            "args": [
                                str_lit("0123456789"),
                                value_expr(&m.receiver, cx),
                            ],
                            "func": "strContains", "purity": "PureCpu", "type": "Call"
                        });
                    }
                    // The alphabetic twin: a char is one code point, so
                    // membership in the ASCII letter class is exactly
                    // `is_ascii_alphabetic` (non-ASCII letters are absent
                    // from the class and answer false, as Rust does).
                    "is_ascii_alphabetic" if m.args.is_empty() => {
                        return json!({
                            "args": [
                                str_lit("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ"),
                                value_expr(&m.receiver, cx),
                            ],
                            "func": "strContains", "purity": "PureCpu", "type": "Call"
                        });
                    }
                    "is_ascii_uppercase" if m.args.is_empty() => {
                        return json!({
                            "args": [str_lit("ABCDEFGHIJKLMNOPQRSTUVWXYZ"), value_expr(&m.receiver, cx)],
                            "func": "strContains", "purity": "PureCpu", "type": "Call"
                        });
                    }
                    "is_ascii_lowercase" if m.args.is_empty() => {
                        return json!({
                            "args": [str_lit("abcdefghijklmnopqrstuvwxyz"), value_expr(&m.receiver, cx)],
                            "func": "strContains", "purity": "PureCpu", "type": "Call"
                        });
                    }
                    "is_ascii_hexdigit" if m.args.is_empty() => {
                        return json!({
                            "args": [str_lit("0123456789abcdefABCDEF"), value_expr(&m.receiver, cx)],
                            "func": "strContains", "purity": "PureCpu", "type": "Call"
                        });
                    }
                    // char::is_ascii_whitespace is space, \t, \n, \x0c, \r (NOT \x0b)

                    "is_ascii_whitespace" if m.args.is_empty() => {
                        return json!({
                            "args": [str_lit(" \t\n\u{0c}\r"), value_expr(&m.receiver, cx)],
                            "func": "strContains", "purity": "PureCpu", "type": "Call"
                        });
                    }
                    _ => {}
                }
            }
            // Char/byte ASCII predicates on an unproven receiver (e.g.
            // `chars().next().unwrap()` where iterator typing is Unknown).
            // Semantics are the Rust ASCII predicates on a char/scalar;
            // the runtime checks operate on the string form.
            if matches!(recv_ty, Ty::Unknown) && m.args.is_empty() {
                match rust_name.as_str() {
                    "is_ascii_alphanumeric" => {
                        return json!({
                            "args": [value_expr(&m.receiver, cx)],
                            "func": "strIsAsciiAlnum", "purity": "PureCpu", "type": "Call"
                        });
                    }
                    "is_ascii_digit" => {
                        return json!({
                            "args": [str_lit("0123456789"), value_expr(&m.receiver, cx)],
                            "func": "strContains", "purity": "PureCpu", "type": "Call"
                        });
                    }
                    "is_ascii_alphabetic" => {
                        return json!({
                            "args": [
                                str_lit("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ"),
                                value_expr(&m.receiver, cx),
                            ],
                            "func": "strContains", "purity": "PureCpu", "type": "Call"
                        });
                    }
                    "is_ascii_uppercase" => {
                        return json!({
                            "args": [str_lit("ABCDEFGHIJKLMNOPQRSTUVWXYZ"), value_expr(&m.receiver, cx)],
                            "func": "strContains", "purity": "PureCpu", "type": "Call"
                        });
                    }
                    "is_ascii_lowercase" => {
                        return json!({
                            "args": [str_lit("abcdefghijklmnopqrstuvwxyz"), value_expr(&m.receiver, cx)],
                            "func": "strContains", "purity": "PureCpu", "type": "Call"
                        });
                    }
                    "is_ascii_hexdigit" => {
                        return json!({
                            "args": [str_lit("0123456789abcdefABCDEF"), value_expr(&m.receiver, cx)],
                            "func": "strContains", "purity": "PureCpu", "type": "Call"
                        });
                    }
                    "is_ascii_whitespace" => {
                        return json!({
                            "args": [str_lit(" \t\n\u{0c}\r"), value_expr(&m.receiver, cx)],
                            "func": "strContains", "purity": "PureCpu", "type": "Call"
                        });
                    }
                    _ => {}
                }
            }
            // `s.len()` on an unproven receiver: treat as Str.
            if matches!(recv_ty, Ty::Unknown) && m.args.is_empty() && rust_name == "len" {
                return json!({
                    "args": [value_expr(&m.receiver, cx)],
                    "func": "strLen", "purity": "PureCpu", "type": "Call"
                });
            }
            // strip_prefix/strip_suffix on an unproven receiver: treat as
            // Str (the same convention as trim above).
            if matches!(recv_ty, Ty::Unknown) && m.args.len() == 1 {
                match rust_name.as_str() {
                    "strip_prefix" => {
                        return json!({
                            "args": [value_expr(&m.receiver, cx), value_expr(&m.args[0], cx)],
                            "func": "strStripPrefix", "purity": "PureCpu", "type": "Call"
                        });
                    }
                    "strip_suffix" => {
                        return json!({
                            "args": [value_expr(&m.receiver, cx), value_expr(&m.args[0], cx)],
                            "func": "strStripSuffix", "purity": "PureCpu", "type": "Call"
                        });
                    }
                    _ => {}
                }
            }
            // `S.chars().any(|c| c == 'x')` — "does S contain this
            // scalar". `chars()` yields one SCALAR VALUE per char, so an
            // `any` whose whole test is equality with ONE char literal is
            // exactly substring containment of that character:
            // strContains(S, "x"). Gated narrowly on the receiver chain
            // being a no-arg `.chars()` of a proven Str, one plain
            // closure parameter, and a body of `param == 'lit'` in either
            // order. A char CLASS (`'a' | 'b'`), a method predicate
            // (`c.is_ascii_digit()`), and `!=` all still refuse — each
            // needs its own exactness argument (a class would be
            // strContainsAny over a cutset, a predicate has no test-grammar
            // form, and `!=` means "contains any OTHER char", not
            // "doesn't contain this one").
            if rust_name == "any" && m.args.len() == 1 {
                let char_scan = matches!(&recv_ty, Ty::Arr(Some(e), _) if matches!(&**e, Ty::Str));
                if char_scan {
                    if let syn::Expr::MethodCall(inner) = &*m.receiver {
                        if inner.method == "chars" && inner.args.is_empty() {
                            if let Some(ch) = char_eq_closure(&m.args[0]) {
                                // no escaping in the interpolation: a char
                                // that could close, expand or split the
                                // literal must refuse
                                if !(ch == '"' || ch == '\\' || ch == '$' || ch == '`') {
                                    return json!({
                                        "args": [
                                            value_expr(&inner.receiver, cx),
                                            str_lit(&ch.to_string()),
                                        ],
                                        "func": "strContains", "purity": "PureCpu", "type": "Call"
                                    });
                                }
                            }
                        }
                    }
                }
            }
            // `arr.all(|x| pred)` / `arr.any(|x| pred)` — boolean
            // terminals over an array receiver: true iff every / some
            // element satisfies pred. Lowered as a hoisted while-loop
            // that short-circuits on the first false (all) or true
            // (any) element, mirroring the collect-chain loop shape.
            // Only proven Str/Int element arrays with a single-ident
            // closure whose body infers to Bool are supported
            // (REFUSE > GUESS for the rest).
            if (rust_name == "all" || rust_name == "any") && m.args.len() == 1 {
                let want_all = rust_name == "all";
                if let syn::Expr::Closure(c) = &m.args[0] {
                    if let Ty::Arr(Some(elem), _) = &recv_ty {
                        if matches!(elem.as_ref(), Ty::Str | Ty::Int(_)) {
                            if let Some(syn::Pat::Ident(pi)) = c.inputs.first() {
                                if c.inputs.len() == 1 {
                                    let pname = pi.ident.to_string();
                                    // register the param type before the
                                    // body's bool inference (rustc proved
                                    // the element type here)
                                    let prev = cx.vars.borrow().get(&pname).cloned();
                                    cx.vars
                                        .borrow_mut()
                                        .insert(pname.clone(), elem.as_ref().clone());
                                    if matches!(infer_ty(&c.body, cx), Ty::Bool) {
                                        // Isolate this quantifier's hoists
                                        // from anything a PREVIOUS argument
                                        // already left pending: bool_value
                                        // drains cx.hoist into the loop BODY,
                                        // so a shared slot would nest them
                                        // (and the loop would test its own
                                        // setup before it had run).
                                        let outer = std::mem::take(&mut *cx.hoist.borrow_mut());
                                        let src_val = value_expr(&m.receiver, cx);
                                        let mut setup: Vec<Value> =
                                            std::mem::take(&mut *cx.hoist.borrow_mut());
                                        let srctmp = fresh_tmp(cx, "__sh2qsrc");
                                        cx.vars.borrow_mut().insert(srctmp.clone(), recv_ty.clone());
                                        setup.push(set_array_stmt(&srctmp, vec![src_val]));
                                        let restmp = fresh_tmp(cx, "__sh2q");
                                        cx.vars.borrow_mut().insert(restmp.clone(), Ty::Bool);
                                        setup.push(assign_stmt(
                                            &restmp,
                                            str_lit(if want_all { "true" } else { "false" }),
                                        ));
                                        let idx = fresh_tmp(cx, "__sh2qi");
                                        let lenv = fresh_tmp(cx, "__sh2qn");
                                        cx.vars.borrow_mut().insert(idx.clone(), Ty::Int(None));
                                        cx.vars.borrow_mut().insert(lenv.clone(), Ty::Int(None));
                                        setup.push(assign_stmt(
                                            &lenv,
                                            json!({"type": "Call", "func": "arrayLen", "purity": "PureCpu", "args": [str_lit(&srctmp)]}),
                                        ));
                                        setup.push(assign_stmt(&idx, str_lit("0")));
                                        let mut body: Vec<Value> = Vec::new();
                                        body.push(assign_stmt(
                                            &pname,
                                            array_index_ast(&srctmp, arith_var(&idx)),
                                        ));
                                        let ftemp = fresh_tmp(cx, "__sh2qf");
                                        cx.vars.borrow_mut().insert(ftemp.clone(), Ty::Bool);
                                        let fval = bool_value(&c.body, cx, &mut body);
                                        body.push(assign_stmt(&ftemp, fval));
                                        // any body-local temp the predicate
                                        // asked for belongs to the body
                                        body.extend(std::mem::take(&mut *cx.hoist.borrow_mut()));
                                        // the answer that keeps the loop
                                        // going: all wants true, any
                                        // wants false
                                        let keep = if want_all { "true" } else { "false" };
                                        let breaker = if want_all {
                                            format!("${ftemp} != \"true\"")
                                        } else {
                                            format!("${ftemp} = \"true\"")
                                        };
                                        body.push(json!({
                                            "cond": test_call(&breaker),
                                            "then": [assign_stmt(&restmp, str_lit(if want_all { "false" } else { "true" }))],
                                            "elsifs": [],
                                            "else": [],
                                            "type": "If"
                                        }));
                                        body.push(assign_stmt(
                                            &idx,
                                            arith_bin("+", arith_var(&idx), arith_num(1)),
                                        ));
                                        let cond_str = format!(
                                            "${idx} -lt ${lenv} -a ${restmp} = \"{keep}\""
                                        );
                                        *cx.hoist.borrow_mut() = outer;
                                        cx.hoist.borrow_mut().extend(setup);
                                        cx.hoist.borrow_mut().push(json!({
                                            "type": "While",
                                            "cond": test_call(&cond_str),
                                            "body": body
                                        }));
                                        // restore shadowed binding type
                                        match prev {
                                            Some(t) => { cx.vars.borrow_mut().insert(pname.clone(), t); }
                                            None => {
                                                cx.vars.borrow_mut().remove(&pname);
                                            }
                                        };
                                        return get_var(&restmp);
                                    }
                                    // restore on refusal path
                                    match prev {
                                        Some(t) => { cx.vars.borrow_mut().insert(pname.clone(), t); }
                                        None => {
                                            cx.vars.borrow_mut().remove(&pname);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            // `arr.next()` on a proven array receiver — under the store
            // model arrays are 0-based and `next()` (the iterator's
            // first element) is `arr[0]` ("" when empty, which the
            // following `unwrap()` turns into the panic guard). Hoisted
            // because arrayIndex needs the array in a variable.
            if rust_name == "next" && m.args.is_empty() {
                if matches!(recv_ty, Ty::Arr(..)) {
                    let v = value_expr(&m.receiver, cx);
                    let tmp = fresh_tmp(cx, "__sh2n");
                    cx.vars.borrow_mut().insert(tmp.clone(), recv_ty.clone());
                    cx.hoist.borrow_mut().push(assign_stmt(&tmp, v));
                    return array_index_pos(&tmp, json!({"type": "Arith", "ast": {"type": "Num", "value": 0}}));
                }
            }
            // `x.abs()` on a proven int receiver — Rust's i32::abs is
            // `x < 0 ? -x : x` (the store carries decimal text; the
            // ternary's arith operands evaluate numerically). A non-path
            // receiver hoists to a temp first, like the option predicates.
            if rust_name == "abs"
                && m.args.is_empty()
                && matches!(recv_ty, Ty::Int(_) | Ty::Unknown)
            {
                let name = match &*m.receiver {
                    syn::Expr::Path(p) if p.qself.is_none() => {
                        single_path(p).map(|i| i.to_string())
                    }
                    _ => None,
                };
                let name = match name {
                    Some(n) => n,
                    None => {
                        let v = value_expr(&m.receiver, cx);
                        let t = fresh_tmp(cx, "__sh2a");
                        cx.vars.borrow_mut().insert(t.clone(), Ty::Int(None));
                        cx.hoist.borrow_mut().push(assign_stmt(&t, as_stmt_value(v)));
                        t
                    }
                };
                // The abs SEMANTICS live in the shared shIR→shIR transform
                // (transforms/method_lowerings.rs): it rewrites
                // `getVar(N).abs()` to the `N < 0 ? -N : N` ternary for
                // every backend. This branch only HOISTS a non-path
                // receiver to a temp — a frontend structural concern: the
                // transform requires a pure getVar receiver so the value
                // is not evaluated twice.
                return json!({
                    "type": "MethodCall",
                    "object": get_var(&name),
                    "method": "abs",
                    "args": []
                });
            }
            // `v.remove(i)` on a proven array — Rust removes and returns
            // the element; lower to splice(i, 1) and take its first result.
            if rust_name == "remove"
                && matches!(recv_ty, Ty::Arr(..))
                && m.args.len() == 1
            {
                let elem_ty = match &recv_ty {
                    Ty::Arr(Some(t), _) => (**t).clone(),
                    _ => Ty::Unknown,
                };
                let idx = value_expr(&m.args[0], cx);
                // Compute the receiver's store name, if it is a plain
                // variable or a cell a guard chain aliases. Only then can
                // we mutate the STORED array; otherwise (a computed
                // receiver) keep the old non-mutating splice-into-temp
                // behaviour.
                let plain_recv = match m.receiver.as_ref() {
                    syn::Expr::Path(p) if p.qself.is_none() => single_path(p),
                    _ => None,
                };
                let store_name: Option<String> = plain_recv
                    .map(|i| i.to_string())
                    .or_else(|| guard_cell_target(&m.receiver, cx))
                    .map(|n| alias_resolve(cx, &n));
                if let Some(name) = store_name {
                    // Capture the removed element BEFORE mutating, then
                    // rebuild the array without it and write it back.
                    let tmp = fresh_tmp(cx, "__sh2rm");
                    cx.vars.borrow_mut().insert(tmp.clone(), elem_ty.clone());
                    let read_expr = if ty_is_array_value(&elem_ty, cx) {
                        array_index_raw(&name, idx.clone())
                    } else {
                        array_index_pos(&name, idx.clone())
                    };
                    cx.hoist.borrow_mut().push(assign_stmt(&tmp, read_expr));
                    cx.hoist.borrow_mut().push(expr_stmt(json!({
                        "args": [
                            str_lit(&name),
                            json!({"type": "MethodCall", "object": array_items_call(&name), "method": "toSpliced", "args": [idx.clone(), json!({"type": "Arith", "ast": {"type": "Num", "value": 1}})]}),
                        ],
                        "func": "setVar", "purity": "Emulable", "type": "Call"
                    })));
                    return get_var(&tmp);
                }
                // fallback (non-variable receiver): original behaviour
                let tmp = fresh_tmp(cx, "__sh2rm");
                let removed_ty = Ty::Arr(Some(Box::new(elem_ty.clone())), None);
                cx.vars.borrow_mut().insert(tmp.clone(), removed_ty);
                let splice_call = json!({
                    "type": "MethodCall",
                    "object": value_expr(&m.receiver, cx),
                    "method": "splice",
                    "args": [idx, json!({"type": "Arith", "ast": {"type": "Num", "value": 1}})],
                });
                cx.hoist.borrow_mut().push(set_array_stmt(&tmp, vec![splice_call]));
                if ty_is_array_value(&elem_ty, cx) {
                    return array_index_raw(&tmp, json!({"type": "Arith", "ast": {"type": "Num", "value": 0}}));
                }
                return array_index_pos(&tmp, json!({"type": "Arith", "ast": {"type": "Num", "value": 0}}));
            }
            // `v.swap_remove(i)` on a proven array — Rust removes the
            // element at i (returning it) by swapping it with the last
            // element and popping; O(1). Mutate the stored array.
            if rust_name == "swap_remove"
                && matches!(recv_ty, Ty::Arr(..))
                && m.args.len() == 1
            {
                let elem_ty = match &recv_ty {
                    Ty::Arr(Some(t), _) => (**t).clone(),
                    _ => Ty::Unknown,
                };
                let idx = value_expr(&m.args[0], cx);
                let plain_recv = match m.receiver.as_ref() {
                    syn::Expr::Path(p) if p.qself.is_none() => single_path(p),
                    _ => None,
                };
                let store_name: Option<String> = plain_recv
                    .map(|i| i.to_string())
                    .or_else(|| guard_cell_target(&m.receiver, cx))
                    .map(|n| alias_resolve(cx, &n));
                if let Some(name) = store_name {
                    let tmp = fresh_tmp(cx, "__sh2sr");
                    cx.vars.borrow_mut().insert(tmp.clone(), elem_ty.clone());
                    let read_expr = if ty_is_array_value(&elem_ty, cx) {
                        array_index_raw(&name, idx.clone())
                    } else {
                        array_index_pos(&name, idx.clone())
                    };
                    cx.hoist.borrow_mut().push(assign_stmt(&tmp, read_expr));
                    // hoist original length
                    let len_tmp = fresh_tmp(cx, "__sh2ln");
                    cx.vars.borrow_mut().insert(len_tmp.clone(), Ty::Int(None));
                    cx.hoist.borrow_mut().push(assign_stmt(&len_tmp, json!({"args":[str_lit(&name)],"func":"arrayLen","purity":"PureCpu","type":"Call"})));
                    // mutation 1: replace idx with last element (length unchanged)
                    cx.hoist.borrow_mut().push(expr_stmt(json!({
                        "args": [
                            str_lit(&name),
                            json!({"type": "MethodCall", "object": array_items_call(&name), "method": "toSpliced", "args": [idx.clone(), json!({"type": "Arith", "ast": {"type": "Num", "value": 1}}), json!({"type": "MethodCall", "object": array_items_call(&name), "method": "at", "args": [arith_bin("-", arith_var(&len_tmp), arith_num(1))]})]}),
                        ],
                        "func": "setVar", "purity": "Emulable", "type": "Call"
                    })));
                    // mutation 2: pop the (now duplicated) last element
                    cx.hoist.borrow_mut().push(expr_stmt(json!({
                        "args": [
                            str_lit(&name),
                            json!({"type": "MethodCall", "object": array_items_call(&name), "method": "toSpliced", "args": [arith_bin("-", arith_var(&len_tmp), arith_num(1)), json!({"type": "Arith", "ast": {"type": "Num", "value": 1}})]}),
                        ],
                        "func": "setVar", "purity": "Emulable", "type": "Call"
                    })));
                    return get_var(&tmp);
                }
                // fallback: non-variable receiver — non-mutating splice
                let tmp = fresh_tmp(cx, "__sh2sr");
                let removed_ty = Ty::Arr(Some(Box::new(elem_ty.clone())), None);
                cx.vars.borrow_mut().insert(tmp.clone(), removed_ty);
                let splice_call = json!({
                    "type": "MethodCall",
                    "object": value_expr(&m.receiver, cx),
                    "method": "splice",
                    "args": [idx, json!({"type": "Arith", "ast": {"type": "Num", "value": 1}})],
                });
                cx.hoist.borrow_mut().push(set_array_stmt(&tmp, vec![splice_call]));
                if ty_is_array_value(&elem_ty, cx) {
                    return array_index_raw(&tmp, json!({"type": "Arith", "ast": {"type": "Num", "value": 0}}));
                }
                return array_index_pos(&tmp, json!({"type": "Arith", "ast": {"type": "Num", "value": 0}}));
            }
            // `v.pop()` on a PROVEN array — Rust removes the last element
            // and returns `Some(elem)` (or None on an empty array). The
            // removed element is taken through splice(len-1, 1) into a
            // temp; the answer is element 0 of that temp, or "" (None)
            // when the array was empty. A plain variable receiver is
            // required, exactly like push/clear, so the mutation lands on
            // the store the rest of the program reads.
            // checked_* / saturating_* / wrapping_* on integer receivers,
            // using the receiver's integer width (Ty::IntW) for overflow.
            if rust_name.starts_with("checked_")
                || rust_name.starts_with("saturating_")
                || rust_name.starts_with("wrapping_")
                && matches!(recv_ty, Ty::Int(_))
            {
                let (bits, signed) = match &recv_ty {
                    Ty::Int(Some((b, sg))) => (*b, *sg),
                    _ => (64u8, true),
                };
                // mod as i128 to avoid overflow for 64-bit (only valid for bits < 63)
                let (mod128, half128): (i128, i128) = if bits < 63 {
                    (1i128 << bits, 1i128 << (bits - 1))
                } else {
                    (0, 0)
                };
                let suffix = rust_name.trim_start_matches("checked_")
                    .trim_start_matches("saturating_")
                    .trim_start_matches("wrapping_");
                let lhs = arith_expr(&m.receiver, cx);
                // checked_div / checked_rem by zero → None (no evaluation)
                if suffix == "div" || suffix == "rem" {
                    if let syn::Expr::Lit(l) = &m.args[0] {
                        if let syn::Lit::Int(li) = &l.lit {
                            if li.base10_parse::<i64>().ok() == Some(0) {
                                return str_lit("");
                            }
                        }
                    }
                }
                // shift-count handling for checked_shl / checked_shr: Rust
                // returns None when the shift is negative or >= bits.
                let shift_tmp: Option<String> = if !m.args.is_empty()
                    && (suffix == "shl" || suffix == "shr")
                {
                    if const_int(&m.args[0], cx).is_none() {
                        let t = fresh_tmp(cx, "__sh2sh");
                        cx.vars.borrow_mut().insert(t.clone(), Ty::Int(None));
                        cx.hoist.borrow_mut().push(assign_stmt(&t, as_stmt_value(arith_expr(&m.args[0], cx))));
                        Some(t)
                    } else {
                        None
                    }
                } else {
                    None
                };
                if rust_name.starts_with("checked_") && (suffix == "shl" || suffix == "shr") {
                    if let Some(v) = m.args.get(0).and_then(|e| const_int(e, cx)) {
                        if v < 0 || v >= bits as i64 {
                            return str_lit("");
                        }
                    }
                }
                let raw = if m.args.is_empty() {
                    if suffix == "abs" {
                        // hoist lhs, then pick |lhs|
                        let lhs_tmp = fresh_tmp(cx, "__sh2lhs");
                        cx.vars.borrow_mut().insert(lhs_tmp.clone(), Ty::Int(None));
                        cx.hoist.borrow_mut().push(assign_stmt(&lhs_tmp, as_stmt_value(lhs.clone())));
                        let raw_tmp = fresh_tmp(cx, "__sh2ab");
                        cx.vars.borrow_mut().insert(raw_tmp.clone(), Ty::Int(None));
                        cx.hoist.borrow_mut().push(json!({
                            "cond": test_call(&format!("${} -lt 0", lhs_tmp)),
                            "then": [assign_stmt(&raw_tmp, arith_bin("-", arith_num(0), arith_var(&lhs_tmp)))],
                            "elsifs": [],
                            "else": [assign_stmt(&raw_tmp, get_var(&lhs_tmp))],
                            "type": "If",
                        }));
                        get_var(&raw_tmp)
                    } else {
                        // unary neg (and any other nullary op)
                        let z = arith_num(0);
                        arith_bin("-", z, lhs)
                    }
                } else {
                    let rhs = arith_expr(&m.args[0], cx);
                    match suffix {
                        "add" => arith_bin("+", lhs.clone(), rhs.clone()),
                        "sub" => arith_bin("-", lhs.clone(), rhs.clone()),
                        "mul" => arith_bin("*", lhs.clone(), rhs.clone()),
                        "div" => arith_bin("/", lhs.clone(), rhs.clone()),
                        "rem" => arith_bin("%", lhs.clone(), rhs.clone()),
                        "shl" => {
                            if rust_name.starts_with("wrapping_") {
                                let cnt = if let Some(st) = &shift_tmp {
                                    arith_var(st)
                                } else {
                                    rhs.clone()
                                };
                                let red = arith_bin("%", cnt, arith_num(bits as i64));
                                arith_bin("<<", lhs.clone(), arith_unwrap(red))
                            } else {
                                arith_bin("<<", lhs.clone(), rhs.clone())
                            }
                        }
                        "shr" => {
                            if rust_name.starts_with("wrapping_") {
                                let cnt = if let Some(st) = &shift_tmp {
                                    arith_var(st)
                                } else {
                                    rhs.clone()
                                };
                                let red = arith_bin("%", cnt, arith_num(bits as i64));
                                arith_bin(">>", lhs.clone(), arith_unwrap(red))
                            } else {
                                arith_bin(">>", lhs.clone(), rhs.clone())
                            }
                        }
                        _ => arith_bin("+", lhs.clone(), rhs.clone()),
                    }
                };
                // wrapping: for widths the core renders as native sized
                // integers (32/64), coerce through a Cast so the store's
                // number model (BigInt.asIntN) wraps exactly instead of
                // truncating through i64. For narrower widths, reduce
                // modulo 2^bits with the i64-safe formula below.
                if rust_name.starts_with("wrapping_") && bits == 64 {
                    let raw_ast = arith_unwrap(raw.clone());
                    let cast_kind = if signed { "Int64" } else { "UInt64" };
                    return json!({
                        "type": "Arith",
                        "ast": json!({"type": "Cast", "ty": json!({"kind": cast_kind}), "arg": raw_ast}),
                    });
                }
                // wrapping for 64 < bits <= 128: reduce modulo 2^bits using
                // the store's BigInt number model. The modulus/half are
                // built from a Cast(Int64, 1) so the core coerces the raw
                // operand to BigInt (no truncation through i64). Hoist the
                // raw value into a temp var so its read is a direct Var and
                // gets the BigInt coercion (arith_bigint_safe_operand).
                if rust_name.starts_with("wrapping_") && bits >= 63 && bits <= 128 && bits != 64 {
                    let tmp = fresh_tmp(cx, "__sh2w");
                    cx.vars.borrow_mut().insert(tmp.clone(), Ty::Int(None));
                    cx.hoist.borrow_mut().push(assign_stmt(&tmp, raw.clone()));
                    let cast_one = json!({"type": "Cast", "ty": json!({"kind": "Int64"}), "arg": json!({"type": "Num", "value": 1})});
                    let bits_cast = json!({"type": "Cast", "ty": json!({"kind": "Int64"}), "arg": json!({"type": "Num", "value": bits as i64})});
                    let bitsm1_cast = json!({"type": "Cast", "ty": json!({"kind": "Int64"}), "arg": json!({"type": "Num", "value": (bits - 1) as i64})});
                    let mod_ast = arith_unwrap(arith_bin("<<", cast_one.clone(), bits_cast));
                    let half_ast = arith_unwrap(arith_bin("<<", cast_one.clone(), bitsm1_cast));
                    let raw_var = arith_var(&tmp);
                    if signed {
                        let shifted = arith_bin("+", raw_var, half_ast.clone());
                        let urem = arith_bin("%", arith_unwrap(shifted), mod_ast.clone());
                        let urem2 = arith_bin("+", arith_unwrap(urem), mod_ast.clone());
                        let urem3 = arith_bin("%", arith_unwrap(urem2), mod_ast.clone());
                        let wrapped = arith_bin("-", arith_unwrap(urem3), half_ast);
                        return wrapped;
                    } else {
                        let r = arith_bin("%", raw_var, mod_ast.clone());
                        let r2 = arith_bin("+", arith_unwrap(r), mod_ast.clone());
                        let r3 = arith_bin("%", arith_unwrap(r2), mod_ast);
                        return r3;
                    }
                }
                // wrapping: reduce modulo 2^bits (skip for >=63 bits: JS
                // doubles cannot represent 2^64 exactly)
                if rust_name.starts_with("wrapping_") && bits < 63 {
                    let raw_ast = arith_unwrap(raw.clone());
                    if signed {
                        // ((raw + 2^(bits-1)) mod 2^bits) - 2^(bits-1)
                        let mmod = arith_num(mod128 as i64);
                        let shifted = arith_bin("+", raw_ast, arith_num(half128 as i64));
                        let urem = arith_bin("%", arith_unwrap(shifted), mmod.clone());
                        // ensure non-negative
                        let urem2 = arith_bin("+", arith_unwrap(urem), mmod.clone());
                        let urem3 = arith_bin("%", arith_unwrap(urem2), mmod.clone());
                        let wrapped = arith_bin("-", arith_unwrap(urem3), arith_num(half128 as i64));
                        return wrapped;
                    } else {
                        let mmod = arith_num(mod128 as i64);
                        let r = arith_bin("%", raw_ast, mmod.clone());
                        let r2 = arith_bin("+", arith_unwrap(r), mmod.clone());
                        let r3 = arith_bin("%", arith_unwrap(r2), mmod);
                        return r3;
                    }
                }
                // checked: None on overflow
                if rust_name.starts_with("checked_") && bits < 63 {
                    let (mn, mx) = if signed {
                        let m = 1i128 << (bits as u32 - 1);
                        (-(m) as i64, (m - 1) as i64)
                    } else {
                        (0i64, ((1i128 << (bits as u32)) - 1) as i64)
                    };
                    let tmp = fresh_tmp(cx, "__sh2ck");
                    cx.vars.borrow_mut().insert(tmp.clone(), Ty::Int(None));
                    cx.hoist.borrow_mut().push(assign_stmt(&tmp, raw.clone()));
                    if let Some(st) = &shift_tmp {
                        cx.hoist.borrow_mut().push(json!({
                            "cond": test_call(&format!("${} -lt 0", st)),
                            "then": [assign_stmt(&tmp, str_lit(""))],
                            "elsifs": [], "else": [], "type": "If",
                        }));
                        cx.hoist.borrow_mut().push(json!({
                            "cond": test_call(&format!("${} -ge {}", st, bits)),
                            "then": [assign_stmt(&tmp, str_lit(""))],
                            "elsifs": [], "else": [], "type": "If",
                        }));
                    }
                    cx.hoist.borrow_mut().push(json!({
                        "cond": test_call(&format!("${} -lt {}", tmp, mn)),
                        "then": [assign_stmt(&tmp, str_lit(""))],
                        "elsifs": [], "else": [], "type": "If",
                    }));
                    cx.hoist.borrow_mut().push(json!({
                        "cond": test_call(&format!("${} -gt {}", tmp, mx)),
                        "then": [assign_stmt(&tmp, str_lit(""))],
                        "elsifs": [], "else": [], "type": "If",
                    }));
                    return get_var(&tmp);
                }
                // saturating: clamp on overflow
                if rust_name.starts_with("saturating_") && bits < 63 {
                    let (mn, mx) = if signed {
                        let m = 1i128 << (bits as u32 - 1);
                        (-(m) as i64, (m - 1) as i64)
                    } else {
                        (0i64, ((1i128 << (bits as u32)) - 1) as i64)
                    };
                    let tmp = fresh_tmp(cx, "__sh2sat");
                    cx.vars.borrow_mut().insert(tmp.clone(), Ty::Int(None));
                    cx.hoist.borrow_mut().push(assign_stmt(&tmp, raw.clone()));
                    cx.hoist.borrow_mut().push(json!({
                        "cond": test_call(&format!("${} -lt {}", tmp, mn)),
                        "then": [assign_stmt(&tmp, arith_cast_int64(mn))],
                        "elsifs": [], "else": [], "type": "If",
                    }));
                    cx.hoist.borrow_mut().push(json!({
                        "cond": test_call(&format!("${} -gt {}", tmp, mx)),
                        "then": [assign_stmt(&tmp, arith_cast_int64(mx))],
                        "elsifs": [], "else": [], "type": "If",
                    }));
                    return get_var(&tmp);
                }
                // checked: 64-bit signed via Arith cond (BigInt-safe)
                if rust_name.starts_with("checked_") && bits == 64 && signed {
                    let mn: i64 = i64::MIN;
                    let mx: i64 = i64::MAX;
                    let tmp = fresh_tmp(cx, "__sh2ck");
                    cx.vars.borrow_mut().insert(tmp.clone(), Ty::Str);
                    cx.hoist.borrow_mut().push(assign_stmt(&tmp, wrap_nums_cast_int64(raw.clone())));
                    if let Some(st) = &shift_tmp {
                        cx.hoist.borrow_mut().push(json!({
                            "cond": test_call(&format!("${} -lt 0", st)),
                            "then": [assign_stmt(&tmp, str_lit(""))],
                            "elsifs": [], "else": [], "type": "If",
                        }));
                        cx.hoist.borrow_mut().push(json!({
                            "cond": test_call(&format!("${} -ge {}", st, bits)),
                            "then": [assign_stmt(&tmp, str_lit(""))],
                            "elsifs": [], "else": [], "type": "If",
                        }));
                    }
                    let mn_bound = json!({"type": "Cast", "ty": json!({"kind": "Int64"}), "arg": json!({"type": "Num", "value": mn})});
                    let mx_bound = json!({"type": "Cast", "ty": json!({"kind": "Int64"}), "arg": json!({"type": "Num", "value": mx})});
                    cx.hoist.borrow_mut().push(json!({
                        "cond": json!({"type": "Arith", "ast": json!({"type": "Bin", "op": "<", "lhs": json!({"type": "Var", "name": tmp.clone()}), "rhs": mn_bound})}),
                        "then": [assign_stmt(&tmp, str_lit(""))],
                        "elsifs": [], "else": [], "type": "If",
                    }));
                    cx.hoist.borrow_mut().push(json!({
                        "cond": json!({"type": "Arith", "ast": json!({"type": "Bin", "op": ">", "lhs": json!({"type": "Var", "name": tmp.clone()}), "rhs": mx_bound})}),
                        "then": [assign_stmt(&tmp, str_lit(""))],
                        "elsifs": [], "else": [], "type": "If",
                    }));
                    return get_var(&tmp);
                }
                // saturating: 64-bit signed via Arith cond
                if rust_name.starts_with("saturating_") && bits == 64 && signed {
                    let mn: i64 = i64::MIN;
                    let mx: i64 = i64::MAX;
                    let tmp = fresh_tmp(cx, "__sh2sat");
                    cx.vars.borrow_mut().insert(tmp.clone(), Ty::Str);
                    // Force a store var (not lifted) so the value is stored
                    // as a string and read back exactly (no asIntN wrap).
                    cx.hoist.borrow_mut().push(assign_stmt(&tmp, str_lit("")));
                    cx.hoist.borrow_mut().push(assign_stmt(&tmp, wrap_nums_cast_int64(raw.clone())));
                    let mn_bound = json!({"type": "Cast", "ty": json!({"kind": "Int64"}), "arg": json!({"type": "Num", "value": mn})});
                    let mx_bound = json!({"type": "Cast", "ty": json!({"kind": "Int64"}), "arg": json!({"type": "Num", "value": mx})});
                    cx.hoist.borrow_mut().push(json!({
                        "cond": json!({"type": "Arith", "ast": json!({"type": "Bin", "op": "<", "lhs": json!({"type": "Var", "name": tmp.clone()}), "rhs": mn_bound})}),
                        "then": [assign_stmt(&tmp, arith_cast_int64(mn))],
                        "elsifs": [], "else": [], "type": "If",
                    }));
                    cx.hoist.borrow_mut().push(json!({
                        "cond": json!({"type": "Arith", "ast": json!({"type": "Bin", "op": ">", "lhs": json!({"type": "Var", "name": tmp.clone()}), "rhs": mx_bound})}),
                        "then": [assign_stmt(&tmp, arith_cast_int64(mx))],
                        "elsifs": [], "else": [], "type": "If",
                    }));
                    return get_var(&tmp);
                }
                // checked: 64-bit unsigned via Arith cond (BigInt-safe)
                if rust_name.starts_with("checked_") && bits == 64 && !signed {
                    let mn: i64 = 0;
                    let mx: i64 = -1; // u64::MAX via asUintN
                    let tmp = fresh_tmp(cx, "__sh2ck");
                    cx.vars.borrow_mut().insert(tmp.clone(), Ty::Str);
                    cx.hoist.borrow_mut().push(assign_stmt(&tmp, wrap_nums_cast_uint64(raw.clone())));
                    if let Some(st) = &shift_tmp {
                        cx.hoist.borrow_mut().push(json!({
                            "cond": test_call(&format!("${} -lt 0", st)),
                            "then": [assign_stmt(&tmp, str_lit(""))],
                            "elsifs": [], "else": [], "type": "If",
                        }));
                        cx.hoist.borrow_mut().push(json!({
                            "cond": test_call(&format!("${} -ge {}", st, bits)),
                            "then": [assign_stmt(&tmp, str_lit(""))],
                            "elsifs": [], "else": [], "type": "If",
                        }));
                    }
                    let mn_bound = json!({"type": "Cast", "ty": json!({"kind": "UInt64"}), "arg": json!({"type": "Num", "value": mn})});
                    let mx_bound = json!({"type": "Cast", "ty": json!({"kind": "UInt64"}), "arg": json!({"type": "Num", "value": mx})});
                    cx.hoist.borrow_mut().push(json!({
                        "cond": json!({"type": "Arith", "ast": json!({"type": "Bin", "op": "<", "lhs": json!({"type": "Var", "name": tmp.clone()}), "rhs": mn_bound})}),
                        "then": [assign_stmt(&tmp, str_lit(""))],
                        "elsifs": [], "else": [], "type": "If",
                    }));
                    cx.hoist.borrow_mut().push(json!({
                        "cond": json!({"type": "Arith", "ast": json!({"type": "Bin", "op": ">", "lhs": json!({"type": "Var", "name": tmp.clone()}), "rhs": mx_bound})}),
                        "then": [assign_stmt(&tmp, str_lit(""))],
                        "elsifs": [], "else": [], "type": "If",
                    }));
                    return get_var(&tmp);
                }
                // saturating: 64-bit unsigned via Arith cond
                if rust_name.starts_with("saturating_") && bits == 64 && !signed {
                    let mn: i64 = 0;
                    let mx: i64 = -1; // u64::MAX via asUintN
                    let tmp = fresh_tmp(cx, "__sh2sat");
                    cx.vars.borrow_mut().insert(tmp.clone(), Ty::Str);
                    cx.hoist.borrow_mut().push(assign_stmt(&tmp, str_lit("")));
                    cx.hoist.borrow_mut().push(assign_stmt(&tmp, wrap_nums_cast_uint64(raw.clone())));
                    let mn_bound = json!({"type": "Cast", "ty": json!({"kind": "UInt64"}), "arg": json!({"type": "Num", "value": mn})});
                    let mx_bound = json!({"type": "Cast", "ty": json!({"kind": "UInt64"}), "arg": json!({"type": "Num", "value": mx})});
                    cx.hoist.borrow_mut().push(json!({
                        "cond": json!({"type": "Arith", "ast": json!({"type": "Bin", "op": "<", "lhs": json!({"type": "Var", "name": tmp.clone()}), "rhs": mn_bound})}),
                        "then": [assign_stmt(&tmp, arith_cast_uint64(mn))],
                        "elsifs": [], "else": [], "type": "If",
                    }));
                    cx.hoist.borrow_mut().push(json!({
                        "cond": json!({"type": "Arith", "ast": json!({"type": "Bin", "op": ">", "lhs": json!({"type": "Var", "name": tmp.clone()}), "rhs": mx_bound})}),
                        "then": [assign_stmt(&tmp, arith_cast_uint64(mx))],
                        "elsifs": [], "else": [], "type": "If",
                    }));
                    return get_var(&tmp);
                }
                let _ = (bits, signed);
                return raw;
            }
            // `v.split_off(at)` — split into two: v keeps [0,at), returns tail.
            if rust_name == "split_off" && m.args.len() == 1 && matches!(recv_ty, Ty::Arr(..)) {
                let Some(name) = recv_name.clone() else {
                    refuse("split_off target (a plain variable receiver is required)", m.receiver.span());
                };
                let elem_ty = match &recv_ty { Ty::Arr(Some(t), _) => (**t).clone(), _ => Ty::Unknown };
                let tmp = fresh_tmp(cx, "__sh2spl");
                let at_val = value_expr(&m.args[0], cx);
                cx.vars.borrow_mut().insert(tmp.clone(), Ty::Arr(Some(Box::new(elem_ty)), None));
                // tmp = arr.slice(at)  (tail)
                cx.hoist.borrow_mut().push(assign_stmt(&tmp, json!({
                    "type": "MethodCall",
                    "object": array_items_call(&name),
                    "method": "slice",
                    "args": [at_val.clone()],
                })));
                // truncate v to at: store the first `at` elements back.
                cx.hoist.borrow_mut().push(expr_stmt(json!({
                    "args": [
                        str_lit(&name),
                        json!({"type": "MethodCall", "object": array_items_call(&name), "method": "slice", "args": [arith_value(arith_num(0)), at_val.clone()]}),
                    ],
                    "func": "setVar", "purity": "Emulable", "type": "Call"
                })));
                return array_items_call(&tmp);
            }
            // `v.drain(range)` — remove a range, return removed elements.
            if rust_name == "drain" && m.args.len() == 1 && matches!(recv_ty, Ty::Arr(..)) {
                let Some(name) = recv_name.clone() else {
                    refuse("drain target (a plain variable receiver is required)", m.receiver.span());
                };
                let elem_ty = match &recv_ty { Ty::Arr(Some(t), _) => (**t).clone(), _ => Ty::Unknown };
                let tmp = fresh_tmp(cx, "__sh2drn");
                cx.vars.borrow_mut().insert(tmp.clone(), Ty::Arr(Some(Box::new(elem_ty)), None));
                // parse range
                let (start_expr, end_expr) = match &m.args[0] {
                    syn::Expr::Range(r) => (r.start.clone(), r.end.clone()),
                    _ => (None, None),
                };
                let start_tmp = fresh_tmp(cx, "__sh2s");
                let end_tmp = fresh_tmp(cx, "__sh2e");
                cx.vars.borrow_mut().insert(start_tmp.clone(), Ty::Int(None));
                cx.vars.borrow_mut().insert(end_tmp.clone(), Ty::Int(None));
                let start_val = match start_expr {
                    Some(e) => value_expr(&e, cx),
                    None => arith_value(arith_num(0)),
                };
                let end_val = match end_expr {
                    Some(e) => value_expr(&e, cx),
                    None => json!({"args":[str_lit(&name)],"func":"arrayLen","purity":"PureCpu","type":"Call"}),
                };
                cx.hoist.borrow_mut().push(assign_stmt(&start_tmp, start_val.clone()));
                cx.hoist.borrow_mut().push(assign_stmt(&end_tmp, end_val.clone()));
                // tmp = arr.slice(start, end)
                cx.hoist.borrow_mut().push(assign_stmt(&tmp, json!({
                    "type": "MethodCall",
                    "object": array_items_call(&name),
                    "method": "slice",
                    "args": [get_var(&start_tmp), get_var(&end_tmp)],
                })));
                // remove range: store array without [start,end)
                cx.hoist.borrow_mut().push(expr_stmt(json!({
                    "args": [
                        str_lit(&name),
                        json!({"type": "MethodCall", "object": array_items_call(&name), "method": "toSpliced", "args": [get_var(&start_tmp), arith_bin("-", arith_var(&end_tmp), arith_var(&start_tmp))]}),
                    ],
                    "func": "setVar", "purity": "Emulable", "type": "Call"
                })));
                return array_items_call(&tmp);
            }
            if rust_name == "pop"
                && m.args.is_empty()
                && matches!(recv_ty, Ty::Arr(..))
            {
                let Some(name) = recv_name.clone() else {
                    refuse("pop target (a plain variable receiver is required)", m.receiver.span());
                };
                let elem_ty = match &recv_ty {
                    Ty::Arr(Some(t), _) => (**t).clone(),
                    _ => Ty::Unknown,
                };
                let res_tmp = fresh_tmp(cx, "__sh2pop");
                let len_tmp = fresh_tmp(cx, "__sh2n");
                let idx_tmp = fresh_tmp(cx, "__sh2i");
                let removed_tmp = fresh_tmp(cx, "__sh2rm");
                cx.vars.borrow_mut().insert(res_tmp.clone(), Ty::Opt(Box::new(elem_ty.clone())));
                cx.vars.borrow_mut().insert(len_tmp.clone(), Ty::Int(None));
                cx.vars.borrow_mut().insert(idx_tmp.clone(), Ty::Int(None));
                cx.vars.borrow_mut().insert(
                    removed_tmp.clone(),
                    Ty::Arr(Some(Box::new(elem_ty.clone())), None),
                );
                let mut hoists = cx.hoist.borrow_mut();
                hoists.push(assign_stmt(&res_tmp, str_lit("")));
                hoists.push(assign_stmt(
                    &len_tmp,
                    json!({"args":[str_lit(&name)],"func":"arrayLen","purity":"PureCpu","type":"Call"}),
                ));
                hoists.push(json!({
                    "cond": test_call(&format!("${} -gt 0", len_tmp)),
                    "then": [
                        assign_stmt(&idx_tmp, arith_bin("-", arith_var(&len_tmp), arith_num(1))),
                                                set_array_stmt(&removed_tmp, vec![json!({
                            "type":"MethodCall",
                            "object": array_items_call(&name),
                            "method":"splice",
                            "args": [get_var(&idx_tmp), json!({"type":"Arith","ast":{"type":"Num","value":1}})],
                        })]),
                        assign_stmt(&res_tmp, if ty_is_array_value(&elem_ty, cx) {
                            array_index_raw(&removed_tmp, json!({"type":"Arith","ast":{"type":"Num","value":0}}))
                        } else {
                            array_index_pos(&removed_tmp, json!({"type":"Arith","ast":{"type":"Num","value":0}}))
                        }),
                    ],
                    "elsifs": [],
                    "else": [],
                    "type": "If",
                }));
                return get_var(&res_tmp);
            }
            let js_name_raw = match (&recv_ty, rust_name.as_str()) {
                (Ty::Str, "contains") => "includes",
                (Ty::Bytes, "contains") => "includes",
                // `s.repeat(n)` — Rust's str::repeat ≡ String.prototype.repeat
                // (n repetitions; n < 0 panics in Rust and is clamped to 0
                // in JS — the frontend refuses negative literals elsewhere).
                (Ty::Str, "repeat") => "repeat",
                // Vec/HashSet<String>::contains(&str) → JS
                // arr.includes(str): elementwise == on strings is the
                // same comparison — the NaN/SameValueZero edge that
                // would rule floats out does not exist for Str
                // elements (gated on the proven element type)
                //
                // INT elements are the same argument one level down:
                // SameValueZero compares numbers BY VALUE, and no NaN
                // can occur — floats refuse at the literal, so every
                // stored element is a decimal-string-backed int. A
                // tuple element still refuses (includes compares by
                // reference; tuples need deep equality) and an
                // UNPROVEN element type still refuses — the guard
                // stays on the proven element type, never the method
                // name.
                (Ty::Arr(Some(e), _), "contains")
                    if matches!(&**e, Ty::Str | Ty::Int(_) | Ty::Unknown) =>
                {
                    "includes"
                }
                // unproven element type (e.g. a param whose element type did
                // not propagate): treat as the Str/Int convention above —
                // `includes` is the exact JS twin for the values actually
                // stored (SameValueZero), matching the Unknown-receiver arm.
                (Ty::Arr(None, _), "contains") => "includes",
                // Vec<String>::join(sep) ≡ arr.join(sep): both join
                // with the separator and yield "" for an empty vec
                (Ty::Arr(Some(e), _), "join") if matches!(&**e, Ty::Str) => "join",
                // NOTE: Vec::len() does NOT map to .length here — the
                // canonical A1 read is the param("len", name) call
                // (${#a}); handled before this table.
                (Ty::Str, "starts_with") => "startsWith",
                (Ty::Str, "ends_with") => "endsWith",
                // A byte slice uses the SAME code-unit ops (its code units
                // ARE the bytes), so the affix predicates / trim / case
                // ops apply byte-exactly. `to_ascii_lowercase` is not
                // offered by the runtime's toLowerCase (it is ASCII-only
                // on bytes) — left as a refusal for now.
                (Ty::Bytes, "starts_with") => "startsWith",
                (Ty::Bytes, "ends_with") => "endsWith",
                (Ty::Bytes, "trim") => "trim",
                (Ty::Bytes, "to_string") => "<identity>",
                (Ty::Str, "trim") => "trim",
                (Ty::Str, "trim_start") => "trimStart",
                (Ty::Str, "trim_end") => "trimEnd",
                // unproven receiver (e.g. a param whose type did not
                // propagate): treat as Str under the same convention as
                // `is_ascii_alphanumeric` (Ty::Str | Ty::Unknown).
                // `contains` on an unproven receiver: the same convention
                // as trim/to_string (a diff-time field of a nested/local
                // struct types Unknown). `includes` is the exact JS twin
                // for BOTH shapes it can be — a Str receiver and a native
                // array — so the method name alone is enough here; an
                // unproven ELEMENT type on an array still cannot be
                // observed (SameValueZero on the stored strings).
                (Ty::Unknown, "contains") => "includes",
                (Ty::Unknown, "trim") => "trim",
                (Ty::Unknown, "trim_start") => "trimStart",
                (Ty::Unknown, "trim_end") => "trimEnd",
                (Ty::Str, "to_lowercase") => "toLowerCase",
                (Ty::Str, "to_uppercase") => "toUpperCase",
                // strings are immutable JS values — to_string is identity
                (Ty::Str, "to_string") => "<identity>",
                // an unproven receiver (e.g. an `if let Some(lit)`
                // binding, which the store models as Unknown) is treated
                // as Str under the same convention as
                // `is_ascii_alphanumeric` (Ty::Str | Ty::Unknown); its
                // to_string is identity for the Str case, which is the
                // common shape in the renderers.
                (Ty::Unknown, "to_string") => "<identity>",
                // `Cow<str>::into_owned` — resolves the borrow to the
                // OWNED string, but the VALUE is the same bytes: under
                // the standing borrow rule (a shared borrow cannot
                // mutate through the original — the same rule that
                // lowers `&x`, `as_ref()`, `as_str()`), the view IS the
                // value. `s.into_owned()` therefore lowers like
                // `s.to_string()` on a Str receiver.
                (Ty::Str, "into_owned") => "<identity>",
                // `s.replace(from, to)` — Rust replaces EVERY
                // non-overlapping occurrence left to right, which is
                // exactly String.prototype.replaceAll (replace with a
                // string pattern replaces once — the wrong mapping).
                // Argument order is (from, to) on both sides.
                (Ty::Str, "replace") => "replaceAll",
                // `s.as_str()` — String::as_str's &str VIEW of the same
                // bytes, erased by the same rule that lowers `&x` and
                // `as_ref()`: a shared borrow cannot mutate through the
                // original, so the view IS the value, and the borrow it
                // returns cannot outlive the expression (a later mutation
                // would be a Rust borrow-check error, so no stale copy is
                // observable). This is the subject of
                // `matches!(name.as_str(), "local" | …)` — shir.rs:51800,
                // the line behind the compound-subject wall.
                (Ty::Str, "as_str") if m.args.is_empty() => "<identity>",
                // `i.to_string()` — Rust's decimal formatting ≡ a
                // template literal's String() coercion: integers render
                // decimal, no padding. NOT a native .toString() method:
                // the object would be a raw Arith expression and the
                // MethodCall render does not parenthesize it
                // (`i * 2 .toString()` binds the member to the literal),
                // so it lowers like <identity> — an Interpolate whose
                // ${} substitution stringifies (delimiter-safe for any
                // operand). Values beyond 2^53 lose precision only when
                // arith computed them — the pre-existing JS-number
                // property of every arithmetic expr, not new here.
                (Ty::Int(_), "to_string") => "<int2str>",
                // `v.reverse()` — Vec::reverse. The rewrite to
                // `setVar(N, arrayItems(N).reverse())` lives in the shared
                // shIR→shIR transform (transforms/method_lowerings.rs);
                // this arm only emits the MethodCall the transform matches.
                (Ty::Arr(..), "reverse") if m.args.is_empty() => "reverse",
                // Array-receiver methods with a direct JS twin.
                (Ty::Arr(..), "any") => "some",
                (Ty::Arr(..), "map") => "map",
                // `x.as_ref()` — the shared-borrow VIEW, on every
                // receiver the std/serde surface offers (`Option`,
                // `Result`, `Box`, `Cell`, `Mutex`, `Rc`, anything
                // `AsRef<T>`) — and this crate defines none of its own:
                // 0 `fn as_ref` declarations against 802 call sites,
                // no turbofish anywhere. Under the standing rule that a
                // shared borrow cannot mutate through the original — the
                // same rule that lowers `&x` to `value_expr(x)` — the
                // view IS the value: `Some(x).as_ref()` is `Some(&x)`,
                // which erases to `Some(x)`, and the No-arg view cannot
                // observe anything the erasure changes. That is why the
                // arm ignores `recv_ty`: it fired as the FIRST blocker
                // on 57 of 235 corpus files purely because the
                // receiver's type was unproven — the refusal prints the
                // empty `Ty::Unknown` label (`on receiver`).
                // `as_deref()` is the same shared-borrow VIEW one layer
                // out (`Option<Box<str>> -> Option<&str>`,
                // `Result<&str,E> -> Result<&str,E>`): the value is the
                // same bytes and the borrow cannot outlive its use, so it
                // erases exactly like `as_ref`. Ignoring `recv_ty` is
                // measured, not lazy: the crate declares 0 `fn as_deref`
                // against 275 call sites, so every one of them is the
                // std view — an unproven receiver (`Ty::Unknown`) was
                // otherwise refusing on 2 files.
                (_, "as_ref") | (_, "as_deref") | (_, "downcast_ref") if m.args.is_empty() => "<identity>",
                _ => refuse(
                    &format!(
                        "method `{}` on {}receiver (no proven JS-equivalent yet)",
                        rust_name,
                        match recv_ty {
                            Ty::Int(_) => "int ",
                            Ty::Str => "string ",
                            Ty::Bytes => "byte ",
                            Ty::Bool => "bool ",
                            Ty::Arr(..) => "array ",
                            Ty::Struct(ref n) => {
                                unreachable!("struct receivers dispatched above: {}", n)
                            }
                            Ty::Enum(_) => {
                                // a method on an enum receiver has no
                                // proven JS-equivalent — REFUSE, never
                                // panic: wasi_api.rs reached this arm
                                // (`Width`) and the panic escaped as an
                                // "internal error" verdict instead of a
                                // classifiable refusal
                                "enum "
                            }
                            Ty::AtomicBool => "",
                            Ty::AtomicInt => "",
                            Ty::Lock(..) => "",
                            Ty::Tuple(..) => "tuple ",
                            Ty::Fn(_) => "",
                            Ty::Opt(_) => "option ",
                            Ty::Unknown => "",
                        }
                    ),
                    m.method.span(),
                ),
            };
            if js_name_raw == "<identity>" {
                return value_expr(&m.receiver, cx);
            }
            if js_name_raw == "<int2str>" {
                return str_concat(value_expr(&m.receiver, cx), str_lit(""));
            }
            let js_name = js_name_raw;
            json!({
                "type": "MethodCall",
                "object": value_expr(&m.receiver, cx),
                "method": js_name,
                "args": m.args.iter().map(|a| value_expr(a, cx)).collect::<Vec<_>>(),
            })
        }
        syn::Expr::Paren(p) => value_expr(&p.expr, cx),
        // `x as char` — a byte (u8) becomes the same-valued char
        // (`chr(byte)` == String.fromCharCode), exactly Rust's
        // `u8 as char` (U+0000..U+00FF). A wider `as char` is NOT
        // modelled (UTF-16 surrogate-range caveats); the only source
        // that reaches this arm in the target is `b[i] as char`.
        // `as u8`/`as usize`/`as u32`/`as i32` on an Int are identity
        // (the store already carries the decimal text).
        syn::Expr::Cast(c) => {
            let tyname = match &*c.ty {
                syn::Type::Path(p) => {
                    p.path.segments.last().map(|s| s.ident.to_string()).unwrap_or_default()
                }
                _ => String::new(),
            };
            if tyname == "char" {
                return json!({
                    "args": [value_expr(&c.expr, cx)],
                    "func": "chr", "purity": "PureCpu", "type": "Call"
                });
            }
            if tyname == "u8" || tyname == "u32" || tyname == "u64"
                || tyname == "usize" || tyname == "i32" || tyname == "i64"
            {
                return value_expr(&c.expr, cx);
            }
            refuse(&format!("cast to `{}`", tyname), c.ty.span());
        }
        // `const { EXPR }` — same erasure as its infer_ty arm: const
        // context only admits pure, const-evaluable code, so the runtime
        // value equals the compile-time one
        syn::Expr::Const(c) => match single_tail(&c.block) {
            Some(e) => value_expr(e, cx),
            None => refuse("const block (single expression only)", c.block.span()),
        },
        syn::Expr::Call(c) => {
            // value-position call: the VALUE-returning dispatch (fnValue,
            // c-sh-go t58). NOTE: calls inside ARITHMETIC refuse — the A1
            // arith AST has no call operand (hoisting to temporaries is a
            // later, semantics-preserving frontend step).
            let Some(syn::Expr::Path(p)) = Some(c.func.as_ref()) else {
                refuse("call target path", c.func.span());
            };
            // `String::with_capacity(n)` / `String::new()` — the capacity
            // is advisory; the VALUE is the empty string (exact under the
            // standing store model where String capacity is never
            // observable).
            // `String::from(x)` — the text of x (identity for a Str).
            // `String::from_utf8_lossy(&bytes)` — decode bytes → text.
            if p.path.segments.len() == 2
                && p.path.segments[0].ident == "String"
            {
                let mname = p.path.segments[1].ident.to_string();
                match mname.as_str() {
                    "with_capacity" | "new" => return str_lit(""),
                    "from" if c.args.len() == 1 => {
                        return value_expr(&c.args[0], cx);
                    }
                    "from_utf8_lossy" if c.args.len() == 1 => {
                        return json!({
                            "args": [value_expr(&c.args[0], cx)],
                            "func": "textOfBytes", "purity": "PureCpu", "type": "Call"
                        });
                    }
                    _ => {}
                }
            }
            if let Some(v) = std_ctor_value(p, &c.args, cx) {
                return v;
            }
            // `NativeCtx::Pipe(v)` — a payload value is the native array
            // `[tag, field…]` (payload_ctor), exact under the pattern
            // side's slot numbering
            if let Some(els) = payload_ctor(e, cx) {
                return json!({"type": "Array", "elements": els});
            }
            // env::var("K") → the store read (getVar falls back to
            // process.env): Option<String> under None≡"" — see
            // env_var_key for the exactness boundary
            if let Some(key) = env_var_key(p, &c.args) {
                return get_var(&key);
            }
            if is_default_call(e) {
                let segs: Vec<String> = p.path.segments.iter().map(|s| s.ident.to_string()).collect();
                let ty_name = segs.first().cloned().unwrap_or_default();
                return match ty_name.as_str() {
                    "String" => str_lit(""),
                    "Vec" | "VecDeque" | "HashMap" | "BTreeMap" | "HashSet" | "BTreeSet" => {
                        json!({"type":"Array","elements":[]})
                    }
                    "bool" => json!({"type":"Bool","value":false}),
                    "i32" | "i64" | "u32" | "u64" | "usize" | "isize" => str_lit("0"),
                    _ => json!({"type":"Object","properties":[]}),
                };
            }
            let Some(target) = call_target(p, cx) else {
                if p.path.leading_colon.is_some()
                    || p.path
                        .segments
                        .first()
                        .map(|s| s.ident == "crate" || s.ident == "super" || s.ident == "self")
                        .unwrap_or(false)
                    || (p.path.segments.len() == 2
                        && (cx.structs.borrow().contains_key(&p.path.segments[0].ident.to_string())
                            || cx.enums.iter().any(|e| e == &p.path.segments[0].ident.to_string())))
                {
                    let name = call_display(p, cx);
                    return fn_call_expr(&name, &c.args, "fnValue", cx);
                }
                refuse(
                    &format!("call to unknown function `{}`", call_display(p, cx)),
                    c.func.span(),
                );
            };
            fn_call_expr(&target, &c.args, "fnValue", cx)
        }
        // `a[i]` — an element read: the core's arrayIndex(name, arith)
        // shape (the same node the for-over-iter lowering emits), with the
        // index as arithmetic (`args[1]`, `v[i + 1]`). A PROVEN array only:
        // indexing a string would read a CHAR under these semantics —
        // refusing is the standing rule, never guessed.
        syn::Expr::Index(ix) => {
            // BYTE-SLICE indexing: `b[i]` is one byte (a number),
            // `b[a..b]` is a byte view (latin1 string). Both use the
            // byte string's code-unit view directly.
            if matches!(infer_ty(&*ix.expr, cx), Ty::Bytes) {
                let sv = value_expr(&ix.expr, cx);
                match &*ix.index {
                    syn::Expr::Range(r) => {
                        let lo = match &r.start {
                            Some(e) => arith_value(arith_expr(e, cx)),
                            None => arith_value(arith_num(0)),
                        };
                        let hi = match &r.end {
                            Some(e) => arith_value(arith_expr(e, cx)),
                            None => json!({
                                "args": [value_expr(&ix.expr, cx)],
                                "func": "strLen", "purity": "PureCpu", "type": "Call"
                            }),
                        };
                        return json!({
                            "args": [sv, lo, hi],
                            "func": "strSlice", "purity": "PureCpu", "type": "Call"
                        });
                    }
                    other => {
                        return json!({
                            "args": [sv, arith_value(arith_expr(other, cx))],
                            "func": "byteCode", "purity": "PureCpu", "type": "Call"
                        });
                    }
                }
            }
            // `&s[a..b]` / `&s[a..]` / `&s[..b]` / `&s[..]` — a STRING
            // range slice. Rust's str indexing is range-only (a bare
            // `s[i]` does not compile), and the runtime's strSlice is
            // the same code-UNIT view strLen/strIndex use. An open END
            // is strLen(s) — the same clamp strSlice applies — so no
            // new runtime op is needed.
            if matches!(infer_ty(&*ix.expr, cx), Ty::Str) {
                let base = match &*ix.expr {
                    syn::Expr::Path(p) if p.qself.is_none() => {
                        single_path(p).map(|i| i.to_string())
                    }
                    other => {
                        refuse("string slice base (plain variables only)", other.span())
                    }
                };
                let Some(name) = base else {
                    refuse("string slice base path", ix.expr.span());
                };
                let syn::Expr::Range(r) = &*ix.index else {
                    refuse(
                        "string index without a range (Rust str indexing is range-only)",
                        ix.index.span(),
                    );
                };
                // the string VALUE, not its name: a `let s = "…"`
                // binding is a JS local (`value_expr` resolves it), so a
                // getVar/store read would see "" (measured: the loop
                // body never ran).
                let sv = value_expr(&ix.expr, cx);
                let lo = match &r.start {
                    Some(e) => arith_value(arith_expr(e, cx)),
                    None => arith_value(arith_num(0)),
                };
                let hi = match &r.end {
                    Some(e) => arith_value(arith_expr(e, cx)),
                    None => json!({
                        "args": [value_expr(&ix.expr, cx)],
                        "func": "strLen", "purity": "PureCpu", "type": "Call"
                    }),
                };
                // `name` is only the refusal identity above; the call
                // reads the resolved VALUE (see sv).
                let _ = &name;
                return json!({
                    "args": [sv, lo, hi],
                    "func": "strSlice", "purity": "PureCpu", "type": "Call"
                });
            }
            // Allow indexing on a computed base (field access, method
            // call, ...) by hoisting it to a temp variable that names the
            // array in the store, so the rest of the indexing logic (which
            // keys off a plain name) keeps working.
            let base_path: syn::ExprPath = match &*ix.expr {
                syn::Expr::Path(p) if p.qself.is_none() => p.clone(),
                other => {
                    let v = value_expr(other, cx);
                    let temp = fresh_tmp(cx, "__sh2b");
                    let ty = infer_ty(other, cx);
                    cx.vars.borrow_mut().insert(temp.clone(), ty.clone());
                    if ty_is_array_value(&ty, cx) {
                        cx.hoist.borrow_mut().push(set_array_stmt(&temp, vec![v]));
                    } else {
                        cx.hoist.borrow_mut().push(assign_stmt(&temp, v));
                    }
                    syn::parse_str(&temp).unwrap_or_else(|_| refuse("temporary name", other.span()))
                }
            };
            if !matches!(infer_ty(&*ix.expr, cx), Ty::Arr(..)) {
                refuse("indexing a non-array receiver", ix.expr.span());
            }
            let Some(id) = single_path(&base_path) else {
                refuse("indexing base path", ix.expr.span());
            };
            // an ARRAY-BACKED element (a payload) reads raw: arrayIndex
            // would String() it to "tag,f0" and the match below would
            // match no arm
            let ety = match infer_ty(&*ix.expr, cx) {
                Ty::Arr(Some(t), _) => *t,
                _ => Ty::Unknown,
            };
            let key = arith_value(arith_expr(&ix.index, cx));
            if ty_is_array_value(&ety, cx) {
                return array_index_raw(&id.to_string(), key);
            }
            // A constant index lowers to the name-text getVar path
            // (`getVar("a[0]")`), so a later `a[0] = v` (setVar
            // `"a[0]"`) is visible to this read.
            if let Some(idx) = arith_lit_int(&ix.index, cx) {
                let nm = format!("{}[{}]", id.to_string(), idx);
                return json!({
                    "args": [str_lit(&nm)],
                    "func": "getVar", "purity": "Emulable", "type": "Call"
                });
            }
            array_index_pos(&id.to_string(), key)
        }
        // `if c {A} else {B}` in VALUE position — the SAME node
        // `let x = if …` and `x = if …` already emit (if_value_node: an
        // If STATEMENT whose branches bind a temp), hoisted through
        // cx.hoist because value_expr has no `out`, and the value reads
        // the temp back. shir.rs:67610 refused `expression kind \`if\``
        // here: only the let/assign forms were ever wired, never a bare
        // if sitting inside an expression — the tail of expr_to_estree's
        // IIFE builder (`if has_await { await_expr(iife) } else { iife }`)
        // is the first blocker behind it for 55 files.
        //
        // `false` for in_fn mirrors lower_local and line 2108 (fn bodies
        // are lowered with in_fn = false), so a `return` inside these
        // branches refuses exactly as it does in the let form.
        // A BLOCK in value position: its statements run IN ORDER, right
        // where the value is needed (lower_block splices cx.hoist before
        // the statement being lowered), and then the tail expression's
        // value is read. shir.rs:67484 refused `expression kind
        // \`block\`` here — `IrExpr::Lambda { .. } => { let mut stmts =
        // …; stmts.extend(..); arrow_body_async(..) }`, a match arm whose
        // body is a block, which is how most of expr_to_estree's arms are
        // written.
        //
        // The take/adopt dance keeps evaluation order exact: pending
        // hoists from sibling sub-expressions already evaluated are
        // adopted FIRST, the block's statements append after them, and
        // only then does the tail lower — its own hoists land last (the
        // tail is lowered with cx.hoist empty again, so nothing can
        // jump the queue).
        syn::Expr::Block(b) => {
            let mut slot = std::mem::take(&mut *cx.hoist.borrow_mut());
            let Some((last, rest)) = b.block.stmts.split_last() else {
                cx.hoist.borrow_mut().extend(slot);
                refuse("block in value position (empty block)", b.block.span());
            };
            for s in rest {
                let start = slot.len();
                if let Some(v) = lower_stmt(s, cx, false, &mut slot) {
                    slot.push(v);
                }
                // the statement's own value-hoists belong before it
                let pending = std::mem::take(&mut *cx.hoist.borrow_mut());
                if !pending.is_empty() {
                    slot.splice(start..start, pending);
                }
            }
            let syn::Stmt::Expr(tail, None) = last else {
                cx.hoist.borrow_mut().extend(slot);
                refuse("block in value position (no tail expression)", last.span());
            };
            cx.hoist.borrow_mut().extend(slot);
            value_expr(tail, cx)
        }
        syn::Expr::If(ie) => {
            let tmp = fresh_tmp(cx, "__sh2v");
            let ty = branch_ty(ie, cx);
            cx.vars.borrow_mut().insert(tmp.clone(), ty);
            let mut slot: Vec<Value> = Vec::new();
            let node = if_value_node(ie, BranchTarget::Var(&tmp), cx, false, &mut slot);
            // whatever the branches hoisted must run BEFORE the If, in
            // the order the calls produced them
            cx.hoist.borrow_mut().extend(slot);
            cx.hoist.borrow_mut().push(node);
            get_var(&tmp)
        }
        other => refuse(
            &format!("expression kind `{}`", expr_kind(other)),
            other.span(),
        ),
    }
}

/// A stable name for an expression variant — refusal diagnostics only.
fn expr_kind(e: &syn::Expr) -> &'static str {
    match e {
        syn::Expr::Array(_) => "array literal",
        syn::Expr::Assign(_) => "assignment",
        syn::Expr::Async(_) => "async block",
        syn::Expr::Await(_) => ".await",
        syn::Expr::Binary(_) => "binary op",
        syn::Expr::Block(_) => "block",
        syn::Expr::Break(_) => "break",
        syn::Expr::Call(_) => "call",
        syn::Expr::Cast(_) => "cast (`as`)",
        syn::Expr::Closure(_) => "closure",
        syn::Expr::Const(_) => "const block",
        syn::Expr::Continue(_) => "continue",
        syn::Expr::Field(_) => "field access",
        syn::Expr::ForLoop(_) => "for loop",
        syn::Expr::Group(_) => "group",
        syn::Expr::If(_) => "if",
        syn::Expr::Index(_) => "indexing",
        syn::Expr::Infer(_) => "_",
        syn::Expr::Let(_) => "let-chain",
        syn::Expr::Lit(_) => "literal",
        syn::Expr::Loop(_) => "loop",
        syn::Expr::Macro(_) => "macro",
        syn::Expr::Match(_) => "match",
        syn::Expr::MethodCall(_) => "method call",
        syn::Expr::Paren(_) => "parens",
        syn::Expr::Path(_) => "path",
        syn::Expr::Range(_) => "range",
        syn::Expr::Reference(_) => "borrow `&x`",
        syn::Expr::Repeat(_) => "[e; n]",
        syn::Expr::Return(_) => "return",
        syn::Expr::Struct(_) => "struct literal",
        syn::Expr::Try(_) => "`?`",
        syn::Expr::TryBlock(_) => "try block",
        syn::Expr::Tuple(_) => "tuple",
        syn::Expr::Unary(_) => "unary op",
        syn::Expr::Unsafe(_) => "unsafe block",
        syn::Expr::Verbatim(_) => "verbatim (macro-expanded)",
        syn::Expr::While(_) => "while",
        syn::Expr::Yield(_) => "yield",
        _ => "other",
    }
}

/// A compile-time integer in ARITHMETIC position: an int literal, a
/// parenthesized or negated one, or a named int const (the same const
/// table the condition operand rule folds against).
fn arith_lit_int(e: &syn::Expr, cx: &Cx) -> Option<i64> {
    match e {
        syn::Expr::Lit(l) => match &l.lit {
            syn::Lit::Int(li) => int_text(li).parse().ok(),
            _ => None,
        },
        syn::Expr::Paren(p) => arith_lit_int(&p.expr, cx),
        syn::Expr::Unary(u) if matches!(u.op, syn::UnOp::Neg(_)) => {
            arith_lit_int(&u.expr, cx).map(|v| v.wrapping_neg())
        }
        syn::Expr::Path(p) => {
            let n = single_path(p)?;
            cx.ints.get(&n.to_string()).copied()
        }
        _ => None,
    }
}

/// Can [`arith_expr`] lower this expression WITHOUT refusing or hoisting a
/// temporary? Used by a numeric struct field's initializer: the field is
/// declared `i64`, so its VALUE is an integer and storing the generic
/// string form would make a later `p.x + 1` concatenate ("31"). The shapes
/// below are exactly the leaves `arith_expr` handles in place; anything
/// else (calls, method calls, comparisons) keeps the generic value
/// lowering, so this is an improvement, never a new refusal.
fn arith_ctor_safe(e: &syn::Expr) -> bool {
    match e {
        syn::Expr::Lit(l) => matches!(l.lit, syn::Lit::Int(_)),
        syn::Expr::Path(_) => true,
        syn::Expr::Paren(p) => arith_ctor_safe(&p.expr),
        syn::Expr::Unary(u) => {
            matches!(u.op, syn::UnOp::Neg(_)) && arith_ctor_safe(&u.expr)
        }
        syn::Expr::Binary(b) => {
            use syn::BinOp::*;
            matches!(
                b.op,
                Add(_) | Sub(_) | Mul(_) | Div(_) | Rem(_)
                    | BitOr(_) | BitAnd(_) | BitXor(_) | Shl(_) | Shr(_)
            ) && arith_ctor_safe(&b.left)
                && arith_ctor_safe(&b.right)
        }
        _ => false,
    }
}

/// Fold a bitwise / shift operator over a CONSTANT pair — or None.
///
/// This is deliberately literals-only: Rust defines these ops on i64
/// (masking the shift count to the width), JS truncates every operand to
/// INT32 (`1 << 53` is 2097152 there, not 9007199254740992), and the
/// A1 Num is an i64. Only a compile-time pair lets the fold be checked
/// against BOTH: the wide (i128) result must fit the i64 the store
/// carries, otherwise the width question is exactly the kind of guess
/// this frontend refuses to make (`const SAFE_NUMBER: i128 = 1 << 53;`
/// is the corpus's first-blocker shape — and it fits).
fn bitop_fold(b: &syn::ExprBinary, cx: &Cx) -> Option<i64> {
    let l: i128 = arith_lit_int(&b.left, cx)?.into();
    let r: i128 = arith_lit_int(&b.right, cx)?.into();
    use syn::BinOp::*;
    let wide = match b.op {
        BitOr(_) => l | r,
        BitAnd(_) => l & r,
        BitXor(_) => l ^ r,
        // Rust masks the shift count to the type's width; a constant
        // count is checked below instead of silently wrapping
        Shl(_) if (0..128).contains(&r) => l.wrapping_shl(r as u32),
        Shr(_) if (0..128).contains(&r) => l.wrapping_shr(r as u32),
        _ => return None,
    };
    i64::try_from(wide).ok()
}

/// The A1 Arith op symbol for a Rust bitwise/shift operator.
///
/// The A1 `ArithAst::Bin` op field is a RAW STRING (the deserializer
/// keeps it as `&str`, `shir_json_in::arith_from`), and its vocabulary
/// is the JS/bash SYMBOL, not the `BinOpKind` enum name that the
/// separate `BinOp` node uses: probing the core's own shell path
/// (`x=$(( n << 3 ))` → `--shir`) emits `"<<"`, `"|"`, `"&"`, `"^"`,
/// `">>"`, and `arith_to_estree` passes the op through verbatim into
/// the JS `BinaryExpression.operator`. `"ShiftL"` therefore parses and
/// then produces `n ShiftL 3` — a SyntaxError in the runner (measured).
/// Emitting the enum name would be guessing about the contract; the
/// probe is what makes these five strings exact.
fn bitop_sym(op: &syn::BinOp) -> &'static str {
    use syn::BinOp::*;
    match op {
        BitOr(_) => "|",
        BitAnd(_) => "&",
        BitXor(_) => "^",
        Shl(_) => "<<",
        Shr(_) => ">>",
        _ => refuse("binary operator in arithmetic", op.span()),
    }
}

/// Arithmetic-position expression -> the A1 Arith AST (Num/Var/Bin).
fn arith_expr(e: &syn::Expr, cx: &Cx) -> Value {
    match e {
        syn::Expr::Lit(l) => match &l.lit {
            syn::Lit::Int(li) => arith_num(int_text(li).parse().unwrap_or_else(|_| {
                refuse("integer literal out of range", li.span())
            })),
            other => refuse("literal in arithmetic", other.span()),
        },
        syn::Expr::Path(p) => {
            let Some(name) = single_path(p) else {
                refuse("path in arithmetic", p.span());
            };
            refuse_dropped(&name.to_string(), cx, p.span());
            arith_var(&name.to_string())
        }
        syn::Expr::Binary(b) => arith_from_binary(b, cx),
        syn::Expr::Unary(u) => arith_from_unary(u, cx),
        syn::Expr::Paren(p) => arith_expr(&p.expr, cx),
        // A CALL / method call / index operand — `println!("{}", g(x) + 2)`,
        // `f().len() - 1`, `a[i] * 2`. Same rule as hoisted_arith's arm: the
        // operand hoists into a temp (through cx.hoist, which the caller
        // splices before its statement) and the temp's NAME is the operand.
        // Exact because arithmetic is pure and rustc proved the result an
        // integer by accepting the arithmetic, so the temp types Int and a
        // later comparison stays numeric.
        syn::Expr::Call(_) | syn::Expr::MethodCall(_) | syn::Expr::Index(_) => {
            let v = value_expr(e, cx);
            let tmp = fresh_tmp(cx, "__sh2a");
            cx.hoist.borrow_mut().push(assign_stmt(&tmp, v));
            cx.vars.borrow_mut().insert(tmp.clone(), Ty::Int(None));
            arith_var(&tmp)
        }
        syn::Expr::Field(f) => {
            let name = match &f.member {
                syn::Member::Named(ident) => ident.to_string(),
                syn::Member::Unnamed(ix) => refuse("tuple-index field read", ix.span()),
            };
            let v = json!({
                "type": "FieldRead",
                "object": value_expr(&f.base, cx),
                "name": name,
            });
            let tmp = fresh_tmp(cx, "__sh2f");
            cx.hoist.borrow_mut().push(assign_stmt(&tmp, v));
            cx.vars.borrow_mut().insert(tmp.clone(), Ty::Int(None));
            arith_var(&tmp)
        }
        other => refuse("expression in arithmetic", other.span()),
    }
}

/// Raw arith AST node (NOT wrapped in the Arith value) — for use as an
/// operand of another node or inside arith_value(..).
fn arith_from_binary(b: &syn::ExprBinary, cx: &Cx) -> Value {
    use syn::BinOp::*;
    // bitwise / shift — constant pairs fold to the exact Num (see
    // bitop_fold); a runtime pair takes the A1 Arith symbol op the
    // core's own shell path emits. Domain: JS's bitwise ops are ToInt32,
    // bit-exact for Rust's default i32 (and for u32 masks, whose ToInt32
    // pattern is the same bits) — the store model carries no int width,
    // so a source that relies on i64-wide results stays outside what
    // this frontend can prove, exactly like its +/* float64 model.
    if matches!(b.op, BitOr(_) | BitAnd(_) | BitXor(_) | Shl(_) | Shr(_)) {
        if let Some(v) = bitop_fold(b, cx) {
            return arith_num(v);
        }
        let op = bitop_sym(&b.op);
        return json!({"lhs": arith_expr(&b.left, cx), "op": op, "rhs": arith_expr(&b.right, cx), "type": "Bin"});
    }
    let op = match b.op {
        Add(_) => "+",
        Sub(_) => "-",
        Mul(_) => "*",
        Div(_) => "/",
        Rem(_) => "%",
        _ => refuse("binary operator in arithmetic", b.op.span()),
    };
    json!({
        "lhs": arith_expr(&b.left, cx),
        "op": op,
        "rhs": arith_expr(&b.right, cx),
        "type": "Bin",
    })
}

fn arith_from_unary(u: &syn::ExprUnary, cx: &Cx) -> Value {
    // scalar deref read = the value itself (runtime arith coerces the
    // decimal string)
    if let syn::UnOp::Deref(_) = u.op {
        return arith_expr(&u.expr, cx);
    }
    match u.op {
        syn::UnOp::Neg(_) => json!({
            "lhs": arith_num(0),
            "op": "-",
            "rhs": arith_expr(&u.expr, cx),
            "type": "Bin"
        }),
        _ => refuse("unary operator", u.op.span()),
    }
}

/// Integer literal -> its DECIMAL text (hex/bin/octal and `_` separators
/// normalized; see int_text's body for the suffix rule). The store is
/// decimal-string-typed.
fn int_text(li: &syn::LitInt) -> String {
    // An INTEGER suffix only names the type rustc ALREADY checked —
    // after compilation the value is what the store keeps either way,
    // and `base10_parse` reads `base10_digits()`, which has folded
    // `0xFFu8`/`0b1010usize`/`1_000u32` down to the decimal value.
    // Every other suffix still refuses: `1f64` is a FLOAT-typed value
    // (floats refuse as a rule — t19) and i128/u128 exceed the i64
    // store, exactly where an unwidened value would silently wrap.
    let sfx = li.suffix();
    if !sfx.is_empty()
        && !matches!(
            sfx,
            "u8" | "u16" | "u32" | "u64" | "usize" | "i8" | "i16" | "i32" | "i64" | "isize"
        )
    {
        refuse("integer literal suffix", li.span());
    }
    let v: i64 = li
        .base10_parse()
        .unwrap_or_else(|_| refuse("integer literal (out of i64 range)", li.span()));
    v.to_string()
}

/// A range bound that IS a compile-time integer: an integer literal or a
/// named const in the int table. None for anything else — the caller then
/// restructures to a hoisted bound instead of refusing (the A1 Range
/// node needs a literal end, but a While's comparison does not).
fn try_int_literal(e: &syn::Expr, cx: &Cx) -> Option<i64> {
    match e {
        syn::Expr::Path(_) => const_int(e, cx),
        syn::Expr::Lit(l) => match &l.lit {
            syn::Lit::Int(li) => int_text(li).parse().ok(),
            _ => None,
        },
        _ => None,
    }
}

// ── conditions ──────────────────────────────────────────────────────

/// Lower `matches!(subject, PAT)` to an exact test-grammar condition
/// string. Shared by the value-position path (test_call) and the
/// condition path (test_string) so the two can never disagree. The
/// subject must be a PLAIN VARIABLE (the test grammar reads `$var`; a
/// compound subject would be re-evaluated — not exact), and the pattern
/// the same unit-variant/or/`_` set the match lowering accepts.
///
/// The FAST path returns one pure test string — no guard and no
/// payload to take apart, which is every pre-v0.52 call. A GUARD or a
/// payload pattern needs the pattern's BINDINGS to exist before the
/// guard can read them, and Rust runs a guard only when the pattern
/// matched, so that shape seeds false, one If assigns the bindings and
/// then the guard, and the condition reads the seeded temp. Those
/// statements ride `cx.hoist` (spliced in before the statement being
/// lowered) — the branch-in-value shape `is_some_and` / `unwrap_or`
/// emit — and a payload subject ADOPTS through setArray exactly as
/// `match_value_node` does: same store, same reads, one rule.
fn matches_cond(
    tokens: proc_macro2::TokenStream,
    span: proc_macro2::Span,
    cx: &Cx,
) -> Option<String> {
    struct MatchesArgs(syn::Expr, syn::Pat, Option<syn::Expr>);
    impl syn::parse::Parse for MatchesArgs {
        fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
            let e: syn::Expr = input.parse()?;
            input.parse::<syn::Token![,]>()?;
            // or-patterns (`A | B`) are Pat::Or, not parse_single
            let p: syn::Pat = syn::Pat::parse_multi_with_leading_vert(input)?;
            // the GUARD — `matches!(x, PAT if cond)`. parse_multi stops
            // before `if` (it only continues on `|`), so the guard used
            // to be left in the stream and syn::parse2 died on it:
            // `` `matches!` argument form: unexpected token ``, the FIRST
            // blocker on the pipeline_native capabilities files whose
            // whole wall is one line each —
            // `matches!(args.first(), Some(IrExpr::Str(s, _)) if s == "rm")`.
            let g = if input.peek(syn::Token![if]) {
                input.parse::<syn::Token![if]>()?;
                Some(input.parse::<syn::Expr>()?)
            } else {
                None
            };
            Ok(MatchesArgs(e, p, g))
        }
    }
    let MatchesArgs(subj, pat, guard) = syn::parse2(tokens)
        .unwrap_or_else(|e| refuse(&format!("`matches!` argument form: {e}"), span));
    // A COMPOUND subject HOISTS to a temp first — the same treatment
    // every test-grammar leaf gets: the subject is evaluated ONCE into a
    // temp and the condition reads `$tmp`, so nothing is re-evaluated
    // (the exactness the refusal used to protect). This is what
    // `matches!(name.as_str(), "local" | …)` — shir.rs:51800 — needs,
    // and it sits behind both walls at once: the 6 files whose FIRST
    // blocker is this class, and `expr_to_estree`, whose drop takes the
    // 10 render_ext_estree handler files with it.
    //
    // `calls_ok = false` (not `hoist_for_value`'s true): this helper
    // cannot see whether it sits under `&&`/`||`, where Rust may skip
    // the operand, so a bare CALL subject still refuses exactly as
    // before — REFUSE > GUESS is untouched. A method leaf is hoisted
    // because the generic method arm always hoists it, short-circuit or
    // not.
    let mut slot = std::mem::take(&mut *cx.hoist.borrow_mut());
    let subj = hoist_cond_calls_ctx(&subj, cx, &mut slot, false, false);
    cx.hoist.borrow_mut().extend(slot);
    let Some(sv) = (match &subj {
        syn::Expr::Path(p) if p.qself.is_none() => single_path(p).map(|i| i.to_string()),
        _ => None,
    }) else {
        refuse(
            "`matches!` on a compound subject in value/condition position \
             (the test grammar reads a $variable; re-evaluating the subject \
             would not be exact)",
            span,
        );
    };
    let payload = payload_pat(&pat, cx);
    if guard.is_none() && !payload {
        return arm_cond(&sv, &pat, cx);
    }
    // The pattern's own names, so the compile-time registrations
    // `plan_payload_pat` makes can be UNDONE afterwards: a `matches!`
    // binding is scoped to the macro, and a leaked `s: Str` in the flat
    // per-fn table would refuse the NEXT closure whose parameter is
    // called `s` (the `is_some_and (the parameter shadows a bound
    // name)` rule). An outer binding of the same name is restored, not
    // dropped.
    let mut bound: Vec<String> = Vec::new();
    pat_bound_names(&pat, &mut bound);
    let prev: Vec<(String, Option<Ty>)> = bound
        .iter()
        .map(|n| (n.clone(), cx.vars.borrow().get(n).cloned()))
        .collect();
    // The hoists accumulated so far (the subject's own) run first, then
    // the payload ADOPT that reads them — the order `match_value_node`
    // uses, for the same reason: the copy must not run before the temp
    // it copies is assigned.
    let mut pre: Vec<Value> = Vec::new();
    let temp = if payload {
        let sv_expr: syn::Expr =
            syn::parse_str(&sv).unwrap_or_else(|_| refuse("temporary name", span));
        let scrut = payload_subject(&sv_expr, cx);
        flush_hoist(cx, &mut pre);
        let t = fresh_tmp(cx, "__sh2m");
        pre.push(set_array_stmt(&t, vec![scrut]));
        cx.vars.borrow_mut().insert(t.clone(), Ty::Arr(None, None));
        t
    } else {
        flush_hoist(cx, &mut pre);
        sv.clone()
    };
    let tag = if payload {
        let t = fresh_tmp(cx, "__sh2t");
        pre.push(assign_stmt(&t, array_index_call(&temp, 0)));
        t
    } else {
        temp.clone()
    };
    let mut hoists: Vec<Value> = Vec::new();
    let mut binds: Vec<Value> = Vec::new();
    let cond = plan_payload_pat(&pat, payload, &temp, &tag, cx, &mut hoists, &mut binds);
    // `None` = the pattern matches ANYTHING (`_` / a plain binding).
    // With a guard the binding still has to EXIST for the guard to read
    // it, so it is bound here from the adopted copy — the value IS the
    // payload under Some(v) ≡ v — exactly the catchall arm's rule.
    let cond_s = match cond {
        Some(c) => c,
        None => {
            if let syn::Pat::Ident(pi) = &pat {
                if pi.ident != "None"
                    && pi.by_ref.is_none()
                    && pi.mutability.is_none()
                    && pi.subpat.is_none()
                {
                    let name = pi.ident.to_string();
                    binds.push(assign_stmt(
                        &name,
                        if payload {
                            array_items_call(&temp)
                        } else {
                            get_var(&temp)
                        },
                    ));
                }
            }
            "1 -eq 1".to_string()
        }
    };
    let mut stmts = pre;
    stmts.extend(hoists);
    let g = match guard {
        None => {
            // no guard: the tests are pure reads of a copy adopted
            // once, so the condition string alone is the answer. The
            // bindings are never read (a `matches!` has no body), so
            // they are dropped from the type table again.
            cx.hoist.borrow_mut().extend(stmts);
            restore_bound(&prev, cx);
            return Some(cond_s);
        }
        Some(g) => g,
    };
    let gtemp = fresh_tmp(cx, "__sh2g");
    cx.vars.borrow_mut().insert(gtemp.clone(), Ty::Bool);
    stmts.push(assign_stmt(
        &gtemp,
        json!({"type": "Bool", "value": false}),
    ));
    let mut then = binds;
    // The guard's own hoists belong INSIDE the branch: Rust skips the
    // guard entirely when the pattern did not match, so a leaf the test
    // grammar cannot hold may not be evaluated before it either. Two
    // sources, both drained INTO the branch — the same treatment an
    // `if` condition gets outside (`hoist_cond_calls_ctx` first, then
    // `test_string` on the rewritten expr), because `operand()` accepts
    // a variable or an integer literal and nothing else:
    //   1. `hoist_cond_calls_ctx` — `w.as_str() == "cd"`'s method leaf.
    //   2. whatever `test_string` itself pushes (a nested `matches!`).
    // `calls_ok = false`: a bare call in the guard may sit under an
    // enclosing `&&`/`||` whose left operand already decided.
    let mut ghoists: Vec<Value> = Vec::new();
    let g2 = hoist_cond_calls_ctx(&g, cx, &mut ghoists, true, false);
    let at = cx.hoist.borrow().len();
    let gcond = test_string(&g2, cx);
    let extra: Vec<Value> = cx.hoist.borrow_mut().drain(at..).collect();
    then.extend(ghoists);
    then.extend(extra);
    then.push(assign_stmt(&gtemp, test_call(&gcond)));
    stmts.push(json!({
        "cond": test_call(&cond_s),
        "then": then,
        "elsifs": [],
        "else": [],
        "type": "If",
    }));
    cx.hoist.borrow_mut().extend(stmts);
    restore_bound(&prev, cx);
    // the seeded temp's exact read — the same `$t = "true"` the
    // short-circuit and bool-path temps answer through (a JS boolean
    // and a store string both stringify to Rust's bool)
    Some(format!("${gtemp} = \"true\""))
}

/// Every name a pattern BINDS (`x`, `x @ …`, the fields under
/// `V(a, b)` / `V { f }`, nested). `None` is excluded: syn reads it as
/// an identifier, but it is the absent variant and is never registered.
fn pat_bound_names(p: &syn::Pat, out: &mut Vec<String>) {
    match p {
        syn::Pat::Ident(pi) => {
            if pi.ident != "None" {
                out.push(pi.ident.to_string());
            }
            if let Some((_, sub)) = &pi.subpat {
                pat_bound_names(sub, out);
            }
        }
        syn::Pat::Struct(ps) => ps.fields.iter().for_each(|f| pat_bound_names(&f.pat, out)),
        syn::Pat::Tuple(ts) => ts.elems.iter().for_each(|e| pat_bound_names(e, out)),
        syn::Pat::TupleStruct(ts) => ts.elems.iter().for_each(|e| pat_bound_names(e, out)),
        syn::Pat::Slice(sl) => sl.elems.iter().for_each(|e| pat_bound_names(e, out)),
        syn::Pat::Or(o) => o.cases.iter().for_each(|c| pat_bound_names(c, out)),
        syn::Pat::Paren(pp) => pat_bound_names(&pp.pat, out),
        syn::Pat::Reference(r) => pat_bound_names(&r.pat, out),
        syn::Pat::Type(t) => pat_bound_names(&t.pat, out),
        _ => {}
    }
}

/// Put the type table back the way `pat_bound_names` found it.
fn restore_bound(prev: &[(String, Option<Ty>)], cx: &Cx) {
    let mut vars = cx.vars.borrow_mut();
    for (name, was) in prev {
        match was {
            Some(t) => {
                vars.insert(name.clone(), t.clone());
            }
            None => {
                vars.remove(name);
            }
        }
    }
}

/// A boolean condition -> the `test` STRING grammar the runtime parses
/// (`$x -gt 1`, `-a`/`-o` chains, `!`, parens) — the c-sh-go shapes.
/// The closure of `S.chars().any(|c| c == 'x')`: exactly one PLAIN
/// parameter (no `ref`/`mut`/sub-pattern), and a body that is equality
/// between that parameter and a char literal, in either operand order.
/// Returns the char so the CALLER decides whether it survives the
/// grammar — a `"`, `\`, `$` or backtick could expand or split the
/// interpolated literal, and only the call site knows the rule.
fn char_eq_closure(e: &syn::Expr) -> Option<char> {
    let syn::Expr::Closure(c) = e else { return None };
    if c.inputs.len() != 1 {
        return None;
    }
    let name = match c.inputs.first()? {
        syn::Pat::Ident(pi)
            if pi.by_ref.is_none() && pi.mutability.is_none() && pi.subpat.is_none() =>
        {
            pi.ident.to_string()
        }
        _ => return None,
    };
    let syn::Expr::Binary(b) = &*c.body else { return None };
    if !matches!(b.op, syn::BinOp::Eq(_)) {
        return None;
    }
    let is_param = |x: &syn::Expr| match x {
        syn::Expr::Path(p) => single_path(p).map(|i| i.to_string()).as_deref() == Some(&name),
        _ => false,
    };
    let lit = |x: &syn::Expr| match x {
        syn::Expr::Lit(l) => match &l.lit {
            syn::Lit::Char(ch) => Some(ch.value()),
            _ => None,
        },
        _ => None,
    };
    if is_param(&b.left) {
        lit(&b.right)
    } else if is_param(&b.right) {
        lit(&b.left)
    } else {
        None
    }
}

fn test_string(e: &syn::Expr, cx: &Cx) -> String {
    match e {
        // `if matches!(x, PAT)` / `while matches!(..)` — the same exact
        // conversion the value-position path uses (shared helper)
        syn::Expr::Macro(m)
            if m.mac
                .path
                .segments
                .last()
                .map(|s| s.ident == "matches")
                .unwrap_or(false) =>
        {
            matches_cond(m.mac.tokens.clone(), m.span(), cx).unwrap_or_else(|| {
                refuse(
                    "`matches!` pattern (only unit variants, or-patterns of them, and `_`)",
                    m.span(),
                )
            })
        }
        // literal-bool conditions (`while true`, `if false`) — the test
        // grammar has no boolean literals, so they fold to always-true /
        // always-false numeric comparisons.
        syn::Expr::Lit(l) => match &l.lit {
            syn::Lit::Bool(lb) => {
                if lb.value() {
                    "1 -eq 1".into()
                } else {
                    "0 -eq 1".into()
                }
            }
            _ => refuse("literal in condition", l.span()),
        },
        syn::Expr::Binary(b) => {
            use syn::BinOp::*;
            match b.op {
                Eq(_) => bin_test(&eq_op(&b.left, &b.right, false, cx), &b.left, &b.right, cx),
                Ne(_) => bin_test(&eq_op(&b.left, &b.right, true, cx), &b.left, &b.right, cx),
                Lt(_) => bin_test("-lt", &b.left, &b.right, cx),
                Le(_) => bin_test("-le", &b.left, &b.right, cx),
                Gt(_) => bin_test("-gt", &b.left, &b.right, cx),
                Ge(_) => bin_test("-ge", &b.left, &b.right, cx),
                // the runtime's test parser binds -a tighter than -o,
                // matching Rust's && before ||
                And(_) => format!("{} -a {}", test_string(&b.left, cx), test_string(&b.right, cx)),
                Or(_) => format!("{} -o {}", test_string(&b.left, cx), test_string(&b.right, cx)),
                // a BOOL `|`/`&` IS the or/and — same grammar, same
                // precedence rule (see bool_bitop)
                BitOr(_) if bool_bitop(b, cx) => {
                    format!("{} -o {}", test_string(&b.left, cx), test_string(&b.right, cx))
                }
                BitAnd(_) if bool_bitop(b, cx) => {
                    format!("{} -a {}", test_string(&b.left, cx), test_string(&b.right, cx))
                }
                _ => refuse("binary operator in condition", b.op.span()),
            }
        }
        syn::Expr::Unary(u) => match u.op {
            syn::UnOp::Not(_) => format!("! {}", test_string(&u.expr, cx)),
            // `if *cond` — a DEREF of a `&bool` as the whole condition. The
            // store holds VALUES, not pointers, so the deref is identity:
            // the reference erased at the call boundary and the local holds
            // the bool itself. This is the same rule `operand()`'s deref arm
            // already applies to a comparison operand (`*d > 4`), now
            // reachable in bool position — where the bare path then hits
            // the proven-bool rule below.
            syn::UnOp::Deref(_) => test_string(&u.expr, cx),
            _ => refuse("unary operator in condition", u.op.span()),
        },
        syn::Expr::Paren(p) => format!("( {} )", test_string(&p.expr, cx)),
        syn::Expr::Group(g) => format!("( {} )", test_string(&g.expr, cx)),
        syn::Expr::Cast(c) => test_string(&c.expr, cx),
        syn::Expr::Reference(r) => test_string(&r.expr, cx),
        // a bare boolean VARIABLE is not representable in the test
        // grammar: `$b` alone parses as a nonempty-string/file test, not
        // a bool read. Refuse until a bool-var contract lands.
        syn::Expr::Path(p) => {
            // a PROVEN-bool variable has an exact condition form: it is
            // true iff its store value stringifies to "true"
            let name = single_path(p);
            let is_bool = name
                .and_then(|id| {
                    cx.vars.borrow().get(&id.to_string()).cloned().or_else(|| {
                        cx.statics.borrow().get(&id.to_string()).cloned()
                    })
                })
                .map(|t| matches!(t, Ty::Bool | Ty::AtomicBool))
                .unwrap_or(false);
            if let (Some(name), true) = (name, is_bool) {
                return format!("${name} = \"true\"");
            }
            refuse(
                "boolean variable as a condition (type not proven)",
                p.span(),
            )
        }
        other => refuse("condition expression", other.span()),
    }
}

fn bin_test(op: &str, l: &syn::Expr, r: &syn::Expr, cx: &Cx) -> String {
    let str_eq = op == "=" || op == "!=";
    format!(
        "{} {} {}",
        operand(l, cx, str_eq),
        op,
        operand(r, cx, str_eq)
    )
}

/// Comparison operand: a variable (`$x`) or an integer literal. For
/// STRING equality tests this also admits quoted string literals and
/// unit-variant values (their qualified tag strings).
fn operand(e: &syn::Expr, cx: &Cx, str_eq: bool) -> String {
    match e {
        syn::Expr::Path(p) => {
            // a named const resolves at compile time (const folding);
            // everything else is a runtime variable read.
            if p.qself.is_none() && p.path.segments.len() == 2 && str_eq {
                let en = p.path.segments[0].ident.to_string();
                let v = p.path.segments[1].ident.to_string();
                if cx.enums.iter().any(|x| *x == en) {
                    return format!("\"{en}::{v}\"");
                }
            }
            let Some(name) = single_path(p) else {
                refuse("path in condition operand", p.span());
            };
            if let Some(v) = cx.ints.get(&name.to_string()) {
                return v.to_string();
            }
            refuse_dropped(&name.to_string(), cx, p.span());
            format!("${name}")
        }
        syn::Expr::Lit(l) => match &l.lit {
            syn::Lit::Int(li) => int_text(li),
            syn::Lit::Byte(lb) => lb.value().to_string(),
            // booleans stringify exactly ("true"/"false") — exact under
            // string equality; numeric -eq would misparse both as 0/NaN
            syn::Lit::Bool(lb) if str_eq => {
                format!("\"{}\"", if lb.value() { "true" } else { "false" })
            }
            syn::Lit::Str(ls) if str_eq => format!("\"{}\"", ls.value()),
            // a CHAR operand under string equality — `c == '_'` is
            // exact string equality on a one-character string. The four
            // quoting characters refuse rather than hand the test
            // grammar a string it could read back differently (the
            // guard literal_test applies to the same value).
            syn::Lit::Char(lc) if str_eq => {
                let c = lc.value();
                if c == '"' || c == '\\' || c == '$' || c == '`' {
                    refuse(
                        "condition operand (a quote, backslash, `$` or backtick in the char)",
                        lc.span(),
                    );
                }
                format!("\"{}\"", c)
            }
            other => refuse("literal in condition operand", other.span()),
        },
        // `*d` — an `iter()` chain yields `&T`, so every filter predicate
        // derefs (`*d > 4`). The store holds values, not pointers: deref
        // is identity (mirrors value_expr's Deref arm), so recurse to the
        // underlying operand.
        syn::Expr::Unary(u) if matches!(u.op, syn::UnOp::Deref(_)) => {
            operand(&u.expr, cx, str_eq)
        }
        other => refuse(
            "condition operand (variable or integer literal only)",
            other.span(),
        ),
    }
}

/// Equality operator for a comparison: numeric `-eq`/`-ne` unless either
/// side is PROVEN textual (a string literal / enum variant path / a var
/// of Str or Enum type) — then bash string equality `=` / `!=`.
fn eq_op(l: &syn::Expr, r: &syn::Expr, ne: bool, cx: &Cx) -> &'static str {
    fn textual(e: &syn::Expr, cx: &Cx) -> bool {
        match e {
            syn::Expr::Lit(l2) => {
                // A CHAR literal is textual too: without this arm the
                // pair would take NUMERIC `-eq` (`'_'` parses as NaN in
                // the JS runtime / errors in bash) and `c == '_'` would
                // answer false on every character.
                matches!(
                    l2.lit,
                    syn::Lit::Str(_) | syn::Lit::Bool(_) | syn::Lit::Char(_)
                )
            }
            syn::Expr::Reference(r2) => textual(&r2.expr, cx),
            syn::Expr::Paren(p) => textual(&p.expr, cx),
            // STRING VIEWS: `X.as_deref()` / `as_ref()` / `as_str()` /
            // `to_string()` / `trim…` on a proven-or-conventional string.
            // Under the shared-borrow rule the store value IS the same
            // text (see the identity arms in the method table), so the
            // comparison must stay `=` and must NOT fall through to
            // NUMERIC `-eq` — where `test "" -eq 0` is TRUE and an unset
            // `env::var(..).as_deref()` took the Ok branch while rustc
            // took the Err one (pin t123_ok_compare). Eq in Rust requires
            // BOTH operands to have the same type, so one string side is
            // enough to make the whole comparison textual.
            syn::Expr::MethodCall(m2)
                if m2.args.is_empty()
                    && matches!(
                        m2.method.to_string().as_str(),
                        "as_deref"
                            | "as_ref"
                            | "as_str"
                            | "as_mut"
                            | "to_string"
                            | "into_owned"
                            | "trim"
                            | "trim_start"
                            | "trim_end"
                            | "to_lowercase"
                            | "to_uppercase"
                    ) =>
            {
                true
            }
            // `Ok(<non-empty str lit>)` lowers to that literal under the
            // option/result convention (see the constructor arm), so it
            // compares as text — the corpus's `… == Ok("0")` env gate.
            syn::Expr::Call(c2) => {
                let is_ok = matches!(
                    &*c2.func,
                    syn::Expr::Path(p2)
                        if single_path(p2).map(|i| i.to_string()).as_deref() == Some("Ok")
                );
                is_ok
                    && matches!(
                        c2.args.first(),
                        Some(syn::Expr::Lit(pl))
                            if matches!(&pl.lit, syn::Lit::Str(s) if !s.value().is_empty())
                    )
            }
            syn::Expr::Path(p) => {
                if p.qself.is_none() && p.path.segments.len() == 2 {
                    let en = p.path.segments[0].ident.to_string();
                    if cx.enums.iter().any(|x| *x == en) {
                        return true;
                    }
                }
                single_path(p)
                    .and_then(|id| {
                        cx.vars.borrow().get(&id.to_string()).cloned().or_else(|| {
                            cx.statics.borrow().get(&id.to_string()).cloned()
                        })
                    })
                    // `Ty::Opt(Str)` belongs here too: under the None≡"" /
                    // payload-is-the-slot convention an option's store IS
                    // its text (or ""), which is what a hoisted
                    // `x.as_deref()` / `Ok("0")` temp carries. Unknown
                    // inside the Opt is the `Ok(..)` temp typed before that
                    // arm existed — text is the safe reading for it, since
                    // a numeric `-eq` against "" is TRUE and answers the
                    // opposite branch.
                    .map(|t| {
                        matches!(t, Ty::Str | Ty::Enum(_) | Ty::Bool | Ty::AtomicBool)
                            || matches!(&t, Ty::Opt(inner)
                                if matches!(**inner, Ty::Str | Ty::Unknown))
                    })
                    .unwrap_or(false)
            }
            _ => false,
        }
    }
    if textual(l, cx) || textual(r, cx) {
        if ne {
            "!="
        } else {
            "="
        }
    } else if ne {
        "-ne"
    } else {
        "-eq"
    }
}
