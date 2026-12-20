use clap::Parser;

fn main() {
    let cli = crotalus::Cli::parse();
    match crotalus::run(cli) {
        Ok(code) => std::process::exit(code),
        Err(err) => {
            eprintln!("error: {err:#}");
            std::process::exit(1);
        }
    }
}
