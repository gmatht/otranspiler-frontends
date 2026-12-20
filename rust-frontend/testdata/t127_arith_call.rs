// t127_arith_call — a CALL (or a method call, or an index read) as an
// ARITHMETIC OPERAND: `g(x) + 2`, `v.len() * 3`, `a[i] - a[0]`.
//
// The arith grammar reads variables and literals only, so these refused
// with "expression in arithmetic" even though nothing about them is
// unrepresentable. The operand now hoists into a temp and the temp's NAME
// is the operand. Exactness argument: arithmetic is pure, so the only
// effects in the expression are the operand calls themselves, and the
// left-then-right recursion pushes their hoists in Rust's evaluation
// order. rustc has already proven the result an INTEGER by accepting the
// arithmetic at all, so the temp types Int — which also keeps a later
// comparison numeric (`-eq`), never a text compare.
fn scale(v: i64) -> i64 {
    v * 3
}

fn main() {
    let x = 2;
    // a plain call operand
    println!("{}", scale(x) + 2);

    let v = [10, 20, 30];
    // an INDEX operand on both sides
    println!("{}", v[1] - v[0]);
    // a METHOD CALL operand
    println!("{}", v.len() * 3);
    // both, nested in one expression: `(scale(x) + v[2]) * 1`
    println!("{}", scale(x) + v[2]);
}
