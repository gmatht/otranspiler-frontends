// t93_panic_value — the panic family (panic!/unreachable!) in VALUE
// position, REACHED at runtime. Rust's `!` never yields a value, so
// the lowering is the same v0.25 arm `.unwrap()`'s panic guard uses:
// the message >&2 (the Redirect byte shape `eprintln!` lowers to) then
// exec("exit", [101]) = native `process.exit(Number(101))`, Rust's
// panic code.
//
// The executed-stdout oracle compares native rustc compile+run against
// A1 -> ESTree -> JS BYTE for byte, INCLUDING the truncation point:
// everything after the panic is absent on both sides. The message
// itself goes to stderr on both sides and is not compared (Rust's own
// panic format adds file:line — documented best-effort here, exactly
// like the expect/unwrap guard).

fn pick(x: i32) -> i32 {
    match x {
        0 => 10,
        1 => 20,
        // `{x}` on a proven int renders exactly, so this message IS
        // written >&2 before the exit (the shape this file pins)
        _ => unreachable!("unexpected kind {x}"),
    }
}

fn boom(x: i32) -> i32 {
    match x {
        9 => panic!("kaboom at {x}"),
        _ => x * 2,
    }
}

fn main() {
    println!("a {}", pick(0));
    println!("b {}", pick(1));
    println!("c {}", boom(1));
    println!("d {}", boom(9)); // reached: the process exits 101 HERE
    println!("never");
}
