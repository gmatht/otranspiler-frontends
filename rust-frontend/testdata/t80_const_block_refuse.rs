// t80_const_block_refuse — `const { … }` erases only in its
// SINGLE-EXPRESSION form. A block with statements would have to run
// those statements in statement position while the construct sits in
// VALUE position; dropping them (or hoisting them somewhere they may
// execute when they must not) would be a guess. REFUSE > GUESS — the
// emit must fail.
fn main() {
    let x = const {
        let a = 6;
        a + 1
    };
    println!("{}", x);
}