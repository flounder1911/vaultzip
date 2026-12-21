//! `vzip-inspect [--password <pw>] <file.vzip>`: print the inspection report as JSON.
//! (The same report is printed by `vaultzip.exe inspect --json <file>`.)
fn main() {
    let mut args = std::env::args().skip(1);
    let mut password = None;
    let mut path = None;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--password" => password = args.next(),
            "--json" => {}
            _ => path = Some(a),
        }
    }
    let Some(path) = path else {
        eprintln!("usage: vzip-inspect [--password <pw>] <file.vzip>");
        std::process::exit(2);
    };
    match vaultzip_format::inspect(std::path::Path::new(&path), password.as_deref()) {
        Ok(r) => println!("{}", serde_json::to_string_pretty(&r).unwrap()),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}
