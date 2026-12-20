// t66_cond_hoist — bool leaves the test grammar cannot hold, hoisted to
// temporaries before the test (hoist_cond_calls_ctx):
//   * a CALL in an If condition (`if f()`) — rustc proves the return is
//     bool, so the temp registers Ty::Bool without a registry lookup;
//     gated on non-short-circuit position (calls under &&/|| keep
//     refusing — evaluating a call Rust would skip is a guess).
//   * a FIELD in a condition (`if p.on`) — a field read is pure, exact to
//     hoist (the store cannot change between hoist and test).
//   * value-position `!s.is_empty()` (fn tail) — the leaves hoist into
//     cx.hoist and lower_block splices them before the statement.
// Each is stdout-exact against native rustc via the gate.
struct P {
    on: bool,
}

fn dbg_on() -> bool {
    1 > 0
}

fn is_blank(s: &str) -> bool {
    !s.is_empty()
}

fn main() {
    // call leaf in an If condition
    if dbg_on() {
        println!("call-cond-true");
    } else {
        println!("call-cond-false");
    }
    // value-position `!` over a method leaf (fn tail)
    println!("{}", is_blank(""));
    println!("{}", is_blank("x"));
    // field leaf in conditions, both polarities
    let p = P { on: true };
    if p.on {
        println!("field-true");
    }
    if !p.on {
        println!("never");
    } else {
        println!("field-neg");
    }
    // the surrounding loop must keep its per-iteration evaluation
    let mut i = 0;
    while i < 3 {
        println!("loop {}", i);
        i = i + 1;
    }
}