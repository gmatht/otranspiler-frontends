// t81_default — `let x: T = Default::default();` resolves from the
// ANNOTATION, the only thing that can say what "default" means. The
// value is exactly Rust's std `Default` for the store model's types:
// 0 / "" / false / the empty collection (an unset store var already
// reads "" and an empty array is []), and a cell's default is the
// default of what it holds (`Mutex::default()` is `Mutex::new(T::default())`).
// A STRUCT refuses: `#[derive(Default)]` would give every field its
// default, but a hand-written `impl Default` may initialize anything,
// and nothing here distinguishes the two.
use std::sync::Mutex;

fn main() {
    let nums: Vec<i64> = Default::default();
    let flag: bool = Default::default();
    let count: usize = Default::default();
    let cell: Mutex<i64> = Default::default();
    *cell.lock().unwrap() += 4;
    println!("{} {} {} {}", nums.len(), flag, count, *cell.lock().unwrap());
}