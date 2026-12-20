// t117_len_receiver — Vec::len() whose receiver is NOT a plain path:
// Rust evaluates the receiver once before .len() runs, so the lowering
// hoists the receiver into a store temp (through setArray, never a
// scalar assign — a store-read rhs would textify the array to "5,6"
// and arrayLen would then count characters) and reads arrayLen of the
// temp. The path receiver (existing shape) is pinned alongside so both
// arms answer the same count.
fn main() {
    let v = [4, 5, 6];
    println!("{}", v.len());
    println!("{}", [7, 8].len());
    let n = [1, 2].len();
    println!("{}", n);
    let m = v.len();
    println!("{}", m);
}
