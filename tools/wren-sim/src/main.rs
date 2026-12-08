mod latency;
mod power;

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [] => {
            latency::bench();
            power::bench();
        }
        [arg] if arg == "--bench" => {
            latency::bench();
            power::bench();
        }
        [arg] if arg == "--latency" => latency::bench(),
        [arg] if arg == "--power" => power::bench(),
        _ => {
            eprintln!("Usage: wren-sim [--bench | --latency | --power]");
            std::process::exit(2);
        }
    }
}
