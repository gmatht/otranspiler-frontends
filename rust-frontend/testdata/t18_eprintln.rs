// t18_eprintln — eprintln!/eprint! lower to the SAME printf formatting as
// println!/print!, wrapped in the `>&2` Redirect shape, so output lands on
// fd 2. The gate compares stdout only (both sides discard stderr), so the
// stream split itself is asserted byte-identically by the probe recorded
// in FRONTEND.md: this pins emit + ingress + stdout cleanliness — an
// eprintln leaking into stdout would DIFF loudly.
fn main() {
    println!("to-out");
    eprintln!("usage: prog <file>");
    eprintln!("failed: {}", 42);
    eprint!("no-newline");
    println!("done");
}