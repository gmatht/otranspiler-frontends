// t71_process_exit — std::process::exit(N) in all three spellings
// (full path, `process::exit` after `use std::process;`, the bare
// `exit` after `use std::process::exit;`). Each lowers to the core's
// exec("exit", [N]) — rendered natively as process.exit(Number(N)),
// EXACTLY Rust's process::exit: immediate termination, no destructors
// on either side, one evaluation of the argument, and the REAL code
// reaching the harness (the corpus gate compares exit codes; a
// deliberately chosen 0 would read as a mismatch). The untaken
// branches still lower both other spellings; the taken exit ends the
// program, so nothing after it runs on either side. Probe-verified
// exit codes: 2/2, 4/4, 7/7 native vs transpiled.
use std::process;
use std::process::exit;

fn main() {
    let k = 1;
    println!("start");
    if k == 2 {
        std::process::exit(2);
    }
    if k == 3 {
        process::exit(3);
    }
    println!("before");
    exit(7);
    println!("not reached");
}