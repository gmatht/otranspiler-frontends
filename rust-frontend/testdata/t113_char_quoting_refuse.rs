// t113_char_quoting_refuse — the char arm's OWN guard, asserted as a
// refusal (the emit MUST fail).
//
// `'"'`, `'\\'`, `'$'` and `` '`' `` are the four characters whose
// one-character string would break the test grammar's own quoting if
// `operand` / `literal_test` spliced it straight into `$src = "…"`.
// The Str arm has guarded these since before this cycle; the char arm
// guards them identically. Refusing is the correct answer — handing the
// runtime parser something it could read back differently is exactly the
// failure mode the guard exists to prevent.
//
// Every branch below must REFUSE: delete one and the gate's refusal-pin
// stage reports `FAIL <file> (should refuse)`.
fn main() {
    let s = "a\"b";
    if s.contains('"') {
        println!("quote");
    }
    // a `$` char in a condition operand
    let c = '$';
    if c == '$' {
        println!("dollar");
    }
}