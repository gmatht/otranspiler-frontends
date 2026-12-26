fn main() {
    let mut v = vec![10, 20, 30];
    let sr = v.swap_remove(0);
    println!("{}", sr);
    println!("{}", v.len());
    for x in v.iter() {
        println!("{}", x);
    }
}
