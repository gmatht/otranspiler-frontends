// t103_value_from — `serde_json::Value::from(x)` lowers as <identity>
// (the JSON value IS x), gated on a proven scalar. 178 sites across 7
// files of this crate are `Expr::Literal { value: Value::from(..) }`
// and friends inside its own ESTree builders; before the arm they all
// refused `call to unknown function serde_json::Value::from`, which
// dropped the linked callee in verify and took its callers with it —
// the wall behind the `call to unknown function` first-blocker class.
//
// ORACLE: rustc has no serde_json here, so `serde_json::Value` is a
// TYPE ALIAS for i64, whose `From<i64>` is core's own blanket impl.
// `Value::from(7)` then means exactly `7`, so native and lowered
// stdout must agree byte-for-byte — the arm either fires or refuses,
// it cannot disagree. The alias keeps the printed value plain: any
// wrapper type would need `Display`, which is machinery this probe
// should not be testing. The Bool/Str branches of the gate ride the
// same `matches!(infer_ty(..))` + `value_expr` path as Int; this probe
// pins the branch that is 128 of the 178 sites (integer literals).
//
// Arg shapes covered: an integer literal, a proven-int local, and an
// arithmetic expression (all three must be typed, not just literal —
// `Value::from(n)` with `n` unproven must still refuse).
mod serde_json {
    pub type Value = i64;
}

fn main() {
    println!("lit {}", serde_json::Value::from(7));
    let n = 40 + 2;
    println!("var {}", serde_json::Value::from(n));
    println!("arith {}", serde_json::Value::from(n - 2));
}
