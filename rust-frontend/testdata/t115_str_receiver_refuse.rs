// t115_str_receiver_refuse — `.chars()` in for-position requires a
// PROVEN string receiver. The method NAME alone does not type it: on
// an int receiver the emit must fail (asserted here — this file has
// exactly one site and no other refusal), because guessing would
// iterate the characters of a value rustc would never have compiled.
// The companion positive (t114) shows the proven-string side.
fn main() {
    let n = 42;
    for c in n.chars() {
        println!("{}", c);
    }
}