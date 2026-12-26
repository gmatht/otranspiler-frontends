fn main() {
    let mut z = vec![7, 8, 9];
    let f = z.drain(1..1);
    for x in f {
        println!("{}", x);
    }
    println!("{}", z.len());
    let nz = z.len();
    for i in 0..nz {
        println!("{}", z[i]);
    }
}
