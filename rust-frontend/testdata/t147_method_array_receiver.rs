// t147_method_array_receiver — a method call on an array receiver.
fn main() {
    let mut v = [1, 2];
    v.reverse();
    println!("{}", v[0]);
}
