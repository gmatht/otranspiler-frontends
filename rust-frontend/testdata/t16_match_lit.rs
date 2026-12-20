// t16_match_lit — a LITERAL arm pattern over a non-enum scrutinee.
//
// This file was `t16_match_refuse.rs` (the emit had to fail): the match
// lowering only ever handled unit-variant, payload and `_` patterns.
// The literal arm (`1 => …`) now lowers to the same test-grammar
// equality every other arm uses — `literal_test` in `one_payload_case`
// — and the executed-stdout oracle confirms the lowered chain picks the
// right branch, so the refusal pin became an acceptance test (a pin
// asserts a refusal that no longer happens would fail the gate forever).
fn main() {
    let x = 3;
    match x {
        1 => println!("one"),
        _ => println!("other"),
    }
}
