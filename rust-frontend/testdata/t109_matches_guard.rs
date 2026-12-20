// t109_matches_guard — the ONE line of source that blocked four
// pipeline_native capability files, and the three lowerings it needs at
// once (neither alone changes the file's verdict):
//
//   matches!(args.first(), Some(IrExpr::Str(s, _)) if s == "rm")
//
//   1. the GUARD's `if` — `parse_multi_with_leading_vert` stops before
//      it, so syn::parse2 died as `` `matches!` argument form:
//      unexpected token `` and never reached the pattern. The guard now
//      parses, and it is evaluated INSIDE the pattern's branch: Rust
//      runs a guard only when the pattern matched, so a guard with a
//      side effect must not run for a subject the pattern rejected.
//      The answer seeds false, the branch assigns the bindings and then
//      the guard, and the condition reads the seeded temp — the
//      branch-in-value shape is_some_and / unwrap_or already emit.
//   2. the PAYLOAD PATTERN with its binding — `Some(IrExpr::Str(s, _))`
//      is a pattern OVER the payload, and under `Some(v) ≡ v` the store
//      holds v directly: the adopted copy answers the inner pattern's
//      own tests (tag at slot 0, `s` at slot 1) and the presence test is
//      the option layer over that same value. A plain name still binds
//      the whole payload; a SECOND `Some(..)` layer still refuses
//      (t110), because the store carries one option level.
//   3. `.first()` on a PROVEN array — `Option<&T>` under None ≡ "". A
//      scalar element is `arrayIndex(name, 0)`, whose out-of-range `''`
//      IS None. An array-backed element cannot use it (arrayIndex
//      String()s a payload to `tag,rm`, and `.at(0)` answers
//      `undefined` out of range), so the slots adopt into a temp seeded
//      EMPTY behind the range test — and an UNPROVEN element type
//      refuses, because guessing scalar-vs-payload writes `tag,rm`
//      where the tag belongs.
//
// Every branch below is compared against rustc's own stdout by the
// gate: hit and miss, payload and scalar element, present and empty
// array, condition and value position.
enum Ir {
    Str(String, usize),
    Num(usize),
}

// the capability files' exact shape: a guard over a payload binding
// read off `.first()`, negated in an `if`
fn not_rm(args: &[Ir]) -> bool {
    if !matches!(args.first(), Some(Ir::Str(s, _)) if s == "rm") {
        return true;
    }
    false
}

fn main() {
    // payload element, guard TRUE (the "rm" line fires)
    let a = [Ir::Str("rm".to_string(), 1), Ir::Num(2)];
    println!("{}", not_rm(&a));
    // payload element, first slot is a DIFFERENT variant → false
    let b = [Ir::Num(7), Ir::Str("ls".to_string(), 0)];
    println!("{}", not_rm(&b));
    // EMPTY payload array → None → the guard never runs → false
    let empty: [Ir; 0] = [];
    println!("{}", not_rm(&empty));
    // SCALAR element: arrayIndex's out-of-range `''` IS None
    let names = ["ls", "cd"];
    if matches!(names.first(), Some(n) if *n == "ls") {
        println!("scalar first: ls");
    } else {
        println!("scalar first: other");
    }
    let none: Vec<&str> = Vec::new();
    if matches!(none.first(), Some(n) if *n == "ls") {
        println!("empty: ls");
    } else {
        println!("empty: none");
    }
    // guard FALSE with the pattern TRUE — the branch runs, the guard
    // answers false, the seed keeps the whole expression false
    println!("value: {}", matches!(a.first(), Some(Ir::Num(_)) if true));
    println!("value2: {}", matches!(a.first(), Some(Ir::Str(t, _)) if t == "ls"));
    // a guard whose operand is a COMPOUND leaf — its hoist must land
    // INSIDE the branch (Rust skips the guard when the pattern misses),
    // never before the If
    let c = [Ir::Str("cd".to_string(), 3)];
    if matches!(c.first(), Some(Ir::Str(w, _)) if w.as_str() == "cd") {
        println!("long word");
    } else {
        println!("short word");
    }
}
