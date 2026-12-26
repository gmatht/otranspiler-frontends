fn main() {
    let mut s = vec![5];
    let r = s.swap_remove(0);
    println!("{}", r);
    println!("{}", s.len());
}
