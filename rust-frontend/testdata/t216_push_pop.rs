fn main() {
    let mut v = vec![1, 2];
    v.push(3);
    println!("{}", v.len());
    let nv = v.len();
    for i in 0..nv {
        println!("{}", v[i]);
    }
    let mut e: Vec<i32> = vec![];
    let pe = e.pop();
    println!("{}", pe.unwrap_or(-1));
    println!("{}", e.len());
}
