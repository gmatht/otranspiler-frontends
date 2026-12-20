// t97_loop_value_refuse — REFUSE > GUESS pin: a `loop` that BREAKS WITH
// A VALUE. The loop's result would have to ride a temp and be read back
// out after the loop, and a labeled break can target an outer loop the
// core's unlabeled `Break` cannot name — neither is representable, so
// the emit MUST fail. (A diverging `loop` tail is the legal case and
// lowers — pinned by t96_loop_tail.)
fn first_big(n: i32) -> i32 {
    let mut i = 0;
    loop {
        i += 1;
        if i > n {
            break i * 10;
        }
    }
}

fn main() {
    println!("{}", first_big(3));
}
