fn main() {
    let mut v = vec![3, 1, 2];
    v.sort();
    let n = v.len();
    for i in 0..n {
        println!("{}", v[i]);
    }
}
