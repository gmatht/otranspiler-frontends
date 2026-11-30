// Pin: top-level `fn main` returning `i64` (v0.49). A program-level return
// carries a value into the emitted ESTree program, which the runtime resolves
// from `sh2.exec`/`sh2.getVar`; the frontend refuses a bare `i64` body because
// main is expected to be a void statement with no value.
fn main() -> i64 {
    42
}
