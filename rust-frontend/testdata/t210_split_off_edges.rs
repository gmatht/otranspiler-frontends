fn main() {
    let mut w = vec![4, 5, 6];
    let u = w.split_off(3);
    println!("{}", w.len());
    println!("{}", u.len());
    let nw = w.len();
    for i in 0..nw {
        println!("{}", w[i]);
    }
    let nu = u.len();
    for i in 0..nu {
        println!("{}", u[i]);
    }
}
