// t83_for_dynamic_bounds — a range whose bounds are NOT literals. The
// A1 Range node needs a literal end (the deserializer requires an int),
// so a dynamic bound restructures to the same While the array path
// uses. Rust evaluates a range's bounds ONCE, before the loop runs, so
// the bound hoists once and the loop variable is initialized OUTSIDE the
// loop — re-reading `start` inside the body would reset the counter
// every pass and never terminate. `for _ in 0..n` discards the element:
// the loop still runs, the value is simply never readable, so it lands
// in a throwaway temp nothing can name. The bound is proven an integer
// by Rust itself (`a..b` desugars to `Range<T>` and the body's `i + 1`
// only type-checks for integer `T`).
fn twice(n: usize) -> usize {
    n * 2
}

fn main() {
    let indent = 3;
    let mut out = 0;
    for _ in 0..indent {
        out += 1;
    }
    let w = twice(4);
    for _ in 0..w {
        out += 2;
    }
    let start = 2;
    for i in start..8 {
        out += i;
    }
    let items = 1;
    for _ in 0..items {
        out += 10;
    }
    // a literal bound keeps the exact A1 Range shape
    for i in 0..=3 {
        out += 100;
    }
    println!("{}", out);
}