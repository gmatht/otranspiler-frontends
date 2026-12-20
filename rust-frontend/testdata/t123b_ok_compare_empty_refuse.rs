// t123b_ok_compare_empty_refuse — the companion REFUSAL pin to
// t123_ok_compare: `Ok("")` must keep refusing.
//
// The whole soundness argument for collapsing `Ok(lit)` to `lit` is that
// the Err side of the convention IS "" — so if the payload literal were
// allowed to be EMPTY, `env::var(k).as_deref() == Ok("")` would be true
// for an unset variable (Err≡"") exactly where rustc says false
// (Err != Ok("")). REFUSE > GUESS: the constructor arm is gated on a
// non-empty literal, and this pin is what keeps that gate honest.
fn main() {
    let unset = std::env::var("SH2_PIN_DEFINITELY_UNSET");
    if unset.as_deref() == Ok("") {
        println!("zero");
    } else {
        println!("not-zero");
    }
}
