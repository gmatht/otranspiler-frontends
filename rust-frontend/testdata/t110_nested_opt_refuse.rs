// t110_nested_opt_refuse — a SECOND option layer must refuse, in the
// new guarded-payload path as much as in the field pattern that has
// always refused it.
//
// `Some(Some(v))` under `Some(v) ≡ v` needs two layers of storage the
// store does not carry: `Some(Some(3))` and `Some(Some(None))` would
// both be read as the single present/absent bit, so the guard `v > 1`
// could be answering about a value the representation never kept. The
// emit MUST fail here (REFUSE > GUESS) — the same rule
// `field_pattern`'s "the store models one Option level" states, reached
// through the recursion the payload-of-a-payload pattern now takes.
fn main() {
    let x: Option<Option<i32>> = Some(Some(3));
    if matches!(x, Some(Some(v)) if v > 1) {
        println!("two deep");
    }
}
