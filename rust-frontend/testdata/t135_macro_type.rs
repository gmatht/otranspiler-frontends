// t135_macro_type — a macro expression's TYPE. `infer_ty` answered
// `Ty::Arr` for every macro except `vec!`, so `format!(…).contains("x")`
// refused as "method `contains` on ARRAY receiver" — a wrong diagnosis
// for a plain String, and the first blocker on three transforms files.
//
// `format!` has no other signature (it answers String, always), and
// `concat!`/`stringify!` are the same literal-String macros; `matches!`
// is a pattern test rustc proved bool. Every other macro keeps the
// catch-all it had, since nothing here declares one.
//
// The second call is the important one: the receiver is the macro
// EXPRESSION itself, not a name bound to it, which is the shape that
// used to be mislabelled.
fn main() {
    let n = 7;
    let s = format!("{}", n);
    if s.contains("7") {
        println!("named");
    }
    if format!("{}", n).contains("7") {
        println!("inline");
    }
    if !format!("{}", n).contains("8") {
        println!("absent");
    }
    // the type is what makes a BOOL-valued use work too
    let hit = format!("{}", n).starts_with("7");
    println!("{}", hit);
}
// expected-stdout:
// named
// inline
// absent
// true
