// t108_matches_compound — the four lowerings the render_ext_estree /
// shir.rs:51800 wall needed, each pinned here because the gate is the
// only place the executed JS is compared against rustc:
//
//   1. `matches!` on a COMPOUND subject (`s.as_str()`) — the subject
//      hoists to a temp (evaluated ONCE) and the test grammar reads
//      `$tmp`. Before this the refusal was "the test grammar reads a
//      $variable; re-evaluating the subject would not be exact" — the
//      hoist is what makes it exact, and it is the same hoist every
//      other test-grammar leaf already uses.
//   2. `String::as_str()` — the &str view, erased by the standing
//      shared-borrow rule (the view IS the value; the borrow cannot
//      outlive the expression, so no mutation can be observed through
//      it). This is literally the subject of shir.rs:51800.
//   3. STRING-LITERAL patterns in that `matches!` — `$tmp = "local"`,
//      byte equality on a subject rustc has already proven a string.
//      A literal the grammar's double quotes could not hold (quote,
//      backslash, `$`, backtick) still refuses.
//   4. `.is_empty()` on a PROVEN array in VALUE position — the count
//      hoists (`arrayLen` IS the element count), the test grammar
//      answers, and the result is the native bool Rust's `{}` prints.
//      Plus `String::from(x)` typing, so a local built from it
//      dispatches string methods the way an annotated one does.
//
// Both `if` (condition) and `println!` (value) positions, because the
// two paths are separate code and have disagreed before.
fn is_decl(s: &String) -> bool {
    matches!(s.as_str(), "local" | "declare" | "typeset" | "readonly")
}

fn main() {
    // String::from local + method dispatch on it
    let w = String::from("declare");
    if is_decl(&w) {
        println!("decl");
    } else {
        println!("other");
    }
    // compound subject, value position (the println! path)
    let x = String::from("export");
    println!("{}", matches!(x.as_str(), "local" | "declare"));
    // array is_empty in both positions
    let v: Vec<i32> = Vec::new();
    if v.is_empty() {
        println!("empty");
    }
    println!("{}", v.is_empty());
}
