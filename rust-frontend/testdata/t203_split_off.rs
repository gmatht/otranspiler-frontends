fn main() {
    let mut v = vec![1, 2, 3, 4];
    let t = v.split_off(2);
    println!("{}", v.len());
    println!("{}", t.len());
    let n = v.len();
    for i in 0..n {
        println!("{}", v[i]);
    }
    let m = t.len();
    for i in 0..m {
        println!("{}", t[i]);
    }
}
