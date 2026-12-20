// t143_closure_pat — a closure with a tuple pattern parameter in a
// chain step (map receives each element as a tuple).
fn main() {
    let pairs = [(1, 2), (3, 4)];
    for p in pairs.iter().map(|(a, b)| a + b) {
        println!("{}", p);
    }
}
