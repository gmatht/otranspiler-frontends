// t84_tuple_destructure — `for (a, b) in …` over arrays of tuples, the
// shape syn hides behind Pat::Paren: `(n, l)` parses as Paren(Tuple), so
// the Pat::Tuple arm never matched and every destructuring loop refused
// at the pattern ("for-loop pattern (destructuring not supported)") — the
// census's 12-file class. The tuple element rides its own setArray temp
// (nested arrays would flatten through setArray's field-split splice) and
// the outer array holds the temp NAME; each field reads
// arrayIndex(getVar(holder), i).
//
// Shapes pinned (each verified against rustc):
//   1. `for (n, l) in pairs` — a local tuple-array literal, both fields.
//   2. `for (_, v) in env.iter_mut()` — a WILDCARD FIELD skips its slot
//      (arith_forms.rs:122 — the shape that sat behind the refusal
//      longest), with iter_mut and a `|=` accumulator over `*v`.
//   3. `for (tag, cnt) in items.iter()` — the .iter() spelling.
//   4. `let (t, c) = ("solo", 7)` — the tuple LET-destructure on a
//      literal rhs (its documented proven shape), proving the same
//      representation reads back outside iteration too.
fn main() {
    let pairs = [("a", 1), ("b", 22)];
    for (n, l) in pairs {
        println!("{} {}", n, l);
    }

    let mut env = [("x", 3)];
    let mut acc = 0;
    for (_, v) in env.iter_mut() {
        acc |= *v;
    }
    println!("{}", acc);

    let items = [("first", 10), ("second", 20)];
    for (tag, cnt) in items.iter() {
        println!("{}={}", tag, cnt);
    }

    let (t, c) = ("solo", 7);
    println!("{} {}", t, c);
}
