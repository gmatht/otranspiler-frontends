// t85_iter_window — for-loop SOURCES beyond bare iter/range, each
// verified against rustc through the executed-stdout oracle:
//
//   1. `words.iter().skip(1)` — the chain walker folded into an index
//      WINDOW: start = skip's K (an Arith-wrapped literal assign BEFORE
//      the loop — a bare `Num` is not a valid A1 Assign expr, and the
//      init must not repeat per iteration: the t83 rule).
//   2. `.skip(1).take(2)` — take caps the end; the cap rides a HOISTED
//      variable (the test grammar reads a bare number as a positional
//      $3, never a literal), and the While cond joins with `-a`
//      (`$i -lt $len -a $i -lt $cap`). A cap over an UNPROVEN length
//      refuses (arrayLen alone cannot min).
//   3. `for x in &v` — a reference wrapper over a proven array: `&`
//      erases into the store, elements identical (the `for st in
//      &prog.stmts` shape, on a source the oracle can prove).
//   4. `for y in w` — by-value bare path over a proven array (the
//      pre-existing Arr-proof arm, kept byte-identical).
//
// Boundary this file cannot pin (recorded in FRONTEND.md v0.34): an
// UNPROVEN path — a Vec param (`scan(items)`) or a field of a struct
// param — iterates its RUNTIME value, which is a scalar string in this
// model: an empty loop vs rustc's output (p3 probe). Every corpus file
// using such sources still refuses deeper (borrow/match/cast walls), so
// no lowered program executes on an unproven source today.
fn main() {
    let words = ["zero", "one", "two", "three"];
    for a in words.iter().skip(1) {
        println!("{}", a);
    }
    for b in words.iter().skip(1).take(2) {
        println!("{}", b);
    }

    let v = [3, 1, 2];
    for x in &v {
        println!("{}", x);
    }
    let w = [9, 8];
    for y in w {
        println!("{}", y);
    }
}
