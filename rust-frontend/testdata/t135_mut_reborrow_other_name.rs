// Passing a `&mut` through to another function's parameter spelled
// differently is a REBORROW (v0.49): `inner(t)` auto-reborrows, so the
// callee's `*q += 10` is the caller's `t`. It lowers through copy-in /
// call / copy-out, and `11` proves the write crossed both the parameter
// boundary and the return. This pin used to REFUSE (a reborrow had no
// readback); it is a positive pin now, not a removed check.
fn inner(q: &mut u32) {
    *q += 10;
}

fn outer(t: &mut u32) {
    inner(t);
}

fn main() {
    let mut t: u32 = 1;
    outer(&mut t);
    println!("{}", t);
}
