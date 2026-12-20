// t74_loopvar_fmt — `{ident}` captures of bindings that are NOT plain
// `let`s:
//   * a for-RANGE loop variable — registered as a proven Int before
//     the body lowers (the A1 Range end must be an int, so the type
//     is exact); without it `{i}` read as an untracked binding
//   * an if-LET payload binding — registered by the if-let binder
//     (already worked; pinned here alongside the loop var)
// Both probes byte-identical vs rustc.
fn main() {
    let x: Option<i64> = Some(5);
    if let Some(v) = x {
        println!("v={v}");
    }
    let mut acc = 0;
    for i in 0..3 {
        acc += i;
        println!("i={i} acc={acc}");
    }
    println!("final {acc}");
}