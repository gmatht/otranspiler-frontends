fn main() {
    let mut v = vec![1, 2, 2, 3, 3, 4];
    v.dedup();
    let n = v.len();
    for i in 0..n {
        println!("{}", v[i]);
    }
    // validate mutation: iterate
    for x in v.iter() {
        println!("{}", x);
    }
}
