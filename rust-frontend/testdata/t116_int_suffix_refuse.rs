// t116_int_suffix_refuse — i128/u128 exceed the i64 store: an
// unwidened value would silently wrap, so the literal refuses
// (integer literal suffix) instead of guessing.
fn main() {
    let x = 1i128;
    println!("{}", x);
}
