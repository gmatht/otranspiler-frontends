// t82_default_struct_refuse — `Default::default()` resolves only where
// the DECLARED type names the value outright. `#[derive(Default)]` would
// give every field its default, but a hand-written `impl Default` may
// initialize ANYTHING, and nothing here distinguishes the two — so a
// struct-annotation default refuses rather than guessing. REFUSE > GUESS
// — the emit must fail.
#[derive(Default)]
pub struct Point {
    x: i64,
    y: i64,
}

fn main() {
    let p: Point = Default::default();
    println!("{} {}", p.x, p.y);
}