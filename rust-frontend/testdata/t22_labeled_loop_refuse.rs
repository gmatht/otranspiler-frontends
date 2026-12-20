// t22_labeled_loop_refuse — REFUSE > GUESS pin for the label channel.
//
// Graduation note: this slot WAS `t22_loop_refuse.rs` (`loop { println!() }`),
// which refused because `loop` had no lowering at all. v0.43 gives
// statement-position `loop` the constant-true While and break/continue the
// core's statement nodes, so that assertion became false and the slot now
// pins what still has no representation: a LABEL. The core's Break/Continue
// are unlabeled, so `break 'outer` cannot name its target — guessing (an
// unlabeled break, which would exit the WRONG loop) is exactly what the
// refusal rule exists to prevent. t96_loop_tail pins the lowered forms and
// t97_loop_value_refuse pins `break <value>`.
fn main() {
    let mut n = 0;
    'outer: loop {
        n += 1;
        loop {
            if n > 3 {
                break 'outer;
            }
            if n == 2 {
                continue 'outer;
            }
            break;
        }
    }
    println!("{}", n);
}
