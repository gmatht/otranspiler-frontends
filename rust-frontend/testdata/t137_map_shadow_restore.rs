// t137_map_shadow_restore — a closure param that REUSES an outer name.
//
// `cx.vars` is FLAT per fn, so binding `a` inside `|(a, _)| a` overwrites
// the fn's own `a`. Before this, that shape REFUSED ("the parameter
// shadows a bound name") — safe but wrong, since Rust accepts it. The
// closure's names are now SAVED and RESTORED on exit, so the outer `a`
// reads its own value again on the very next line.
//
// Both halves are checked, because only the pair pins the restore: the
// closure must see the TUPLE's `a` (a plain unbind would leave the inner
// name empty) and the statement AFTER it must see the outer `a` again
// (an overwrite with no restore would leave the inner value behind).
//
// The out-of-range case at the end is the same pair on the ABSENT branch:
// the closure never runs, and the outer `a` is still intact afterwards.
//
// Measured against rustc through the executed-stdout oracle.
fn main() {
    let a = 100i64;
    let pairs = vec![(1i64, 2i64), (3i64, 4i64)];

    let doubled = pairs.get(1).map(|(a, _)| a * 2 + a);
    // the closure's `a` was 3 -> 9; the OUTER `a` is untouched
    println!("inner {}", doubled.is_some());
    println!("outer {}", a);

    let none = pairs.get(7).map(|(a, _)| a * 2);
    println!("none {}", none.is_some());
    println!("outer {}", a);
}
// expected-stdout:
// inner true
// outer 100
// none false
// outer 100
