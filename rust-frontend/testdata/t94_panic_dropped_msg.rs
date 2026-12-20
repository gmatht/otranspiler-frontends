// t94_panic_dropped_msg — a panic message the format machinery CANNOT
// render exactly. `{:>10}` width/precision specs are the standing
// refusal (`translate_format` rejects anything but `{}`, `{:?}`,
// `{ident}`, `{ident:?}`), so the message is DROPPED rather than
// printed as bytes rustc would not write: REFUSE > GUESS applies to
// stderr text too. The exit alone is emitted, so stdout and the exit
// code — everything the gates compare — are exact either way.
//
// Three spellings, all reached only once (the first exits):
//   * `panic!("…")` with a refused format — STATEMENT position (has a
//     semicolon, so it lowers through lower_expr_stmt),
//   * `unreachable!()` with NO argument at all — the whole statement,
//     no semicolon, so it lowers through the Stmt::Macro arm,
//   * the value-position form is pinned by t93.

fn guard(show: bool) -> i32 {
    if show {
        panic!("bad width: {:>10}", 7); // width spec -> refused -> no message
    }
    7
}

fn tail(x: i32) -> i32 {
    if x > 0 {
        return 1;
    }
    unreachable!() // no argument, no semicolon: Stmt::Macro arm
}

fn main() {
    println!("g0 {}", guard(false));
    println!("t {}", tail(5));
    println!("g1 {}", guard(true)); // reached: exit 101, no message
    println!("never");
}
