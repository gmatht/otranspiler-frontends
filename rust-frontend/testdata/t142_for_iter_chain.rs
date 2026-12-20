// t142_for_iter_chain — for-loop over an `iter().enumerate()` chain.
// Each iteration yields (position, element); the tuple pattern binds
// both. Composes with skip (window shift) and take (cap), and the
// source elements may be scalars.
fn main() {
    let arrays = [[1, 2], [3, 4]];
    for (i, a) in arrays.iter().enumerate() {
        println!("{} {}", i, a[0]);
    }
    let nums = [10, 20, 30];
    for (i, x) in nums.iter().enumerate() {
        println!("{} {}", i, x);
    }
    for (i, x) in nums.iter().skip(1).enumerate() {
        println!("{} {}", i, x);
    }
    for (i, x) in nums.iter().enumerate().take(2) {
        println!("{} {}", i, x);
    }
}
