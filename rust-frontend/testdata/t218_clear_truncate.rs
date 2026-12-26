fn main() {
    let mut v = vec![1, 2, 3, 4];
    v.clear();
    println!("{}", v.len());
    let mut w = vec![5, 6];
    w.truncate(5);
    println!("{}", w.len());
    let nw = w.len();
    for i in 0..nw {
        println!("{}", w[i]);
    }
}
