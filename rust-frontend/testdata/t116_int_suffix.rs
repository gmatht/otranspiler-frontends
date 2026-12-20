// t116_int_suffix — an integer TYPE suffix on a literal: rustc already
// checked it, base10_parse folds `0xFFu8`/`0b1010usize`/`1_000u32`
// down to the decimal value, and the store is decimal-string either
// way — so the suffix is a no-op the lowering erases. Every other
// suffix still refuses (the companion refusal pin: i128 exceeds the
// i64 store — exactly where an unwidened value would silently wrap;
// float literals stay covered by t19).
fn main() {
    let a = 0usize;
    let b = 255u8;
    let c = 1_000u32;
    let d = 0xFFu8;
    let e = 0b1010usize;
    let f = 7i64;
    println!("{} {} {} {} {} {}", a, b, c, d, e, f);
    let g = 3u32 + 4u32;
    println!("{}", g);
}
