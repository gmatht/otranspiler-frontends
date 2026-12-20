// t86_or_map — `Option::map` and `unwrap_or`, the sites that top the
// method-on-receiver first-blocker class (`unwrap_or` ×7 pre-cycle;
// the class held 42 files, 7 of which advanced past it after this
// lowering — 3 keep refusing honestly on unproven receivers:
// mir.rs, mir_new.rs, test_lowering.rs).
//
// `map(C)`: the receiver evaluates ONCE (a direct path reads by
// name, anything else hoists to a temp), a fresh tmp starts `""`
// (None), and an If `$r != ""` branch shadow-binds the param from
// the payload, runs the closure's hoists INSIDE the branch (f must
// not run when the option is absent), and overwrites the tmp with
// the body — the None → `""` result is written FIRST so the Some
// branch overwrites it in place (branch-in-value). The param
// unbinds after the branch so the next closure can't collide with
// a stale name. Alone, `map` yields `""` for None — the default in
// these chains comes from `unwrap_or`.
// `unwrap_or("")` is the identity read (the convention's absent
// marker). A NON-empty D preserves Rust's eager contract in three
// hoists: receiver, `tmp = D` unconditionally, then If `$r != ""` →
// `tmp = r` — present receiver → identity, absent → D; the value
// reads back as the tmp. In STATEMENT position the result is
// dropped (a discarded pure call is a no-op) while the evaluation
// hoists persist. `as_deref()` / `as_ref()` are the identity map
// (the borrow erases in the store).
//
// Proven-guarded: only Opt-typed receivers. String methods inside the
// closure still refuse (`v.to_uppercase()` is an unlisted method);
// `v + "x"` refuses (string concat is a separate wall).
fn main() {
    let a: Option<i32> = Some(5);
    println!("{}", a.map(|v| v * 2).unwrap_or(-1));
    let n: Option<i32> = None;
    println!("{}", n.map(|v| v + 1).unwrap_or(42));
    let z: Option<i32> = Some(0);
    println!("{}", z.map(|v| v + 7).unwrap_or(-9));
}
// expected-stdout:
// 10
// 42
// 7
