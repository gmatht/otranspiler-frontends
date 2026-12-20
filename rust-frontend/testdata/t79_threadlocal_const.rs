// t79_threadlocal_const — a state-DECLARING item macro splices its
// contents as ordinary statics (`thread_local!` with one thread is just
// a static; its initializer is const-evaluated either way), and a
// `const { EXPR }` block erases to `EXPR`: rustc only admits pure,
// const-evaluable code there, so running the same expression at runtime
// produces the same VALUE. `lazy_static!` is lowered by the same rule
// but cannot appear in testdata — it needs its own crate, which the
// standalone rustc oracle does not link.
use std::cell::Cell;

thread_local! {
    static MARK: Cell<i64> = const { Cell::new(7) };
}

fn main() {
    let v = const { 2 + 3 };
    println!("{} {}", v, 1);
}