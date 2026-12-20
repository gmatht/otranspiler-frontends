// t91_bitwise_arith — runtime int bitwise/shift in ARITHMETIC position:
// value operands, nested trees, a comparison operand (the whole side
// hoists to a temp), compound `<<=`, and a sign-propagating `>>` on a
// negative value. Every line is checked against rustc through the
// executed-stdout oracle.
//
// The A1 `ArithAst::Bin` op field takes the JS/bash SYMBOL — the core's
// own shell path emits `"<<"` / `"|"` / `"&"` / `"^"` / `">>"`, and the
// ESTree renderer passes it straight into the JS operator. The enum
// name (`ShiftL`) parses but renders as `n ShiftL 3` (SyntaxError), so
// these five strings are probed, never guessed.
//
// Domain: JS's bitwise ops are ToInt32 — bit-exact for Rust's default
// i32 and for u32 masks (ToInt32 gives the same bits), which is what
// the store's width-less int model can prove.
fn main() {
    let n = 10;
    let m = n << 3;
    let k = n | 4;
    let h = 12 & n;
    let x = n ^ 5;
    let s = n >> 1;
    println!("{} {} {} {} {}", m, k, h, x, s);

    // nested tree with Rust's own precedence (`<<` binds tighter than `+`)
    let y = (n << 1) + 2;
    println!("y={}", y);

    // a mask over the shifted value, hex literal on the other side
    let z = m & 0xFF;
    let w = 0xF0 & n;
    println!("z={} w={}", z, w);

    // sign propagation (arithmetic shift, like Rust's >>)
    let neg = -n >> 1;
    println!("neg={}", neg);

    // comparison operand: the bitop side hoists whole to a temp
    if (n | 4) > 10 {
        println!("or-gt");
    } else {
        println!("or-le");
    }
    if (n & 4) == 0 {
        println!("and-eq");
    } else {
        println!("and-ne");
    }

    // compound shift/or on an int
    let mut acc = 1;
    acc <<= 3;
    acc |= 5;
    println!("acc={}", acc);
}
