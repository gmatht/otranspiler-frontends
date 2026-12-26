fn main() {
    let mut w = vec![1, 2, 3];
    w.resize(0, 0);
    println!("{}", w.len());
    let mut z = vec![1];
    z.resize(4, 7);
    println!("{}", z.len());
    let nz = z.len();
    for i in 0..nz {
        println!("{}", z[i]);
    }
}
